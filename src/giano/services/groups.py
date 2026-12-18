"""Group service (GIANO-18): groups of items of a project.

A group has a name, a color of the fixed palette, a description and, optionally, a
difficulty/priority set by hand (``None`` = automatic, the highest among its items). An item
belongs to at most one group; its order there is ``position``.

Groups and membership are NOT versioned (like PRs and the control date): no revision, the
same at every revision. The group's progress and status are derived from its items
(``domain.group_summary``). Same rules as ``services::groups`` in Rust.
"""

from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass, field, replace
from datetime import datetime

from giano.db import Database
from giano.db import groups as repo
from giano.db import items as items_repo
from giano.db import projects as projects_repo
from giano.domain import (
    GroupData,
    GroupSummary,
    ItemGroup,
    ItemView,
    Priority,
    ValidationError,
    _fold,
    group_summary,
    next_group_color,
    parse_group_number,
)


@dataclass
class GroupAddResult:
    """What ``add`` did: items added now (``moved`` = those that came from another group,
    with it), and items already in the group."""

    group: ItemGroup
    added: list[ItemView] = field(default_factory=list)
    moved: list[tuple[ItemView, ItemGroup]] = field(default_factory=list)
    already: list[ItemView] = field(default_factory=list)


class GroupService:
    def __init__(self, db: Database, clock: Callable[[], datetime] = datetime.now):
        self.db = db
        self.clock = clock

    def _now(self) -> str:
        return self.clock().isoformat(timespec="seconds")

    def _require_active(self, project_id: int) -> None:
        project = projects_repo.get(self.db, project_id)
        if project is None:
            raise ValidationError("Projeto não encontrado.")
        if not project.active:
            raise ValidationError("Projeto arquivado: somente leitura.")

    # -- reading ----------------------------------------------------------

    def list(self, project_id: int) -> list[ItemGroup]:
        """The groups of a project with their members, by number (one query)."""
        return repo.for_project(self.db, project_id)

    def get(self, group_id: int) -> ItemGroup | None:
        return repo.get(self.db, group_id)

    def require(self, group_id: int) -> ItemGroup:
        group = self.get(group_id)
        if group is None:
            raise ValidationError("Grupo não encontrado.")
        return group

    def find(self, project_id: int, ref: str) -> ItemGroup:
        """A group by ``G3`` / ``3`` / ``MERC-G3`` or by its name (case and accents ignored)."""
        groups = self.list(project_id)
        number = parse_group_number(ref)
        key = _fold(ref)
        for g in groups:
            if (number is not None and g.number == number) or _fold(g.name) == key:
                return g
        raise ValidationError(f"Grupo não encontrado: {ref.strip()} (use G1, G2... ou o nome).")

    def group_of(self, item_id: int) -> ItemGroup | None:
        """The group of an item, if any."""
        found = repo.memberships(self.db, [item_id], 0)[0]
        return self.get(found[item_id]) if item_id in found else None

    def summary(self, group: ItemGroup, items: list[ItemView] | None = None) -> GroupSummary:
        """Progress, status, difficulty and priority of a group. ``items``: the project's
        current list, if already loaded (else read here)."""
        if items is None:
            rev = items_repo.latest_revision_number(self.db, group.project_id)
            items = items_repo.list_at_revision(self.db, group.project_id, rev)
        by_id = {v.item_id: v for v in items}
        return group_summary(group, [by_id[i] for i in group.item_ids if i in by_id])

    # -- changes ----------------------------------------------------------

    def create(
        self,
        project_id: int,
        name: str,
        color: str | None = None,
        description: str = "",
        difficulty: int | None = None,
        priority: Priority | None = None,
        item_ids: list[int] | None = None,
        move: bool = False,
    ) -> ItemGroup:
        """Create a group (the next number of the project; without ``color``, the next one
        of the palette no group uses) and, optionally, put items in it."""
        with self.db.transaction():
            self._require_active(project_id)
            data = GroupData(
                name=name,
                color=color or next_group_color(repo.used_colors(self.db, project_id)),
                description=description,
                difficulty=difficulty,
                priority=priority,
            ).normalized()
            group_id = repo.insert(self.db, project_id, data, self._now())
            if item_ids:
                self.add(group_id, item_ids, move=move)
            return self.require(group_id)

    def update(self, group_id: int, data: GroupData) -> ItemGroup:
        data = data.normalized()
        with self.db.transaction():
            group = self.require(group_id)
            self._require_active(group.project_id)
            if data != group.data:
                repo.update(self.db, group_id, data)
            return replace(group, data=data)

    def delete(self, group_id: int) -> ItemGroup:
        """Delete a group; its items stay in the list, without a group."""
        with self.db.transaction():
            group = self.require(group_id)
            self._require_active(group.project_id)
            repo.delete(self.db, group_id)
            return group

    def set_archived(self, group_id: int, archived: bool) -> ItemGroup:
        """Archive a group (it leaves the sidebar, the filter and the grouped list; its items
        stay in the list and in the group) or restore it (GIANO-18.3). No revision."""
        with self.db.transaction():
            group = self.require(group_id)
            self._require_active(group.project_id)
            if group.archived != archived:
                repo.set_archived(self.db, group_id, archived)
            return replace(group, archived=archived)

    def add(self, group_id: int, item_ids: list[int], move: bool = False) -> GroupAddResult:
        """Put items at the end of a group, in the order given. An item already in another
        group is refused unless ``move`` (then it moves: one item, one group). Archived items
        are refused. All or nothing."""
        ids = list(dict.fromkeys(item_ids))
        if not ids:
            raise ValidationError("Informe ao menos um item.")
        with self.db.transaction():
            group = self.require(group_id)
            self._require_active(group.project_id)
            if group.archived:
                raise ValidationError(
                    f"O grupo {group.code} ({group.name}) está arquivado: restaure-o antes de pôr itens nele."
                )
            views = {v.item_id: v for v in items_repo.get_current_many(self.db, ids)}
            if any(i not in views for i in ids):
                raise ValidationError("Item não encontrado ou excluído.")
            items = [views[i] for i in ids]
            for v in items:
                if v.project_id != group.project_id:
                    raise ValidationError(f"{v.code} não é do projeto do grupo.")
                if v.data.archived:
                    raise ValidationError(f"{v.code} está arquivado: restaure-o antes de pô-lo num grupo.")
            current, last = repo.memberships(self.db, ids, group_id)
            result = GroupAddResult(group)
            others = {g.id: g for g in self.list(group.project_id)} if any(
                gid != group_id for gid in current.values()
            ) else {}
            todo = []
            for v in items:
                gid = current.get(v.item_id)
                if gid == group_id:
                    result.already.append(v)
                    continue
                if gid is not None:
                    other = others[gid]
                    if not move:
                        raise ValidationError(
                            f"{v.code} já está no grupo {other.code} ({other.name}): "
                            f"confirme para movê-lo para {group.code} ({group.name})."
                        )
                    result.moved.append((v, other))
                result.added.append(v)
                todo.append(v.item_id)
            repo.add(self.db, group_id, todo, last + 1, self._now())
            result.group = self.require(group_id)
            return result

    def remove(self, item_ids: list[int]) -> list[ItemView]:
        """Take items out of their group (they stay in the list). Returns the ones that were
        in a group."""
        ids = list(dict.fromkeys(item_ids))
        if not ids:
            raise ValidationError("Informe ao menos um item.")
        with self.db.transaction():
            views = items_repo.get_current_many(self.db, ids)
            for project_id in {v.project_id for v in views}:
                self._require_active(project_id)
            current, _ = repo.memberships(self.db, ids, 0)
            repo.remove(self.db, [i for i in ids if i in current])
            return [v for v in views if v.item_id in current]

    def reorder(self, group_id: int, item_ids: list[int]) -> ItemGroup:
        """Set the order of the items of a group: ``item_ids`` = all of them, in the new order."""
        with self.db.transaction():
            group = self.require(group_id)
            self._require_active(group.project_id)
            ids = list(dict.fromkeys(item_ids))
            if sorted(ids) != sorted(group.item_ids):
                raise ValidationError("A nova ordem deve ter exatamente os itens do grupo.")
            repo.reorder(self.db, group_id, ids)
            return self.require(group_id)
