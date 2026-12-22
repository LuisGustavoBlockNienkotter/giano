"""Exports: Markdown for Claude and self-contained HTML for sharing."""

from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass, replace
from datetime import date, datetime
from pathlib import Path

from jinja2 import Environment, FileSystemLoader, select_autoescape

from giano.domain import (
    ItemGroup,
    ItemKey,
    ItemStatus,
    ItemType,
    ItemView,
    NoteStatus,
    Project,
    ValidationError,
    display_value,
    item_code,
)
from giano.db import groups as groups_repo
from giano.db import items as items_repo
from giano.services.items import ItemService
from giano.services.markdown import demote_headings, pygments_css, to_html
from giano.services.notes import NoteService, parse_date
from giano.services.projects import ProjectService
from giano.services.settings import SettingsService

TEMPLATES = Path(__file__).resolve().parent.parent / "templates"


@dataclass(frozen=True)
class ExportResult:
    path: Path
    content: str
    summary: str  # user-facing one-liner
    marked: tuple[str, ...] = ()  # codes moved to "Em desenvolvimento" by the export
    control_dated: int = 0  # items whose control date the export set to today


# Statuses that "mark as in development" moves forward; done/discarded items and the
# ones already in development are left alone.
MARKABLE = (ItemStatus.OPEN, ItemStatus.ANALYSIS, ItemStatus.APPROVED)


def sort_key(v: ItemView):
    return (v.data.priority.rank, v.key)


def selection_keys(selection) -> frozenset[ItemKey] | None:
    """Normalize an item selection: ints are normal items (``33`` = MERC-33),
    ``(number, addendum)`` tuples pick addenda too (``(33, 1)`` = MERC-33.1)."""
    if selection is None:
        return None
    return frozenset((n, 0) if isinstance(n, int) else (int(n[0]), int(n[1])) for n in selection)


def format_date(iso: str) -> str:
    """``2026-11-11T10:30:00`` → ``11/11/2026 10:30``; ``2026-11-11`` → ``11/11/2026``."""
    try:
        if "T" in iso:
            return datetime.fromisoformat(iso).strftime("%d/%m/%Y %H:%M")
        return date.fromisoformat(iso).strftime("%d/%m/%Y")
    except ValueError:
        return iso


def item_meta_line(v: ItemView) -> str:
    d = v.data
    tags = ", ".join(d.tags) if d.tags else "—"
    return (
        f"Tipo: {d.type.label} · Prioridade: {d.priority.label} · "
        f"Dificuldade: {d.difficulty}/5 · Status: {d.status.label} · Tags: {tags}"
    )


class Exporter:
    def __init__(
        self,
        projects: ProjectService,
        items: ItemService,
        notes: NoteService,
        settings: SettingsService,
        clock: Callable[[], datetime] = datetime.now,
    ):
        self.projects = projects
        self.items = items
        self.notes = notes
        self.settings = settings
        self.clock = clock
        self._env = Environment(
            loader=FileSystemLoader(TEMPLATES),
            autoescape=select_autoescape(["html", "j2"]),
            trim_blocks=True,
            lstrip_blocks=True,
        )

    # ------------------------------------------------------------------
    # Claude
    # ------------------------------------------------------------------

    def claude_markdown(
        self,
        project: Project,
        since: str | None = None,
        all_notes: bool = False,
        include_unassigned: bool = False,
        note_ids: list[int] | None = None,
        group_id: int | None = None,
    ) -> tuple[str, int]:
        """Build the Markdown document. Returns (content, number of notes). With
        ``group_id`` (GIANO-18.3) the list is only the group's items that are not archived,
        in the group's order, after the group's description."""
        rev = self.items.latest_revision(project.id)
        items = sorted(self.items.list_items(project.id, rev, archived=False), key=sort_key)
        group = self._group(project, group_id)
        if group is not None:
            by_id = {v.item_id: v for v in items}
            items = [by_id[i] for i in group.item_ids if i in by_id]
        if note_ids is not None:
            notes = [n for n in (self.notes.get(i) for i in note_ids) if n]
            notes.sort(key=lambda n: (n.note_date, n.created_at, n.id))
        else:
            statuses = None if all_notes else [NoteStatus.PENDING]
            notes = self.notes.list(
                project.id, statuses, since, include_unassigned, oldest_first=True
            )
        now = self.clock()

        out: list[str] = [
            f"# {project.code} — {project.name}: exportação para análise",
            "",
            f"Gerado pelo Giano em {now.strftime('%d/%m/%Y %H:%M')} · "
            f"lista na Rev. {rev}" + (f" · grupo {group.code}" if group else "")
            + f" · {len(items)} itens · {len(notes)} anotações",
            "",
            "## 1. Contexto do projeto",
            "",
            demote_headings(project.description, 2) or "_(sem descrição)_",
            "",
        ]
        if group is None:
            out += [f"## 2. Lista atual de melhorias (Rev. {rev})", ""]
        else:
            out += [f"## 2. Grupo {group.code} — {group.name} (Rev. {rev})", ""]
            if group.data.description:
                out += [demote_headings(group.data.description, 2), ""]
        if not items:
            out += ["_(lista vazia)_" if group is None else "_(nenhum item no grupo)_", ""]
        by_key = {v.key: v for v in self.items.list_items(project.id, rev)}
        for v in items:
            out += [f"### {v.code} — {v.data.title}", item_meta_line(v)]
            if v.is_addendum:
                original = by_key.get((v.number, 0))
                ref = f"{v.parent_code} — {original.data.title} ({original.data.status.label})"                     if original else f"{v.parent_code}"
                out.append(f"Adendo de {ref}")
            if v.data.body:
                out += ["", demote_headings(v.data.body, 3)]
            out.append("")

        if note_ids is not None:
            which = "selecionadas"
        else:
            which = "todas" if all_notes else "pendentes"
            if since:
                which += f", desde {format_date(parse_date(since))}"
        out += [f"## 3. Anotações ({which})", ""]
        if not notes:
            out += ["_(nenhuma anotação)_", ""]
        for n in notes:
            extra = "" if n.project_id == project.id else " (sem projeto)"
            out += [f"### {format_date(n.note_date)} — {n.name}{extra}", ""]
            out += [demote_headings(n.body, 3) or "_(vazia)_", ""]

        prompt = (
            self.settings.claude_prompt.replace("{sigla}", project.code)
            .replace("{nome}", project.name)
            .strip()
        )
        out += ["## 4. Pedido de análise", "", prompt, ""]
        return "\n".join(out), len(notes)

    def export_claude(
        self,
        project_code: str,
        since: str | None = None,
        all_notes: bool = False,
        include_unassigned: bool = False,
        output: Path | None = None,
        note_ids: list[int] | None = None,
        group_id: int | None = None,
    ) -> ExportResult:
        project = self.projects.require(project_code)
        with self.items.db.transaction():
            # A milestone (GIANO-23): what is sent is a closed revision.
            if project.active:
                self.items.close_for(project.id, "Exportação Claude")
            content, n_notes = self.claude_markdown(
                project, since, all_notes, include_unassigned, note_ids, group_id
            )
        if output is None or output.is_dir() or str(output).endswith(("/", "\\")):
            folder = output or self.settings.export_dir
            group = self._group(project, group_id)
            infix = f"_G{group.number}" if group else ""
            name = f"giano_{project.code}{infix}_claude_{self.clock().date().isoformat()}.md"
            output = Path(folder) / name
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(content, encoding="utf-8")
        return ExportResult(output, content, f"{n_notes} anotações exportadas para {output}")

    def _group(self, project: Project, group_id: int | None) -> ItemGroup | None:
        if group_id is None:
            return None
        group = groups_repo.get(self.items.db, group_id)
        if group is None or group.project_id != project.id:
            raise ValidationError("Grupo não encontrado.")
        return group

    def group_keys(self, group_id: int) -> list[ItemKey]:
        """The selection of a group (GIANO-18.3: HTML export by group): the keys of its
        items that are not archived, in the group's order."""
        group = groups_repo.get(self.items.db, group_id)
        if group is None:
            raise ValidationError("Grupo não encontrado.")
        views = {v.item_id: v for v in self.items.list_items(group.project_id, archived=False)}
        keys = [views[i].key for i in group.item_ids if i in views]
        if not keys:
            raise ValidationError(f"O grupo {group.code} não tem itens para exportar.")
        return keys

    # ------------------------------------------------------------------
    # HTML
    # ------------------------------------------------------------------

    def html(
        self,
        project: Project,
        rev: int | None = None,
        changes: bool = True,
        compare_to: int | None = None,
        numbers=None,
    ) -> tuple[str, int, str]:
        """Render the HTML document. Returns (html, revision, revision date ISO).

        ``numbers`` limits the document to those items (e.g. {1, 3} = MERC-1 and MERC-3;
        ``(33, 1)`` = the addendum MERC-33.1, see :func:`selection_keys`); ``None`` means
        all items of the revision. Archived items never go into the document (not even in
        the changes section). An addendum always shows a reference to its original item,
        with the original's text (collapsed) when the original is not archived.
        """
        keys = selection_keys(numbers)
        latest = self.items.latest_revision(project.id)
        rev = latest if rev is None else rev
        if not 0 <= rev <= latest:
            raise ValidationError(f"Revisão {rev} não existe (última: {latest}).")
        revision = self.items.revision(project.id, rev)
        rev_date = revision.created_at if revision else project.created_at
        everything = self.items.list_items(project.id, rev)
        archived_ids = {v.item_id for v in everything if v.data.archived}
        items = [v for v in everything if not v.data.archived]
        total_in_rev = len(items)
        if keys is not None:
            archived = sorted(v.key for v in everything if v.data.archived and v.key in keys)
            if archived:
                codes = ", ".join(item_code(project.code, k) for k in archived)
                raise ValidationError(f"Itens arquivados na Rev. {rev} não são exportados: {codes}.")
            missing = sorted(set(keys) - {v.key for v in items})
            if missing:
                codes = ", ".join(item_code(project.code, k) for k in missing)
                raise ValidationError(f"Itens que não existem na Rev. {rev}: {codes}.")
            items = [v for v in items if v.key in keys]
            if not items:
                raise ValidationError("Selecione ao menos um item para exportar.")
        selected_ids = {v.item_id for v in items}
        by_key = {v.key: v for v in everything}
        in_doc = {v.key for v in items}

        def entry(v: ItemView) -> dict:
            e = {"v": v, "anchor": v.code.lower(), "body_html": to_html(v.data.body)}
            if v.is_addendum:
                original = by_key.get((v.number, 0))
                e["original"] = original and {
                    "v": original,
                    "anchor": original.code.lower() if original.key in in_doc else None,
                    "body_html": None if original.data.archived else to_html(original.data.body),
                }
                e["original_code"] = v.parent_code
            else:
                e["addenda"] = [
                    {"v": a, "anchor": a.code.lower() if a.key in in_doc else None}
                    for a in items if a.number == v.number and a.is_addendum
                ]
            return e

        groups = []
        for t in ItemType:
            members = sorted((v for v in items if v.data.type == t), key=sort_key)
            if members:
                groups.append({"type": t, "items": [entry(v) for v in members]})

        diff = None
        if changes and rev > 0:
            base = rev - 1 if compare_to is None else compare_to
            if not 0 <= base < rev:
                raise ValidationError("A revisão de comparação deve ser anterior à exportada.")
            diff = self.items.diff(project.id, base, rev, include_archived=False)
            revs = [r for r in self.items.revisions(project.id) if base < r.number <= rev]
            # Items archived at this revision are left out entirely.
            diff.removed = [v for v in diff.removed if v.item_id not in archived_ids]
            if keys is not None:
                # Only the selected items: nothing about the others goes into the file.
                diff.added = [v for v in diff.added if v.item_id in selected_ids]
                diff.changed = [c for c in diff.changed if c.new.item_id in selected_ids]
                diff.removed = []

            def shown(item_id: int) -> bool:
                return item_id not in archived_ids and (keys is None or item_id in selected_ids)

            diff_revisions = []
            for r in sorted(revs, key=lambda r: r.number):
                lines = [c.summary for c in r.changes if shown(c.item_id)]
                if not lines:
                    continue
                if len(lines) == len(r.changes):
                    summary = r.summary
                else:  # part of a block: say nothing about the items left out
                    summary = lines[0] if len(lines) == 1 else f"{len(lines)} itens alterados"
                diff_revisions.append({
                    "number": r.number,
                    "created_at": r.created_at,
                    "summary": summary,
                    "lines": lines if len(lines) > 1 else [],
                })
        else:
            diff_revisions = []

        template = self._env.get_template("export.html.j2")
        html = template.render(
            project=project,
            description_html=to_html(project.description),
            rev=rev,
            latest=latest,
            rev_date=format_date(rev_date),
            generated=self.clock().strftime("%d/%m/%Y %H:%M"),
            groups=groups,
            total=len(items),
            total_in_rev=total_in_rev,
            diff=diff,
            diff_revisions=diff_revisions,
            display_value=display_value,
            format_date=format_date,
            pygments_css=pygments_css(),
        )
        return html, rev, rev_date

    def export_html(
        self,
        project_code: str,
        rev: int | None = None,
        out_dir: Path | None = None,
        changes: bool = True,
        compare_to: int | None = None,
        numbers=None,
        mark_in_progress: bool = False,
        progress: Callable[[int, int], None] | None = None,
        control_date: bool = False,
    ) -> ExportResult:
        """Write the HTML file. Exporting the current list is a milestone (GIANO-23): with
        ``mark_in_progress`` the exported items whose status is Aberto/Em análise/Aprovado
        move to "Em desenvolvimento" in the open revision, which then closes as
        "Exportação HTML" and is the revision in the file (with no change, the file shows the
        latest closed revision and nothing is created). Marking is only for the current list;
        the status changes and the file are all or nothing.

        ``progress(done, total)`` is called before the first status change and after each
        one (``total`` = items to mark), so a UI can show how far it got: on Turso every
        change is several network round trips.

        With ``control_date`` the exported items get today as their control date (not
        versioned: no revision, so any revision may be exported; skipped for an archived
        project, which is read-only). Also all or nothing with the file."""
        project = self.projects.require(project_code)
        latest = self.items.latest_revision(project.id)
        current = rev is None or rev == latest
        if mark_in_progress and not current:
            raise ValidationError(
                "Só é possível marcar os itens como \"Em desenvolvimento\" ao exportar a "
                f"última revisão (Rev. {latest})."
            )
        marked: list[str] = []
        control_date = control_date and project.active
        today = self.clock().date().isoformat()
        exported: list[ItemView] = []
        keys = selection_keys(numbers)
        with self.items.db.transaction():
            if mark_in_progress or control_date:
                exported = [
                    v for v in self.items.list_items(project.id, None if current else rev, archived=False)
                    if keys is None or v.key in keys
                ]
            if control_date:
                items_repo.set_control_date(self.items.db, [v.item_id for v in exported], today)
            if current and project.active:
                with self.items.batch(), self.items.acting("export"):
                    if mark_in_progress:
                        todo = [v for v in exported if v.data.status in MARKABLE]
                        if progress:
                            progress(0, len(todo))
                        # All of them in a fixed number of statements (``_save_many``).
                        self.items._save_many(
                            [(v, replace(v.data, status=ItemStatus.IN_PROGRESS)) for v in todo]
                        )
                        marked += [v.code for v in todo]
                        if progress and todo:
                            progress(len(marked), len(todo))
                    rev = self.items.close_for(project.id, "Exportação HTML")
            html, rev, rev_date = self.html(project, rev, changes, compare_to, numbers)
            day = rev_date[:10]
            folder = Path(out_dir) if out_dir else self.settings.export_dir
            path = folder / f"giano_{project.code}_rev{rev}_{day}.html"
            # Written inside the transaction: if the file fails, no status changes.
            folder.mkdir(parents=True, exist_ok=True)
            path.write_text(html, encoding="utf-8")
        summary = f"Rev. {rev} exportada para {path}"
        if mark_in_progress:
            summary += (
                f"; {len(marked)} itens marcados como Em desenvolvimento"
                + (f" ({', '.join(marked)})" if marked else "")
            )
        if control_date:
            summary += f"; data de controle {format_date(today)} em {len(exported)} itens"
        return ExportResult(
            path, html, summary, tuple(marked), len(exported) if control_date else 0
        )
