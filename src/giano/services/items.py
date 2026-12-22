"""Item service: the revision rules of a project's list.

Every change to a project's list (create, edit, delete, status/priority/tags) goes
into a revision, inside a single transaction, using append-only temporal versions:

* the current version is closed with ``rev_end = N``;
* the new content is inserted with ``rev_start = N``;
* deleting only closes the current version.

A revision is a MILESTONE, not a change (GIANO-23). Every change goes into the project's
OPEN revision (opened by the first change after the previous one closed, shared by every
screen and computer), and it only closes:

* at the turn of the day: the first change (or ``roll_day``) on a later day than its
  opening closes it, dated at its last change, as "Alterações de DD/MM/AAAA"; an empty one
  just restarts its timer (no revision);
* on an export (``close_for``: "Exportação HTML"/"Exportação Claude"), so what was sent is
  always a closed revision;
* by hand (``close_revision``) or on a new version ("Versão X.Y.Z").

A revision that collects changes keeps only the NET change of each item: changing an
item again rewrites the version created by that revision (the only case where a version
is deleted: it was never part of a finished revision), and an item that goes back to
what it was leaves the revision. ``revision_changes`` has one line per item changed.
``item_events`` is the light log of what happened (created, status, archived, restored,
edited), written on every change even when the version is rewritten or dropped.

Archiving is a versioned change too: the new version is a copy of the current
content with ``archived = True`` (restoring does the opposite). Archived items
keep everything they had, but they are read-only until restored and stay out of
the normal list and of the exports.

Saving without a real change does not create a revision.

Addenda: an addendum (``MERC-33.1``) is an item of its own, created from an
existing item to record a follow-up (a fix or an adjustment that came back from
development) without touching the original. It keeps the original's number,
has its own content, status, revisions and archive state, and is managed
independently: the original can be finished or archived while the addendum stays
on the list. The original cannot be deleted while it has addenda.
"""

from __future__ import annotations

from collections.abc import Callable, Iterator
from contextlib import contextmanager
from dataclasses import dataclass, field, replace
from datetime import date, datetime, timedelta

from giano.db import Database
from giano.db import groups as groups_repo
from giano.db import items as repo
from giano.db import projects as projects_repo
from giano.db import prs as prs_repo
from giano.domain import (
    ItemChange,
    ItemData,
    ItemGroup,
    ItemPr,
    ItemStatus,
    ItemView,
    Priority,
    Project,
    Revision,
    RevisionDiff,
    ValidationError,
    compare_items,
    normalize_pr_url,
    pr_label,
)

# Statuses that linking a pull request moves to "Desenvolvido" (it was not done before).
BEFORE_DEVELOPED = frozenset(
    {ItemStatus.OPEN, ItemStatus.ANALYSIS, ItemStatus.APPROVED, ItemStatus.IN_PROGRESS}
)


@dataclass
class _Target:
    """The revision that receives a change."""

    project_id: int
    number: int
    # False: the row is written together with the first change. Rows are referred to by
    # (project_id, number), so a new one never needs its id read back.
    exists: bool
    collecting: bool  # an open revision or a batch: several changes, net per item
    is_open: bool = False


_UNKNOWN = object()  # _target(): the latest revision was not read with the item


@dataclass
class Batch:
    """Handle of ``ItemService.batch`` (``summary`` is kept for compatibility: the changes
    go into the open revision, which keeps its own summary)."""

    summary: str = ""
    targets: dict[int, _Target] = field(default_factory=dict)


def _summary(text: str, lines: list[str]) -> str:
    """The summary of a revision: the given text, or its only change, or a count."""
    if text:
        return text
    return lines[0] if len(lines) == 1 else f"{len(lines)} itens alterados"


@dataclass
class PrLinkResult:
    """What ``link_pr`` did: items linked now, items that already had the PR, and the new
    views of the items whose status changed to "Desenvolvido"."""

    url: str
    linked: list[ItemView] = field(default_factory=list)
    already: list[ItemView] = field(default_factory=list)
    changed: list[ItemView] = field(default_factory=list)


@dataclass
class GroupPrLinkResult:
    """What ``link_group_pr`` did: ``already`` = the group had the PR (nothing changed);
    ``changed`` = the new views of its items moved to "Desenvolvido"."""

    url: str
    group: ItemGroup
    already: bool = False
    changed: list[ItemView] = field(default_factory=list)


@dataclass
class AutoArchiveResult:
    """What ``auto_archive_all`` did: the items archived and the groups archived with them
    (GIANO-18.3: every item of the group archived, at least one "Concluído")."""

    items: list[ItemView] = field(default_factory=list)
    groups: list[ItemGroup] = field(default_factory=list)


class ItemService:
    def __init__(
        self, db: Database, clock: Callable[[], datetime] = datetime.now, source: str = "manual"
    ):
        self.db = db
        self.clock = clock
        # Who makes the changes (item_events.source): the session's default ("cli" for the
        # command line, "chat" for the MCP server)...
        self.source = source
        # ...unless an operation says otherwise (PR, export, automatic archiving).
        self._acting: str | None = None
        self._batch: Batch | None = None

    @contextmanager
    def acting(self, source: str) -> Iterator[None]:
        """Changes made inside the block are recorded with ``source`` (the outermost wins)."""
        if self._acting is not None:
            yield
            return
        self._acting = source
        try:
            yield
        finally:
            self._acting = None

    def _now(self) -> str:
        return self.clock().isoformat(timespec="seconds")

    def _project(self, project_id: int) -> Project:
        project = projects_repo.get(self.db, project_id)
        if project is None:
            raise ValidationError("Projeto não encontrado.")
        return project

    # -- revisions --------------------------------------------------------

    def latest_revision(self, project_id: int) -> int:
        return repo.latest_revision_number(self.db, project_id)

    def revisions(self, project_id: int) -> list[Revision]:
        """All revisions of a project, newest first, with their changes."""
        return repo.list_revisions(self.db, project_id)

    def revision(self, project_id: int, number: int) -> Revision | None:
        return repo.get_revision(self.db, project_id, number)

    def get_open_revision(self, project_id: int) -> Revision | None:
        """The open revision of a project (always its latest), if any."""
        return repo.get_open_revision(self.db, project_id)

    def open_revision(self, project_id: int, summary: str = "") -> Revision:
        """The open revision of the project: every change goes into it (GIANO-23: there is
        always one, opened by the first change). If none is open, an empty one is opened.
        ``summary`` is set when the open revision has none yet."""
        with self.db.transaction():
            if not self._project(project_id).active:
                raise ValidationError("Projeto arquivado: somente leitura.")
            target = self._target(project_id)
            if not target.exists:
                repo.insert_revision(
                    self.db, project_id, target.number, self._now(), summary.strip(), is_open=True
                )
                target.exists = True
            rev = repo.get_revision(self.db, project_id, target.number)
            assert rev is not None
            if summary.strip() and not rev.summary:
                last = repo.last_revision(self.db, project_id)
                assert last is not None
                repo.update_revision(self.db, last[0], summary.strip(), True)
                rev = replace(rev, summary=summary.strip())
            return rev

    def close_revision(self, project_id: int, summary: str | None = None) -> Revision | None:
        """Close the open revision (its date becomes the closing time). ``summary``
        replaces the one given when opening; without any, the summary is the only change
        or a count. A revision that ended up with no change is removed (returns ``None``)."""
        with self.db.transaction():
            rev = repo.get_open_revision(self.db, project_id)
            if rev is None:
                raise ValidationError("Não há revisão aberta neste projeto.")
            last = repo.last_revision(self.db, project_id)
            assert last is not None
            lines = [c.summary for c in rev.changes]
            if not lines:
                repo.delete_revision(self.db, last[0])
                return None
            text = rev.summary if summary is None else summary.strip()
            repo.update_revision(self.db, last[0], _summary(text, lines), False, self._now())
            return repo.get_revision(self.db, project_id, rev.number)

    def close_for(self, project_id: int, summary: str) -> int:
        """A milestone (GIANO-23: an export, a new version): close the open revision with
        ``summary`` if it has changes (an empty one is dropped). Returns the number of the
        latest closed revision (0: none), the one the milestone refers to."""
        with self.db.transaction():
            last = repo.last_revision(self.db, project_id)
            if last is None:
                return 0
            if last[2]:
                rev = repo.get_open_revision(self.db, project_id)
                assert rev is not None
                if not rev.changes:
                    repo.delete_revision(self.db, last[0])
                    return last[1] - 1
                repo.update_revision(self.db, last[0], summary, False, self._now())
            return last[1]

    def roll_day(self, project_id: int) -> bool:
        """The turn of the day on loading a project (GIANO-23): an open revision opened on an
        earlier day closes (with changes) or restarts its timer (empty). Returns ``True``
        when a revision closed."""
        with self.db.transaction():
            last = repo.last_revision(self.db, project_id)
            if not last or not last[2]:
                return False
            now = self._now()
            if last[3][:10] >= now[:10]:
                return False
            return repo.roll_open_revision(self.db, last[0], now)

    @contextmanager
    def batch(self, summary: str = "") -> Iterator[Batch]:
        """Make every change inside the block in ONE transaction (all or nothing), knowing
        the open revision once. Nested calls join the outer batch."""
        if self._batch is not None:
            yield self._batch
            return
        with self.db.transaction():
            batch = self._batch = Batch(summary)
            try:
                yield batch
            finally:
                self._batch = None

    def _target(self, project_id: int, last=_UNKNOWN) -> _Target:
        """The open revision a change of ``project_id`` goes into (one query, unless the
        batch already knows it or ``last`` brings the project's latest revision, read with
        the item). An open revision of an earlier day is closed first (``roll_open_revision``:
        one more statement, once a day); without an open revision the next number is opened
        with the first change."""
        if self._batch is not None and project_id in self._batch.targets:
            return self._batch.targets[project_id]
        if last is _UNKNOWN:
            last = repo.last_revision(self.db, project_id)
        if last and last[2]:
            now = self._now()
            if last[3][:10] < now[:10] and repo.roll_open_revision(self.db, last[0], now):
                target = _Target(project_id, last[1] + 1, False, collecting=True, is_open=True)
            else:
                target = _Target(project_id, last[1], True, collecting=True, is_open=True)
        else:
            number = (last[1] if last else 0) + 1
            target = _Target(project_id, number, False, collecting=True, is_open=True)
        if self._batch is not None:
            self._batch.targets[project_id] = target
        return target

    def _ensure_revision(self, target: _Target, line: str) -> None:
        """Write the target's (open) revision row with its first change."""
        if not target.exists:
            repo.insert_revision(
                self.db, target.project_id, target.number, self._now(), "", is_open=True
            )
            target.exists = True

    def _record(self, target: _Target, item_id: int, line: str | None) -> None:
        """Record the net change of an item in ``target`` (``None``: no net change)."""
        if line is None:
            if target.exists:
                repo.delete_change_in(self.db, target.project_id, target.number, item_id)
            return
        self._ensure_revision(target, line)
        repo.set_changes(self.db, target.project_id, target.number, [(item_id, line)])

    def _event_source(self) -> str:
        return self._acting or self.source

    @staticmethod
    def _events_of(before: ItemData, after: ItemData) -> list[tuple[str, str | None, str | None]]:
        """``(kind, from, to)`` of a change from ``before`` to ``after``."""
        out: list[tuple[str, str | None, str | None]] = []
        if before.archived != after.archived:
            out.append(("archived" if after.archived else "restored", None, None))
        if before.status != after.status:
            out.append(("status", before.status.value, after.status.value))
        if compare_items(
            replace(before, status=after.status, archived=after.archived), after
        ):
            out.append(("edited", None, None))
        return out

    def events(self, item_id: int) -> list[dict]:
        """The light log of an item (GIANO-23), oldest first."""
        return repo.item_events(self.db, item_id)

    @staticmethod
    def _created_line(view: ItemView, title: str) -> str:
        if view.is_addendum:
            return f"{view.code} criado (adendo de {view.parent_code}): {title}"
        return f"{view.code} criado: {title}"

    # -- queries ----------------------------------------------------------

    def list_items(
        self, project_id: int, rev: int | None = None, archived: bool | None = None
    ) -> list[ItemView]:
        """The list at revision ``rev`` (default: latest).

        ``archived``: ``None`` = every item, ``False`` = only the normal list,
        ``True`` = only the archived items.
        """
        if rev is None:
            rev = self.latest_revision(project_id)
        items = repo.list_at_revision(self.db, project_id, rev)
        if archived is not None:
            items = [v for v in items if v.data.archived == archived]
        return items

    def get(self, item_id: int, rev: int | None = None) -> ItemView | None:
        if rev is None:
            return repo.get_current(self.db, item_id)
        return repo.get_at_revision(self.db, item_id, rev)

    def get_by_code(self, code: str) -> ItemView | None:
        """Find a current item by its identifier, e.g. ``MERC-12`` or ``MERC-12.1``."""
        prefix, _, ref = code.strip().rpartition("-")
        number, _, addendum = ref.partition(".")
        if not prefix or not number.isdigit() or (addendum and not addendum.isdigit()):
            return None
        project = projects_repo.get_by_code(self.db, prefix)
        if project is None:
            return None
        return repo.get_current_by_number(self.db, project.id, int(number), int(addendum or 0))

    def parent(self, view: ItemView, rev: int | None = None) -> ItemView | None:
        """The original item of an addendum, at revision ``rev`` (default: latest)."""
        if not view.is_addendum:
            return None
        if rev is None:
            return repo.get_current_by_number(self.db, view.project_id, view.number)
        return repo.get_by_number_at_revision(self.db, view.project_id, view.number, 0, rev)

    def addenda(self, view: ItemView, rev: int | None = None) -> list[ItemView]:
        """The addenda of an item (archived ones included), at revision ``rev``."""
        if rev is None:
            rev = self.latest_revision(view.project_id)
        return repo.addenda_at_revision(self.db, view.project_id, view.number, rev)

    def history(self, item_id: int) -> list[ItemView]:
        return repo.item_history(self.db, item_id)

    def all_tags(self) -> list[str]:
        return repo.all_tags(self.db)

    # -- changes ----------------------------------------------------------

    def create(
        self, project_id: int, data: ItemData, source_note_id: int | None = None
    ) -> ItemView:
        data = data.normalized()
        with self.db.transaction():
            project = self._project(project_id)
            if not project.active:
                raise ValidationError("Projeto arquivado: não é possível criar itens.")
            target = self._target(project_id)
            now = self._now()
            item_id, number, _ = repo.insert_next_item(self.db, project_id, None, source_note_id, now)
            version_id = repo.insert_version(self.db, item_id, target.number, data)
            self._record(target, item_id, f"{project.code}-{number} criado: {data.title}")
            repo.insert_events(self.db, [self._created_event(item_id, now, data, target)])
            return ItemView(
                item_id=item_id,
                project_id=project_id,
                project_code=project.code,
                number=number,
                version_id=version_id,
                rev_start=target.number,
                rev_end=None,
                source_note_id=source_note_id,
                addendum=0,
                created_at=now,
                control_date=None,
                data=data,
            )

    def create_addendum(
        self, item_id: int, data: ItemData, source_note_id: int | None = None
    ) -> ItemView:
        """Create an addendum of an item (``MERC-33`` → ``MERC-33.1``).

        Asking for an addendum of an addendum attaches it to the same original item
        (``MERC-33.1`` → ``MERC-33.2``).
        """
        data = data.normalized()
        with self.db.transaction():
            found = repo.get_current_for_change(self.db, item_id)
            if found is None:
                raise ValidationError("Item não encontrado ou excluído.")
            base, active, last = found
            if not active:
                raise ValidationError("Projeto arquivado: não é possível criar adendos.")
            if base.is_addendum and repo.get_current_by_number(
                self.db, base.project_id, base.number
            ) is None:
                raise ValidationError(f"O item original {base.parent_code} foi excluído.")
            target = self._target(base.project_id, last)
            now = self._now()
            new_id, number, addendum = repo.insert_next_item(
                self.db, base.project_id, base.number, source_note_id, now
            )
            version_id = repo.insert_version(self.db, new_id, target.number, data)
            new = ItemView(
                item_id=new_id,
                project_id=base.project_id,
                project_code=base.project_code,
                number=number,
                version_id=version_id,
                rev_start=target.number,
                rev_end=None,
                source_note_id=source_note_id,
                addendum=addendum,
                created_at=now,
                control_date=None,
                data=data,
            )
            self._record(target, new_id, self._created_line(new, data.title))
            repo.insert_events(self.db, [self._created_event(new_id, now, data, target)])
            return new

    def _created_event(self, item_id: int, now: str, data: ItemData, target: _Target) -> tuple:
        return (item_id, now, "created", None, data.status.value, self._event_source(), target.number)

    def update(self, item_id: int, data: ItemData) -> ItemView | None:
        """Save new content. Returns the new view, or ``None`` if nothing changed."""
        data = data.normalized()
        return self._change(item_id, lambda _: data)

    def _change(self, item_id: int, edit: Callable[[ItemData], ItemData]) -> ItemView | None:
        """Change an item from its current content: one query reads the item and its
        project's latest revision, and the view returned is built in memory (nothing is
        read back). Refuses archived items; never archives or restores."""
        with self.db.transaction():
            found = repo.get_current_for_change(self.db, item_id)
            if found is None:
                raise ValidationError("Item não encontrado ou excluído.")
            current, _, last = found
            if current.data.archived:
                raise ValidationError(
                    f"{current.code} está arquivado: restaure-o para a lista antes de editar."
                )
            # Archiving has its own operation; an edit never archives or restores.
            data = replace(edit(current.data).normalized(), archived=False)
            return self._save_many([(current, data)], last)[0]

    def _save_many(
        self, todo: list[tuple[ItemView, ItemData]], last=_UNKNOWN
    ) -> list[ItemView | None]:
        """Save new content for several items (at most once each, inside a transaction or a
        batch). Returns, for each, the new view, or ``None`` if nothing changed.

        A fixed number of statements whatever the number of items (see the Rust
        ``ItemService::save_many``): the current versions are closed in one UPDATE, the new
        versions go in one INSERT, the revision lines in another, and the views are built in
        memory. Items already changed in the target revision (an open revision or a batch
        that collects) need the version before it: one more query for all of them."""
        out: list[ItemView | None] = [None] * len(todo)
        targets: dict[int, _Target] = {}
        inserts: list[tuple[int, str]] = []
        rewrites: list[int] = []
        events: list[tuple] = []
        at: str | None = None
        for i, (current, data) in enumerate(todo):
            changes = compare_items(current.data, data)
            if not changes:
                continue
            if current.project_id not in targets:
                targets[current.project_id] = self._target(current.project_id, last)
            if at is None:
                at = self._now()
            number = targets[current.project_id].number
            events += [
                (current.item_id, at, kind, old, new, self._event_source(), number)
                for kind, old, new in self._events_of(current.data, data)
            ]
            if current.rev_start == targets[current.project_id].number:
                rewrites.append(i)
            else:
                inserts.append((i, self._change_line(current, changes)))
        # Already changed in this revision: keep only the net change, rewriting the version
        # this revision created (or dropping it, back to what it was).
        befores: dict[int, ItemView] = {}
        by_rev: dict[int, list[int]] = {}
        for i in rewrites:
            by_rev.setdefault(todo[i][0].rev_start - 1, []).append(todo[i][0].item_id)
        for rev, ids in by_rev.items():
            befores.update({v.item_id: v for v in repo.get_many_at_revision(self.db, ids, rev)})
        # One statement each for all of them (GIANO-23 made this the common case: an item
        # changed twice in a day).
        reopen: list[int] = []
        left: dict[int, list[int]] = {}
        for i in rewrites:
            current, data = todo[i]
            before = befores.get(current.item_id)
            if before is not None and not compare_items(before.data, data):
                # Back to what it was: the item leaves the revision.
                reopen.append(before.version_id)
                left.setdefault(current.project_id, []).append(current.item_id)
                out[i] = replace(before, rev_end=None, control_date=current.control_date)
            elif before is None:  # created in this revision
                inserts.append((i, self._created_line(current, data.title)))
            else:
                inserts.append((i, self._change_line(current, compare_items(before.data, data))))
        if rewrites:
            repo.delete_versions(self.db, [todo[i][0].version_id for i in rewrites])
        if reopen:
            repo.reopen_versions(self.db, reopen)
        for project_id, item_ids in left.items():
            t = targets[project_id]
            if t.exists:
                repo.delete_changes_in(self.db, t.project_id, t.number, item_ids)
        closing: dict[int, list[int]] = {}
        for i, _ in inserts:
            current = todo[i][0]
            number = targets[current.project_id].number
            if current.rev_start != number:
                closing.setdefault(number, []).append(current.version_id)
        for number, version_ids in closing.items():
            repo.close_versions(self.db, version_ids, number)
        version_ids = repo.insert_versions(
            self.db,
            [(todo[i][0].item_id, targets[todo[i][0].project_id].number, todo[i][1]) for i, _ in inserts],
        )
        lines: dict[int, list[tuple[int, str]]] = {}
        for (i, line), version_id in zip(inserts, version_ids):
            current, data = todo[i]
            target = targets[current.project_id]
            self._ensure_revision(target, line)
            lines.setdefault(current.project_id, []).append((current.item_id, line))
            out[i] = replace(
                current, version_id=version_id, rev_start=target.number, rev_end=None, data=data
            )
        for project_id, project_lines in lines.items():
            t = targets[project_id]
            repo.set_changes(self.db, t.project_id, t.number, project_lines)
        if events:
            # The record of what happened, also when the item went back to what it was.
            repo.insert_events(self.db, events)
        return out

    @staticmethod
    def _change_line(view: ItemView, changes) -> str:
        return f"{view.code}: " + "; ".join(c.describe() for c in changes)

    def _require_many(self, item_ids: list[int]) -> list[ItemView]:
        """The current views of these items (each once, in the order given), in ONE query;
        a missing or deleted item is refused."""
        ids = list(dict.fromkeys(item_ids))
        found = {v.item_id: v for v in repo.get_current_many(self.db, ids)}
        missing = [i for i in ids if i not in found]
        if missing:
            raise ValidationError("Item não encontrado ou excluído.")
        return [found[i] for i in ids]

    def archive(self, item_id: int) -> ItemView:
        """Move an item to the archive, keeping all its content (new revision)."""
        return self._set_archived(item_id, True)

    def unarchive(self, item_id: int) -> ItemView:
        """Bring an archived item back to the normal list (new revision)."""
        return self._set_archived(item_id, False)

    def _set_archived(self, item_id: int, archived: bool) -> ItemView:
        with self.db.transaction():
            found = repo.get_current_for_change(self.db, item_id)
            if found is None:
                raise ValidationError("Item não encontrado ou excluído.")
            current, active, last = found
            if current.data.archived == archived:
                state = "já está arquivado" if archived else "não está arquivado"
                raise ValidationError(f"{current.code} {state}.")
            if not active:
                raise ValidationError("Projeto arquivado: somente leitura.")
            return self._save_many([(current, replace(current.data, archived=archived))], last)[0]  # type: ignore[return-value]

    def auto_archive(self, project: Project) -> list[ItemView]:
        """Automatic archiving (GIANO-4): archive the items of the project that have been
        "Concluído" for longer than its ``auto_archive_days``, all in ONE revision
        ("Arquivamento automático"; with an open revision, into it). Off, or an archived
        (read-only) project: nothing. One query finds them. Returns the archived items."""
        return self.auto_archive_all(project).items

    def auto_archive_all(self, project: Project) -> AutoArchiveResult:
        """``auto_archive`` plus the groups (GIANO-18.3): a group of an item archived now is
        archived too when all its items are archived and at least one is "Concluído" (one
        statement; groups are not versioned). A group restored by hand stays restored: only
        a new automatic archiving of one of its items archives it again."""
        result = AutoArchiveResult()
        days = project.auto_archive_days
        if not days or not project.active:
            return result
        cutoff = (self.clock() - timedelta(days=days)).isoformat(timespec="seconds")
        due = repo.done_before(self.db, project.id, cutoff)
        if not due:
            return result
        with self.batch() as batch, self.acting("auto_archive"):
            saved = self._save_many([(v, replace(v.data, archived=True)) for v in due])
            result.items = [v for v in saved if v is not None]
            batch.summary = f"Arquivamento automático: {len(result.items)} itens"
            group_ids = groups_repo.archive_done(self.db, [v.item_id for v in result.items])
            if group_ids:
                result.groups = [
                    g for g in groups_repo.for_project(self.db, project.id) if g.id in group_ids
                ]
        return result

    # -- control date (not versioned) ---------------------------------------

    def set_control_date(self, item_ids: list[int], day: str | None) -> None:
        """Set (``YYYY-MM-DD``) or clear (``None``) the control date of these items. It is
        not part of the item's content: no revision, the same at every revision."""
        if day is not None:
            try:
                day = date.fromisoformat(day.strip()).isoformat()
            except ValueError:
                raise ValidationError(f"Data de controle inválida: '{day}'.") from None
        if not item_ids:
            return
        with self.db.transaction():
            # The export sets it with the repository directly (no query per item).
            for project_id in {self._require(i).project_id for i in item_ids}:
                if not self._project(project_id).active:
                    raise ValidationError("Projeto arquivado: somente leitura.")
            repo.set_control_date(self.db, list(item_ids), day)

    # -- pull requests (not versioned) --------------------------------------

    def prs(self, item_id: int) -> list[ItemPr]:
        return prs_repo.for_item(self.db, item_id)

    def prs_by_item(self, project_id: int) -> dict[int, list[ItemPr]]:
        """The PRs of every item of a project, by item id (one query)."""
        return prs_repo.for_project(self.db, project_id)

    def link_pr(
        self, item_ids: list[int], url: str, set_developed: bool = True
    ) -> PrLinkResult:
        """Link a pull request to these items. The ones still before "Desenvolvido" (open,
        in analysis, approved, in progress) move to it, all in ONE revision (or into the
        open one); done/discarded items keep their status. The link itself is not
        versioned. All or nothing."""
        url = normalize_pr_url(url)
        ids = list(dict.fromkeys(item_ids))
        if not ids:
            raise ValidationError("Informe ao menos um item.")
        result = PrLinkResult(url)
        with self.batch(f"PR {pr_label(url)}"), self.acting("pr"):
            views = self._require_many(ids)
            for project_id in {v.project_id for v in views}:
                if not self._project(project_id).active:
                    raise ValidationError("Projeto arquivado: somente leitura.")
            for v in views:
                if v.data.archived:
                    raise ValidationError(
                        f"{v.code} está arquivado: restaure-o antes de vincular um PR."
                    )
            has = prs_repo.items_with(self.db, ids, url)
            todo = []
            for current in views:
                if current.item_id in has:
                    result.already.append(current)
                    continue
                result.linked.append(current)
                if set_developed and current.data.status in BEFORE_DEVELOPED:
                    todo.append((current, replace(current.data, status=ItemStatus.DEVELOPED).normalized()))
            prs_repo.insert_many(self.db, [v.item_id for v in result.linked], url, self._now())
            result.changed = [v for v in self._save_many(todo) if v is not None]
        return result

    def unlink_pr(self, item_id: int, url: str) -> None:
        """Remove a pull request from an item (the status does not change)."""
        current = self._require(item_id)
        if not self._project(current.project_id).active:
            raise ValidationError("Projeto arquivado: somente leitura.")
        url = normalize_pr_url(url, validate=False)
        if prs_repo.delete(self.db, item_id, url) == 0:
            of_group = next(
                (p for p in prs_repo.for_item(self.db, item_id) if p.url == url and p.group_id), None
            )
            if of_group is not None:
                raise ValidationError(
                    f"Esse PR é do grupo {of_group.group_code}: desvincule-o do grupo."
                )
            raise ValidationError(f"Esse PR não está vinculado a {current.code}.")

    def link_group_pr(
        self, group_id: int, url: str, set_developed: bool = True
    ) -> GroupPrLinkResult:
        """Link a pull request to a group (GIANO-18.2: one PR for the whole group). Its items
        show it as theirs; the ones still before "Desenvolvido" move to it, in ONE revision
        (or into the open one), like ``link_pr``. Archived items are left as they are. The
        link itself is not versioned."""
        url = normalize_pr_url(url)
        with self.batch(f"PR {pr_label(url)}"), self.acting("pr"):
            group = groups_repo.get(self.db, group_id)
            if group is None:
                raise ValidationError("Grupo não encontrado.")
            if not self._project(group.project_id).active:
                raise ValidationError("Projeto arquivado: somente leitura.")
            result = GroupPrLinkResult(url, group)
            if prs_repo.group_has(self.db, group_id, url):
                result.already = True
                return result
            prs_repo.insert_group(self.db, group_id, url, self._now())
            views = repo.get_current_many(self.db, group.item_ids) if group.item_ids else []
            todo = [
                (v, replace(v.data, status=ItemStatus.DEVELOPED).normalized())
                for v in views
                if set_developed and not v.data.archived and v.data.status in BEFORE_DEVELOPED
            ]
            result.changed = [v for v in self._save_many(todo) if v is not None]
        return result

    def unlink_group_pr(self, group_id: int, url: str) -> None:
        """Remove a pull request from a group (the items' status does not change)."""
        group = groups_repo.get(self.db, group_id)
        if group is None:
            raise ValidationError("Grupo não encontrado.")
        if not self._project(group.project_id).active:
            raise ValidationError("Projeto arquivado: somente leitura.")
        if prs_repo.delete_group(self.db, group_id, normalize_pr_url(url, validate=False)) == 0:
            raise ValidationError(f"Esse PR não está vinculado ao grupo {group.code}.")

    def group_prs(self, group_id: int) -> list[ItemPr]:
        return prs_repo.for_group(self.db, group_id)

    def group_prs_by_group(self, project_id: int) -> dict[int, list[ItemPr]]:
        """The PRs of every group of a project, by group id (one query)."""
        return prs_repo.for_project_groups(self.db, project_id)

    def set_status(self, item_id: int, status: ItemStatus) -> ItemView | None:
        return self._change(item_id, lambda d: replace(d, status=status))

    def set_status_many(
        self,
        item_ids: list[int],
        status: ItemStatus,
        progress: Callable[[int, int], None] | None = None,
    ) -> list[ItemView]:
        """Change the status of several items in ONE revision (per project; with an open
        revision, into it), skipping items already in ``status``, all in one transaction:
        either every item changes or none does. Returns the new views, in the order of
        ``item_ids``.

        ``progress(done, total)`` is called before the first change and after each one
        (``total`` = items that change): on Turso every change is several round trips."""
        with self.batch() as batch:
            views = self._require_many(item_ids)
            for current in views:
                if current.data.archived:
                    raise ValidationError(
                        f"{current.code} está arquivado: restaure-o para a lista antes de editar."
                    )
            todo = [
                (v, replace(v.data, status=status).normalized())
                for v in views if v.data.status != status
            ]
            batch.summary = f"{len(todo)} itens → {status.label}"
            if progress:
                progress(0, len(todo))
            changed = [v for v in self._save_many(todo) if v is not None]
            if progress and todo:
                progress(len(changed), len(todo))
        return changed

    def set_priority(self, item_id: int, priority: Priority) -> ItemView | None:
        return self._change(item_id, lambda d: replace(d, priority=priority))

    def set_tags(self, item_id: int, tags) -> ItemView | None:
        return self._change(item_id, lambda d: replace(d, tags=tags))

    def delete(self, item_id: int) -> int:
        """Delete an item (closes its current version). Returns the revision number."""
        with self.db.transaction():
            current = repo.get_current(self.db, item_id)
            if current is None:
                raise ValidationError("Item não encontrado ou já excluído.")
            if not current.is_addendum:
                rev_now = repo.latest_revision_number(self.db, current.project_id)
                addenda = repo.addenda_at_revision(
                    self.db, current.project_id, current.number, rev_now
                )
                if addenda:
                    codes = ", ".join(a.code for a in addenda)
                    raise ValidationError(
                        f"{current.code} tem adendos ({codes}): exclua-os antes, "
                        "ou arquive o item em vez de excluir."
                    )
            target = self._target(current.project_id)
            if current.rev_start == target.number:
                # Changed (or created) in this revision: drop that version; the one it
                # replaced is already closed by this revision.
                before = repo.get_at_revision(self.db, item_id, target.number - 1)
                repo.delete_version(self.db, current.version_id)
                line = None if before is None else f"{current.code} excluído: {before.data.title}"
            else:
                repo.close_version(self.db, current.version_id, target.number)
                line = f"{current.code} excluído: {current.data.title}"
            self._record(target, item_id, line)
            return target.number

    def _require(self, item_id: int) -> ItemView:
        current = repo.get_current(self.db, item_id)
        if current is None:
            raise ValidationError("Item não encontrado ou excluído.")
        return current

    # -- diff -------------------------------------------------------------

    def diff(
        self, project_id: int, rev_from: int, rev_to: int, include_archived: bool = True
    ) -> RevisionDiff:
        """Differences going from revision ``rev_from`` to ``rev_to``.

        With ``include_archived=False`` archived items count as absent: archiving
        shows up as a removal and restoring as an addition (used by the HTML export).
        """
        project = self._project(project_id)
        latest = self.latest_revision(project_id)
        for r in (rev_from, rev_to):
            if not 0 <= r <= latest:
                raise ValidationError(f"Revisão {r} não existe (última: {latest}).")
        only = None if include_archived else False
        before = {v.item_id: v for v in self.list_items(project_id, rev_from, only)}
        after = {v.item_id: v for v in self.list_items(project_id, rev_to, only)}
        result = RevisionDiff(project=project, rev_from=rev_from, rev_to=rev_to)
        for item_id, view in after.items():
            old = before.get(item_id)
            if old is None:
                result.added.append(view)
            elif old.version_id != view.version_id:
                changes = compare_items(old.data, view.data)
                if changes:  # changed and changed back = no difference
                    result.changed.append(ItemChange(old, view, changes))
        result.removed = [v for item_id, v in before.items() if item_id not in after]
        for lst in (result.added, result.removed):
            lst.sort(key=lambda v: v.key)
        result.changed.sort(key=lambda c: c.new.key)
        return result
