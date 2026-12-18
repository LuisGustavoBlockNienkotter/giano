"""Domain model: enums, value objects and pure comparison logic.

Identifiers are stored in English in the database; labels shown to the user are
in Portuguese (``.label``).
"""

from __future__ import annotations

import re
import unicodedata
from dataclasses import dataclass, field
from enum import StrEnum


class ItemType(StrEnum):
    IMPROVEMENT = "improvement"
    DISCUSSION = "discussion"
    ADJUSTMENT = "adjustment"

    @property
    def label(self) -> str:
        return {
            ItemType.IMPROVEMENT: "Melhoria",
            ItemType.DISCUSSION: "Discussão",
            ItemType.ADJUSTMENT: "Ajuste",
        }[self]

    @property
    def plural(self) -> str:
        return {
            ItemType.IMPROVEMENT: "Melhorias",
            ItemType.DISCUSSION: "Discussões",
            ItemType.ADJUSTMENT: "Ajustes",
        }[self]


class Priority(StrEnum):
    CRITICAL = "critical"
    HIGH = "high"
    MEDIUM = "medium"
    LOW = "low"

    @property
    def label(self) -> str:
        return {
            Priority.CRITICAL: "Crítica",
            Priority.HIGH: "Alta",
            Priority.MEDIUM: "Média",
            Priority.LOW: "Baixa",
        }[self]

    @property
    def rank(self) -> int:
        """Lower rank = more urgent (used for sorting)."""
        return list(Priority).index(self)


class ItemStatus(StrEnum):
    OPEN = "open"
    ANALYSIS = "analysis"
    APPROVED = "approved"
    IN_PROGRESS = "in_progress"
    # Done and waiting in a pull request: it may still come back with adjustments.
    DEVELOPED = "developed"
    DONE = "done"
    DISCARDED = "discarded"

    @property
    def label(self) -> str:
        return {
            ItemStatus.OPEN: "Aberto",
            ItemStatus.ANALYSIS: "Em análise",
            ItemStatus.APPROVED: "Aprovado",
            ItemStatus.IN_PROGRESS: "Em desenvolvimento",
            ItemStatus.DEVELOPED: "Desenvolvido",
            ItemStatus.DONE: "Concluído",
            ItemStatus.DISCARDED: "Descartado",
        }[self]

    @property
    def rank(self) -> int:
        return list(ItemStatus).index(self)


class NoteStatus(StrEnum):
    PENDING = "pending"
    PROCESSED = "processed"
    ARCHIVED = "archived"

    @property
    def label(self) -> str:
        return {
            NoteStatus.PENDING: "Pendente",
            NoteStatus.PROCESSED: "Processada",
            NoteStatus.ARCHIVED: "Arquivada",
        }[self]


DIFFICULTY_RANGE = range(1, 6)

_CODE_RE = re.compile(r"^[A-Z][A-Z0-9]{0,9}$")


class ValidationError(ValueError):
    """Raised when user-provided data is invalid. Message is user-facing (pt-BR)."""


def normalize_code(code: str) -> str:
    code = code.strip().upper()
    if not _CODE_RE.match(code):
        raise ValidationError(
            "Sigla inválida: use de 1 a 10 letras/números, começando por letra (ex.: MERC, P2K)."
        )
    return code


def normalize_tag(tag: str) -> str:
    return re.sub(r"\s+", "-", tag.strip().lower())


def normalize_tags(tags) -> tuple[str, ...]:
    """Normalize, de-duplicate and sort tags. Accepts an iterable or a comma-separated string."""
    if isinstance(tags, str):
        tags = tags.split(",")
    return tuple(sorted({t for t in (normalize_tag(x) for x in tags) if t}))


_RANGE_PART_RE = re.compile(r"^(\d+)(?:\s*-\s*(\d+))?$")


def parse_ranges(text: str, lo: int | None = None, hi: int | None = None) -> frozenset[int]:
    """Parse ``"1,3-5"`` into ``{1, 3, 4, 5}``. Spaces are ignored; ``5-3`` is accepted.

    ``lo``/``hi`` bound the allowed values. Raises ValidationError (pt-BR) on bad input.
    """
    values: set[int] = set()
    for part in text.replace(";", ",").split(","):
        part = part.strip()
        if not part:
            continue
        m = _RANGE_PART_RE.match(part)
        if not m:
            raise ValidationError(f"Intervalo inválido: '{part}'. Use números e faixas, ex.: 1,3-5.")
        a = int(m.group(1))
        b = int(m.group(2)) if m.group(2) else a
        a, b = min(a, b), max(a, b)
        if (lo is not None and a < lo) or (hi is not None and b > hi):
            raise ValidationError(f"Fora do intervalo permitido ({lo} a {hi}): '{part}'.")
        values.update(range(a, b + 1))
    if not values:
        raise ValidationError("Informe ao menos um número, ex.: 1,3-5.")
    return frozenset(values)


def format_ranges(values) -> str:
    """Inverse of parse_ranges: ``{1, 3, 4, 5}`` → ``"1,3-5"``."""
    nums = sorted(set(values))
    parts, i = [], 0
    while i < len(nums):
        j = i
        while j + 1 < len(nums) and nums[j + 1] == nums[j] + 1:
            j += 1
        parts.append(str(nums[i]) if i == j else f"{nums[i]}-{nums[j]}")
        i = j + 1
    return ",".join(parts)


ItemKey = tuple[int, int]  # (number, addendum): 33 → (33, 0), 33.1 → (33, 1)


def item_code(project_code: str, key: ItemKey) -> str:
    number, addendum = key
    return f"{project_code}-{number}.{addendum}" if addendum else f"{project_code}-{number}"


def format_item_key(key: ItemKey) -> str:
    number, addendum = key
    return f"{number}.{addendum}" if addendum else str(number)


_ITEM_REF_RE = re.compile(r"^(\d+)\.(\d+)$")


def parse_item_keys(text: str) -> frozenset[ItemKey]:
    """Parse an item selection: ``"1,3-5,33.1"`` → ``{(1,0), (3,0), (4,0), (5,0), (33,1)}``.

    Ranges select normal items only; an addendum is written ``NÚMERO.ADENDO``.
    """
    keys: set[ItemKey] = set()
    plain_parts: list[str] = []
    for part in text.replace(";", ",").split(","):
        m = _ITEM_REF_RE.match(part.strip())
        if m:
            number, addendum = int(m.group(1)), int(m.group(2))
            if number < 1 or addendum < 1:
                raise ValidationError(f"Item inválido: '{part.strip()}'. Use ex.: 33 ou 33.1.")
            keys.add((number, addendum))
        else:
            plain_parts.append(part)
    if any(p.strip() for p in plain_parts) or not keys:
        keys.update((n, 0) for n in parse_ranges(",".join(plain_parts), lo=1))
    return frozenset(keys)


def _fold(text: str) -> str:
    """Lowercase, no accents, ``_``/``-``/spaces collapsed: ``Em_Análise`` → ``em analise``."""
    ascii_text = unicodedata.normalize("NFKD", text).encode("ascii", "ignore").decode()
    return re.sub(r"[\s_-]+", " ", ascii_text.lower()).strip()


def parse_choice(enum_cls, text: str):
    """Find an enum member by its stored value or its Portuguese label, ignoring case,
    accents and ``_``/``-``: ``"em-analise"``, ``"Em análise"`` and ``"analysis"`` all work."""
    key = _fold(str(text))
    for member in enum_cls:
        if key in (_fold(member.value), _fold(member.label)):
            return member
    options = ", ".join(m.label for m in enum_cls)
    raise ValidationError(f"Valor inválido: '{text}'. Use um destes: {options}.")


def normalize_body(body: str) -> str:
    """Trailing whitespace is not a real change: strip it (and normalize newlines)."""
    return body.replace("\r\n", "\n").rstrip()


@dataclass(frozen=True)
class ItemData:
    """The versioned content of an item."""

    title: str
    type: ItemType = ItemType.IMPROVEMENT
    priority: Priority = Priority.MEDIUM
    difficulty: int = 3
    status: ItemStatus = ItemStatus.OPEN
    tags: tuple[str, ...] = ()
    body: str = ""
    # Archived items keep all their content but leave the normal list and the
    # exports; archiving/restoring is a versioned change like any other.
    archived: bool = False

    def normalized(self) -> ItemData:
        title = " ".join(self.title.split())
        if not title:
            raise ValidationError("O título é obrigatório.")
        try:
            difficulty = int(self.difficulty)
        except (TypeError, ValueError):
            raise ValidationError("Dificuldade deve ser um número de 1 a 5.") from None
        if difficulty not in DIFFICULTY_RANGE:
            raise ValidationError("Dificuldade deve ser um número de 1 a 5.")
        return ItemData(
            title=title,
            type=ItemType(self.type),
            priority=Priority(self.priority),
            difficulty=difficulty,
            status=ItemStatus(self.status),
            tags=normalize_tags(self.tags),
            body=normalize_body(self.body),
            archived=bool(self.archived),
        )


@dataclass(frozen=True)
class Project:
    id: int
    code: str
    name: str
    description: str
    active: bool
    created_at: str
    # Days an item stays "Concluído" before it is archived automatically (one of
    # AUTO_ARCHIVE_OPTIONS); None = off, only manual archiving (GIANO-4).
    auto_archive_days: int | None = None


# The choices of automatic archiving: days and their label (None = off).
AUTO_ARCHIVE_OPTIONS: tuple[tuple[int | None, str], ...] = (
    (None, "Desativado"),
    (7, "7 dias"),
    (15, "15 dias"),
    (30, "30 dias"),
    (90, "3 meses"),
    (180, "6 meses"),
)


def auto_archive_label(days: int | None) -> str:
    """The label of an automatic archiving setting (``Desativado``, ``3 meses``...)."""
    return dict(AUTO_ARCHIVE_OPTIONS).get(days, f"{days} dias")


@dataclass(frozen=True)
class RevisionChange:
    """The net change of one item in a revision, e.g. ``MERC-3: status Aberto → Concluído``."""

    item_id: int
    summary: str


@dataclass(frozen=True)
class Revision:
    """A numbered state of a project's list. One revision may change several items (a
    block of changes); ``changes`` has one line per item, in the order they were first
    changed. An open revision (``is_open``) is the latest one and still collects changes."""

    project_id: int
    number: int
    created_at: str
    summary: str
    is_open: bool = False
    changes: tuple[RevisionChange, ...] = ()

    @property
    def item_ids(self) -> set[int]:
        return {c.item_id for c in self.changes}

    @property
    def title(self) -> str:
        """The summary to show (an open revision may not have one yet)."""
        if self.summary:
            return self.summary
        if self.is_open:
            n = len(self.changes)
            return f"Em aberto ({n} {'alteração' if n == 1 else 'alterações'})"
        return ""


@dataclass(frozen=True)
class ItemView:
    """An item as it is at a given revision."""

    item_id: int
    project_id: int
    project_code: str
    number: int
    version_id: int
    rev_start: int
    rev_end: int | None
    data: ItemData
    source_note_id: int | None = None
    # 0 = a normal item; N > 0 = the N-th addendum of item ``number`` (MERC-33.1).
    addendum: int = 0
    # When the item (or addendum) was created, ISO date/time.
    created_at: str = ""
    # The user's control date (ISO ``YYYY-MM-DD``), not versioned: the same at every
    # revision. Set by the HTML export (today) or by hand.
    control_date: str | None = None

    @property
    def key(self) -> ItemKey:
        """``(number, addendum)``: identifies the item in its project and sorts addenda
        right after their original item."""
        return (self.number, self.addendum)

    @property
    def code(self) -> str:
        return item_code(self.project_code, self.key)

    @property
    def is_addendum(self) -> bool:
        return self.addendum > 0

    @property
    def parent_code(self) -> str | None:
        """Code of the original item of an addendum (``MERC-33`` for ``MERC-33.1``)."""
        return f"{self.project_code}-{self.number}" if self.addendum else None


# A pull/merge request page: GitHub (/pull/12), GitLab (/-/merge_requests/12), Bitbucket
# (/pull-requests/12), Azure DevOps (/pullrequest/12). Group 0 = the canonical URL.
_PR_RE = re.compile(
    r"^https?://[^/\s]+/(.+?)/(?:-/)?(?:pull|pulls|merge_requests|pull-requests|pullrequest)/(\d+)",
    re.IGNORECASE,
)


def normalize_pr_url(url: str, validate: bool = True) -> str:
    """The URL of a pull request as it is stored: a known PR page is cut after its number
    (``.../pull/12/files`` → ``.../pull/12``); any other http(s) URL is kept."""
    url = url.strip().rstrip("/")
    m = _PR_RE.match(url)
    if m:
        return m.group(0)
    if validate and not re.match(r"^https?://\S+$", url, re.IGNORECASE):
        raise ValidationError("Informe o endereço do PR (https://...).")
    return url


def pr_label(url: str) -> str:
    """``owner/repo#12`` for a known PR page; the URL otherwise."""
    m = _PR_RE.match(url.strip())
    return f"{m.group(1).replace('/_git/', '/')}#{m.group(2)}" if m else url.strip()


class PrState(StrEnum):
    """The status of a pull request as last read from GitHub (by the desktop app)."""

    OPEN = "open"
    MERGED = "merged"
    CLOSED = "closed"  # closed without merge

    @property
    def label(self) -> str:
        return {
            PrState.OPEN: "Aberto",
            PrState.MERGED: "Mergeado",
            PrState.CLOSED: "Fechado sem merge",
        }[self]


@dataclass(frozen=True)
class ItemPr:
    """A pull request linked to an item. Not versioned (like the control date): the same
    at every revision. Linking one moves the item to "Desenvolvido" (a versioned change).
    ``state`` is the status last read from GitHub (``None`` = never read, or not GitHub)."""

    id: int
    item_id: int
    url: str
    created_at: str
    state: PrState | None = None
    merged_at: str | None = None
    checked_at: str | None = None
    # A PR of the item's group (GIANO-18.2: ``group_prs``), shown with the item's own PRs;
    # ``id`` is then the id in ``group_prs``. ``None`` = linked to the item itself.
    group_id: int | None = None
    group_number: int | None = None

    @property
    def label(self) -> str:
        return pr_label(self.url)

    @property
    def group_code(self) -> str | None:
        return f"G{self.group_number}" if self.group_number is not None else None


@dataclass(frozen=True)
class PrSummary:
    """The pull requests of one item at a glance (the list's indicator and filter).

    ``kind``: ``merged`` (at least one merged and none still open: a PR closed without
    merge was replaced), ``partial`` (some merged, some open), ``open``, ``closed`` (every
    one closed without merge) or ``unknown`` (never read). ``merged`` / ``total`` count the
    PRs that were not closed without merge."""

    kind: str
    merged: int
    total: int
    label: str


def pr_summary(prs: list[ItemPr]) -> PrSummary | None:
    """The summary of an item's pull requests; ``None`` without any."""
    if not prs:
        return None
    merged = sum(1 for p in prs if p.state is PrState.MERGED)
    closed = sum(1 for p in prs if p.state is PrState.CLOSED)
    pending = len(prs) - merged - closed  # open or never read
    known_open = sum(1 for p in prs if p.state is PrState.OPEN)
    total = merged + pending
    if merged and not pending:
        return PrSummary("merged", merged, total, "PR mergeado" if merged == 1 else "PRs mergeados")
    if merged:
        return PrSummary("partial", merged, total, f"PRs: {merged} de {total} mergeados")
    if known_open:
        return PrSummary("open", 0, total, "PR aberto" if total == 1 else "PRs abertos")
    if not pending:
        return PrSummary("closed", 0, 0, "PR fechado" if closed == 1 else "PRs fechados")
    return PrSummary("unknown", 0, total, "PR vinculado" if total == 1 else "PRs vinculados")


# ---------------------------------------------------------------------------
# Groups of items (GIANO-18): not versioned, like PRs and the control date
# ---------------------------------------------------------------------------

# The fixed palette (key stored in the database, label); the interface maps each key to a
# color readable in the light and the dark theme.
GROUP_COLORS: tuple[tuple[str, str], ...] = (
    ("blue", "Azul"),
    ("emerald", "Verde"),
    ("orange", "Laranja"),
    ("violet", "Roxo"),
    ("pink", "Rosa"),
    ("cyan", "Ciano"),
    ("amber", "Amarelo"),
    ("red", "Vermelho"),
    ("lime", "Lima"),
    ("indigo", "Anil"),
)


def normalize_group_color(color: str) -> str:
    """A palette key from its key or label (``Verde``, ``emerald``)."""
    key = _fold(color)
    for value, label in GROUP_COLORS:
        if key in (value, _fold(label)):
            return value
    options = ", ".join(label.lower() for _, label in GROUP_COLORS)
    raise ValidationError(f"Cor inválida: '{color}'. Use uma destas: {options}.")


def next_group_color(used) -> str:
    """The first palette color no group uses; with every one in use, the least used."""
    counts = {value: 0 for value, _ in GROUP_COLORS}
    for c in used:
        if c in counts:
            counts[c] += 1
    least = min(counts.values())
    return next(value for value, _ in GROUP_COLORS if counts[value] == least)


_GROUP_REF_RE = re.compile(r"^(?:[A-Z][A-Z0-9]{0,9}-)?G?(\d+)$", re.IGNORECASE)


def parse_group_number(text: str) -> int | None:
    """``G3``, ``g3``, ``3`` or ``MERC-G3`` → 3; anything else (a name) → ``None``."""
    m = _GROUP_REF_RE.match(text.strip())
    return int(m.group(1)) if m else None


def group_search_snippet(number: int, name: str, text: str) -> str | None:
    """Search by group name (GIANO-18.3): ``None`` when ``text`` does not find the group,
    else ``Grupo G1 · [Feature] grupos`` (the words found between ``[ ]``, like the FTS
    snippets). Every word of ``text`` must start a word of the name (case and accents
    ignored), or be the code (``g1``). Same rules as ``domain::group_search_snippet``."""
    tokens = re.findall(r"\w+", _fold(text))
    if not tokens:
        return None
    words = name.split()
    folded = [re.findall(r"\w+", _fold(w)) for w in words]
    code = f"g{number}"
    hit: set[int] = set()
    for t in tokens:
        found = [i for i, parts in enumerate(folded) if any(p.startswith(t) for p in parts)]
        if not found and t != code:
            return None
        hit.update(found)
    marked = " ".join(f"[{w}]" if i in hit else w for i, w in enumerate(words))
    return f"Grupo G{number} · {marked}"


class GroupStatus(StrEnum):
    """The status of a group, derived from its items (``group_summary``)."""

    OPEN = "open"
    IN_PROGRESS = "in_progress"
    DEVELOPED = "developed"
    DONE = "done"

    @property
    def label(self) -> str:
        return {
            GroupStatus.OPEN: "Aberto",
            GroupStatus.IN_PROGRESS: "Em andamento",
            GroupStatus.DEVELOPED: "Desenvolvido",
            GroupStatus.DONE: "Concluído",
        }[self]


@dataclass(frozen=True)
class GroupData:
    """What the user edits in a group. ``difficulty``/``priority`` ``None`` = automatic
    (the highest among the group's items)."""

    name: str
    color: str
    description: str = ""
    difficulty: int | None = None
    priority: Priority | None = None

    def normalized(self) -> GroupData:
        name = " ".join(self.name.split())
        if not name:
            raise ValidationError("O nome do grupo é obrigatório.")
        difficulty = self.difficulty
        if difficulty is not None:
            try:
                difficulty = int(difficulty)
            except (TypeError, ValueError):
                raise ValidationError("Dificuldade deve ser um número de 1 a 5.") from None
            if difficulty not in DIFFICULTY_RANGE:
                raise ValidationError("Dificuldade deve ser um número de 1 a 5.")
        return GroupData(
            name=name,
            color=normalize_group_color(self.color),
            description=normalize_body(self.description),
            difficulty=difficulty,
            priority=Priority(self.priority) if self.priority is not None else None,
        )


@dataclass(frozen=True)
class GroupMember:
    """An item in a group: its order there and when it joined (not versioned)."""

    item_id: int
    group_id: int
    position: int
    added_at: str


@dataclass(frozen=True)
class ItemGroup:
    id: int
    project_id: int
    number: int
    data: GroupData
    archived: bool
    created_at: str
    # The items, in the group's order.
    members: tuple[GroupMember, ...] = ()

    @property
    def code(self) -> str:
        return f"G{self.number}"

    @property
    def name(self) -> str:
        return self.data.name

    @property
    def item_ids(self) -> list[int]:
        return [m.item_id for m in self.members]


@dataclass(frozen=True)
class GroupSummary:
    """A group at a glance, from its items that are not archived: the difficulty and the
    priority in effect (``*_auto``: computed, not set by hand; ``None`` without items),
    progress (``done`` of ``total``, discarded items left out) and the derived status."""

    difficulty: int | None
    difficulty_auto: bool
    priority: Priority | None
    priority_auto: bool
    done: int
    total: int
    status: GroupStatus


_STARTED = {ItemStatus.IN_PROGRESS, ItemStatus.DEVELOPED, ItemStatus.DONE}


def group_summary(group: ItemGroup, items: list[ItemView]) -> GroupSummary:
    """The summary of a group; ``items`` = the views of its members (missing or deleted
    ones are simply absent). Same rules as ``domain::group_summary`` in Rust."""
    live = [v for v in items if not v.data.archived]
    counted = [v for v in live if v.data.status is not ItemStatus.DISCARDED]
    done = sum(1 for v in counted if v.data.status is ItemStatus.DONE)
    total = len(counted)
    if total and done == total:
        status = GroupStatus.DONE
    elif total and all(v.data.status in (ItemStatus.DEVELOPED, ItemStatus.DONE) for v in counted):
        status = GroupStatus.DEVELOPED
    elif any(v.data.status in _STARTED for v in counted):
        status = GroupStatus.IN_PROGRESS
    else:
        status = GroupStatus.OPEN
    auto_difficulty = max((v.data.difficulty for v in live), default=None)
    auto_priority = min((v.data.priority for v in live), key=lambda p: p.rank, default=None)
    d = group.data
    return GroupSummary(
        difficulty=d.difficulty if d.difficulty is not None else auto_difficulty,
        difficulty_auto=d.difficulty is None,
        priority=d.priority if d.priority is not None else auto_priority,
        priority_auto=d.priority is None,
        done=done,
        total=total,
        status=status,
    )


@dataclass(frozen=True)
class Note:
    id: int
    note_date: str
    name: str
    project_id: int | None
    body: str
    status: NoteStatus
    created_at: str
    updated_at: str
    project_code: str | None = None


# ---------------------------------------------------------------------------
# Comparison (shared by revision summaries and diffs)
# ---------------------------------------------------------------------------

FIELD_LABELS = {
    "title": "título",
    "type": "tipo",
    "priority": "prioridade",
    "difficulty": "dificuldade",
    "status": "status",
    "tags": "tags",
    "body": "corpo",
    "archived": "arquivado",
}


@dataclass(frozen=True)
class FieldChange:
    field: str
    old: object
    new: object

    @property
    def label(self) -> str:
        return FIELD_LABELS[self.field]

    def describe(self) -> str:
        """Short human description, e.g. ``prioridade Alta → Média``."""
        if self.field == "body":
            return "corpo alterado"
        if self.field == "archived":
            return "arquivado" if self.new else "restaurado do arquivo"
        if self.field == "title":
            return f'título "{_shorten(self.old)}" → "{_shorten(self.new)}"'
        if self.field == "tags":
            old, new = set(self.old), set(self.new)
            parts = [f"+{t}" for t in sorted(new - old)] + [f"−{t}" for t in sorted(old - new)]
            return "tags " + " ".join(parts)
        return f"{self.label} {display_value(self.field, self.old)} → {display_value(self.field, self.new)}"


def display_value(field_name: str, value: object) -> str:
    if value is None:
        return ""
    if field_name in ("type", "priority", "status"):
        return value.label  # type: ignore[union-attr]
    if field_name == "tags":
        return ", ".join(value) if value else "—"  # type: ignore[arg-type]
    if field_name == "difficulty":
        return f"{value}/5"
    if field_name == "archived":
        return "sim" if value else "não"
    return str(value)


def _shorten(text: object, limit: int = 40) -> str:
    s = str(text)
    return s if len(s) <= limit else s[: limit - 1] + "…"


def compare_items(old: ItemData, new: ItemData) -> list[FieldChange]:
    changes: list[FieldChange] = []
    for name in ("title", "type", "priority", "difficulty", "status", "tags", "body", "archived"):
        a, b = getattr(old, name), getattr(new, name)
        if a != b:
            changes.append(FieldChange(name, a, b))
    return changes


@dataclass
class ItemChange:
    old: ItemView
    new: ItemView
    changes: list[FieldChange] = field(default_factory=list)

    @property
    def code(self) -> str:
        return self.new.code


@dataclass
class RevisionDiff:
    project: Project
    rev_from: int
    rev_to: int
    added: list[ItemView] = field(default_factory=list)
    removed: list[ItemView] = field(default_factory=list)
    changed: list[ItemChange] = field(default_factory=list)

    @property
    def is_empty(self) -> bool:
        return not (self.added or self.removed or self.changed)
