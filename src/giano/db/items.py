"""Repository: items, append-only item versions, tags and revisions.

This module only knows SQL. The revision rules (when to create a revision,
summaries, diffs) live in :mod:`giano.services.items`.

On Turso every statement is a round trip, so writes touching several items use one
statement for all of them (multi-row INSERT ... RETURNING, ``WHERE id IN (...)``), tags
are linked by name without reading their ids, and revisions are referred to by
``(project_id, number)`` (unique), so a new one never needs its id read back. Same rules
as ``desktop/crates/giano-core/src/db/items.rs`` (GIANO-15.1).
"""

from __future__ import annotations

import sqlite3
from dataclasses import replace

from giano.db.connection import Database
from giano.domain import (
    ItemData,
    ItemStatus,
    ItemType,
    ItemView,
    Priority,
    Revision,
    RevisionChange,
)

# ---------------------------------------------------------------------------
# Revisions
# ---------------------------------------------------------------------------


def latest_revision_number(db: Database, project_id: int) -> int:
    r = db.query_one("SELECT MAX(number) FROM revisions WHERE project_id = ?", (project_id,))
    return int(r[0] or 0)


def last_revision(db: Database, project_id: int) -> tuple[int, int, bool, str] | None:
    """``(id, number, is_open, created_at)`` of the latest revision (an open revision is
    always the latest; its ``created_at`` is when it was opened), or ``None`` for a project
    without revisions. One query."""
    r = db.query_one(
        "SELECT id, number, is_open, created_at FROM revisions WHERE project_id = ? "
        "ORDER BY number DESC LIMIT 1",
        (project_id,),
    )
    return (int(r["id"]), int(r["number"]), bool(r["is_open"]), r["created_at"]) if r else None


# Inside an UPDATE of ``revisions``: the revision has changes / its last change (the latest
# item event of the revision, or its opening for one without events).
_HAS_CHANGES = "EXISTS (SELECT 1 FROM revision_changes c WHERE c.revision_id = revisions.id)"
_LAST_CHANGE = """COALESCE((SELECT MAX(e.at) FROM item_events e JOIN items i ON i.id = e.item_id
                   WHERE i.project_id = revisions.project_id AND e.revision = revisions.number),
                  revisions.created_at)"""


def roll_open_revision(db: Database, revision_id: int, now: str) -> bool:
    """The day turned with the project's revision still open (GIANO-23): with changes it
    closes, dated at its last change, with the summary "Alterações de DD/MM/AAAA" (unless it
    already has one); empty, it stays open and its opening moves to ``now`` (the timer
    restarts). ONE statement. Returns ``True`` when it closed."""
    day = lambda col: f"substr({col}, 9, 2) || '/' || substr({col}, 6, 2) || '/' || substr({col}, 1, 4)"  # noqa: E731
    r = db.query_one(
        f"""UPDATE revisions SET
               is_open = CASE WHEN {_HAS_CHANGES} THEN 0 ELSE 1 END,
               summary = CASE WHEN {_HAS_CHANGES} AND summary = ''
                              THEN 'Alterações de ' || {day(_LAST_CHANGE)} ELSE summary END,
               created_at = CASE WHEN {_HAS_CHANGES} THEN {_LAST_CHANGE} ELSE ? END
           WHERE id = ? RETURNING is_open""",
        (now, revision_id),
    )
    return r is not None and not r["is_open"]


def insert_events(db: Database, events: list[tuple]) -> None:
    """Record item events (GIANO-23): ``(item_id, at, kind, from_status, to_status, source,
    revision)``. ONE statement for all; an ``edited`` event is kept once per item and
    revision (the timeline shows "Editado" once per revision, without a diff)."""
    for chunk in _chunks(events):
        marks = ", ".join(["(?, ?, ?, ?, ?, ?, ?)"] * len(chunk))
        params = [v for e in chunk for v in e]
        db.execute(
            f"""INSERT INTO item_events (item_id, at, kind, from_status, to_status, source, revision)
                SELECT x.column1, x.column2, x.column3, x.column4, x.column5, x.column6, x.column7
                FROM (VALUES {marks}) x
                WHERE x.column3 <> 'edited' OR NOT EXISTS (
                    SELECT 1 FROM item_events e
                    WHERE e.item_id = x.column1 AND e.revision = x.column7 AND e.kind = 'edited')""",
            params,
        )


def item_events(db: Database, item_id: int) -> list[dict]:
    """The events of an item, oldest first."""
    rows = db.query(
        """SELECT at, kind, from_status, to_status, source, revision FROM item_events
           WHERE item_id = ? ORDER BY id""",
        (item_id,),
    )
    return [dict(
        at=r["at"], kind=r["kind"], from_status=r["from_status"], to_status=r["to_status"],
        source=r["source"], revision=r["revision"],
    ) for r in rows]


def insert_revision(
    db: Database, project_id: int, number: int, now: str, summary: str, is_open: bool = False
) -> int:
    cur = db.execute(
        """INSERT INTO revisions (project_id, number, created_at, summary, is_open)
           VALUES (?, ?, ?, ?, ?)""",
        (project_id, number, now, summary, int(is_open)),
    )
    return int(cur.lastrowid)


# The revision ``(project_id, number)`` inside another statement.
_REVISION_ID = "(SELECT id FROM revisions WHERE project_id = ? AND number = ?)"

# Rows per multi-row statement (far below SQLite's parameter limit).
_CHUNK = 200


def _chunks(seq: list, size: int = _CHUNK):
    for i in range(0, len(seq), size):
        yield seq[i : i + size]


def set_changes(db: Database, project_id: int, number: int, lines: list[tuple[int, str]]) -> None:
    """Record (or replace) the net change of these items in revision ``number``: one
    statement for all of them."""
    for chunk in _chunks(lines):
        marks = ", ".join([f"({_REVISION_ID}, ?, ?)"] * len(chunk))
        params: list = []
        for item_id, line in chunk:
            params += [project_id, number, item_id, line]
        db.execute(
            f"""INSERT INTO revision_changes (revision_id, item_id, summary) VALUES {marks}
                ON CONFLICT (revision_id, item_id) DO UPDATE SET summary = excluded.summary""",
            params,
        )


def delete_change_in(db: Database, project_id: int, number: int, item_id: int) -> None:
    """The item leaves revision ``number``."""
    delete_changes_in(db, project_id, number, [item_id])


def delete_changes_in(db: Database, project_id: int, number: int, item_ids: list[int]) -> None:
    """These items leave revision ``number``: one statement."""
    for chunk in _chunks(item_ids, 500):
        marks = ", ".join("?" * len(chunk))
        db.execute(
            f"DELETE FROM revision_changes WHERE revision_id = {_REVISION_ID} AND item_id IN ({marks})",
            (project_id, number, *chunk),
        )


def update_revision(
    db: Database, revision_id: int, summary: str, is_open: bool, created_at: str | None = None
) -> None:
    if created_at is None:
        db.execute(
            "UPDATE revisions SET summary = ?, is_open = ? WHERE id = ?",
            (summary, int(is_open), revision_id),
        )
    else:
        db.execute(
            "UPDATE revisions SET summary = ?, is_open = ?, created_at = ? WHERE id = ?",
            (summary, int(is_open), created_at, revision_id),
        )


def delete_revision(db: Database, revision_id: int) -> None:
    """Only for a revision that ended up with no change (no version points to it)."""
    db.execute("DELETE FROM revision_changes WHERE revision_id = ?", (revision_id,))
    db.execute("DELETE FROM revisions WHERE id = ?", (revision_id,))


def change_lines(db: Database, revision_id: int) -> list[str]:
    rows = db.query(
        "SELECT summary FROM revision_changes WHERE revision_id = ? ORDER BY id", (revision_id,)
    )
    return [r[0] for r in rows]


_REVISION_COLUMNS = (
    "r.id, r.project_id, r.number, r.created_at, r.summary, r.is_open, "
    "c.item_id AS change_item, c.summary AS change_summary"
)
_REVISION_JOIN = "FROM revisions r LEFT JOIN revision_changes c ON c.revision_id = r.id"


def _revisions(rows) -> list[Revision]:
    """Group the rows of revisions LEFT JOIN changes (ordered by revision, then change)."""
    out: list[Revision] = []
    changes: dict[int, list[RevisionChange]] = {}
    for r in rows:
        if not out or out[-1].number != r["number"]:
            out.append(
                Revision(
                    r["project_id"], r["number"], r["created_at"], r["summary"], bool(r["is_open"])
                )
            )
            changes[r["number"]] = []
        if r["change_item"] is not None:
            changes[r["number"]].append(RevisionChange(r["change_item"], r["change_summary"]))
    return [replace(rev, changes=tuple(changes[rev.number])) for rev in out]


def list_revisions(db: Database, project_id: int) -> list[Revision]:
    """All revisions of a project with their changes, newest first. One query."""
    rows = db.query(
        f"SELECT {_REVISION_COLUMNS} {_REVISION_JOIN} WHERE r.project_id = ? "
        "ORDER BY r.number DESC, c.id",
        (project_id,),
    )
    return _revisions(rows)


def get_revision(db: Database, project_id: int, number: int) -> Revision | None:
    rows = db.query(
        f"SELECT {_REVISION_COLUMNS} {_REVISION_JOIN} WHERE r.project_id = ? AND r.number = ? "
        "ORDER BY c.id",
        (project_id, number),
    )
    revs = _revisions(rows)
    return revs[0] if revs else None


def get_open_revision(db: Database, project_id: int) -> Revision | None:
    last = last_revision(db, project_id)
    return get_revision(db, project_id, last[1]) if last and last[2] else None


# ---------------------------------------------------------------------------
# Items and versions
# ---------------------------------------------------------------------------


def next_item_number(db: Database, project_id: int) -> int:
    r = db.query_one("SELECT MAX(number) FROM items WHERE project_id = ?", (project_id,))
    return int(r[0] or 0) + 1


def next_addendum_number(db: Database, project_id: int, number: int) -> int:
    r = db.query_one(
        "SELECT MAX(addendum) FROM items WHERE project_id = ? AND number = ?", (project_id, number)
    )
    return int(r[0] or 0) + 1


def insert_item(
    db: Database,
    project_id: int,
    number: int,
    source_note_id: int | None,
    now: str,
    addendum: int = 0,
) -> int:
    cur = db.execute(
        """INSERT INTO items (project_id, number, addendum, source_note_id, created_at)
           VALUES (?, ?, ?, ?, ?)""",
        (project_id, number, addendum, source_note_id, now),
    )
    return int(cur.lastrowid)


def insert_next_item(
    db: Database,
    project_id: int,
    addendum_of: int | None,
    source_note_id: int | None,
    now: str,
) -> tuple[int, int, int]:
    """Insert an item with the next number of the project (or, with ``addendum_of``, the
    next addendum of that number) in ONE statement. Returns ``(id, number, addendum)``."""
    if addendum_of is None:
        r = db.query_one(
            """INSERT INTO items (project_id, number, addendum, source_note_id, created_at)
               VALUES (?, (SELECT COALESCE(MAX(number), 0) + 1 FROM items WHERE project_id = ?),
                       0, ?, ?)
               RETURNING id, number, addendum""",
            (project_id, project_id, source_note_id, now),
        )
    else:
        r = db.query_one(
            """INSERT INTO items (project_id, number, addendum, source_note_id, created_at)
               VALUES (?, ?, (SELECT COALESCE(MAX(addendum), 0) + 1 FROM items
                              WHERE project_id = ? AND number = ?), ?, ?)
               RETURNING id, number, addendum""",
            (project_id, addendum_of, project_id, addendum_of, source_note_id, now),
        )
    assert r is not None
    return int(r["id"]), int(r["number"]), int(r["addendum"])


def insert_version(db: Database, item_id: int, rev_start: int, data: ItemData) -> int:
    return insert_versions(db, [(item_id, rev_start, data)])[0]


def insert_versions(db: Database, versions: list[tuple[int, int, ItemData]]) -> list[int]:
    """Insert new versions (at most one per item), returning their ids in the same order.
    A fixed number of statements: the versions, the tags (by name) and the search rows."""
    ids: dict[int, int] = {}
    for chunk in _chunks(versions):
        marks = ", ".join(["(?, ?, NULL, ?, ?, ?, ?, ?, ?, ?)"] * len(chunk))
        params: list = []
        for item_id, rev_start, data in chunk:
            params += [
                item_id,
                rev_start,
                data.title,
                data.type.value,
                data.priority.value,
                data.difficulty,
                data.status.value,
                data.body,
                int(data.archived),
            ]
        rows = db.query(
            f"""INSERT INTO item_versions
                    (item_id, rev_start, rev_end, title, type, priority, difficulty, status,
                     body, archived)
                VALUES {marks} RETURNING id, item_id""",
            params,
        )
        ids.update({int(r["item_id"]): int(r["id"]) for r in rows})
    version_ids = [ids[item_id] for item_id, _, _ in versions]
    pairs = [(vid, data) for vid, (_, _, data) in zip(version_ids, versions)]
    _insert_tags(db, pairs)
    for chunk in _chunks(pairs):
        marks = ", ".join(["(?, ?, ?, ?)"] * len(chunk))
        params = []
        for vid, data in chunk:
            params += [vid, data.title, data.body, " ".join(data.tags)]
        db.execute(f"INSERT INTO item_fts (rowid, title, body, tags) VALUES {marks}", params)
    return version_ids


def _insert_tags(db: Database, versions: list[tuple[int, ItemData]]) -> None:
    """The tags of new versions without reading the tag ids: create the missing names, then
    link by name (``tags.name`` is unique, case-insensitive)."""
    names = sorted({t for _, d in versions for t in d.tags})
    if not names:
        return
    for chunk in _chunks(names):
        marks = ", ".join(["(?)"] * len(chunk))
        db.execute(f"INSERT OR IGNORE INTO tags (name) VALUES {marks}", chunk)
    links = [(vid, t) for vid, d in versions for t in d.tags]
    for chunk in _chunks(links):
        marks = ", ".join(["(?, ?)"] * len(chunk))
        params = [v for pair in chunk for v in pair]
        db.execute(
            f"""INSERT INTO item_version_tags (version_id, tag_id)
                SELECT x.column1, t.id FROM (VALUES {marks}) x JOIN tags t ON t.name = x.column2""",
            params,
        )


def set_control_date(db: Database, item_ids: list[int], day: str | None) -> None:
    """Set (or clear, ``None``) the control date of these items. Not versioned. One
    statement for all of them (each statement is a round trip on Turso)."""
    if not item_ids:
        return
    marks = ", ".join("?" * len(item_ids))
    db.execute(f"UPDATE items SET control_date = ? WHERE id IN ({marks})", (day, *item_ids))


def close_version(db: Database, version_id: int, rev_end: int) -> None:
    close_versions(db, [version_id], rev_end)


def close_versions(db: Database, version_ids: list[int], rev_end: int) -> None:
    """Close these current versions with ``rev_end``: one statement for all of them."""
    for chunk in _chunks(version_ids, 500):
        marks = ", ".join("?" * len(chunk))
        cur = db.execute(
            f"UPDATE item_versions SET rev_end = ? WHERE id IN ({marks}) AND rev_end IS NULL",
            (rev_end, *chunk),
        )
        if cur.rowcount != len(chunk):
            raise RuntimeError(f"Versões {chunk} não estão todas vigentes")


def reopen_version(db: Database, version_id: int) -> None:
    """Make a closed version current again (its successor, created in a revision that is
    still collecting changes, was undone)."""
    reopen_versions(db, [version_id])


def reopen_versions(db: Database, version_ids: list[int]) -> None:
    for chunk in _chunks(version_ids, 500):
        marks = ", ".join("?" * len(chunk))
        db.execute(f"UPDATE item_versions SET rev_end = NULL WHERE id IN ({marks})", chunk)


def delete_version(db: Database, version_id: int) -> None:
    """Remove a version created by the open revision, when the same item changes again in
    that revision. Versions of finished revisions are never deleted."""
    delete_versions(db, [version_id])


def delete_versions(db: Database, version_ids: list[int]) -> None:
    """``delete_version`` for several versions: three statements for all of them."""
    for chunk in _chunks(version_ids, 500):
        marks = ", ".join("?" * len(chunk))
        db.execute(f"DELETE FROM item_version_tags WHERE version_id IN ({marks})", chunk)
        db.execute(f"DELETE FROM item_fts WHERE rowid IN ({marks})", chunk)
        db.execute(f"DELETE FROM item_versions WHERE id IN ({marks})", chunk)


_SELECT = """
SELECT i.id AS item_id, i.project_id, p.code AS project_code, i.number, i.addendum,
       i.source_note_id, i.created_at, i.control_date,
       v.id AS version_id, v.rev_start, v.rev_end, v.title, v.type, v.priority,
       v.difficulty, v.status, v.body, v.archived,
       (SELECT group_concat(name, char(31)) FROM (
            SELECT t.name FROM item_version_tags vt JOIN tags t ON t.id = vt.tag_id
            WHERE vt.version_id = v.id ORDER BY t.name)) AS tags
FROM items i
JOIN projects p ON p.id = i.project_id
JOIN item_versions v ON v.item_id = i.id
"""

_AT_REVISION = "v.rev_start <= :rev AND (v.rev_end IS NULL OR v.rev_end > :rev)"


def _view(r: sqlite3.Row) -> ItemView:
    tags = tuple(sorted(r["tags"].split("\x1f"))) if r["tags"] else ()
    return ItemView(
        item_id=r["item_id"],
        project_id=r["project_id"],
        project_code=r["project_code"],
        number=r["number"],
        version_id=r["version_id"],
        rev_start=r["rev_start"],
        rev_end=r["rev_end"],
        source_note_id=r["source_note_id"],
        addendum=r["addendum"],
        created_at=r["created_at"],
        control_date=r["control_date"],
        data=ItemData(
            title=r["title"],
            type=ItemType(r["type"]),
            priority=Priority(r["priority"]),
            difficulty=r["difficulty"],
            status=ItemStatus(r["status"]),
            tags=tags,
            body=r["body"],
            archived=bool(r["archived"]),
        ),
    )


def list_at_revision(db: Database, project_id: int, rev: int) -> list[ItemView]:
    rows = db.query(
        _SELECT + f" WHERE i.project_id = :project AND {_AT_REVISION} ORDER BY i.number, i.addendum",
        {"project": project_id, "rev": rev},
    )
    return [_view(r) for r in rows]


def done_before(db: Database, project_id: int, cutoff: str) -> list[ItemView]:
    """Current items of a project that have been "Concluído" (and in the list) since a
    revision created before ``cutoff`` (ISO date-time), in ONE query. The start is the
    revision where the current run of versions with status ``done`` and not archived began:
    the ``rev_end`` of the latest version that was not done or was archived (restoring a
    done item restarts the count), or the item's first version; or, if later, the latest
    event (GIANO-23) that made it done or restored it: inside the open revision the version
    is rewritten, so a bounce (done → in progress → done) only shows in the events."""
    rows = db.query(
        _SELECT
        + """
        JOIN revisions r ON r.project_id = i.project_id AND r.number = COALESCE(
            (SELECT MAX(p.rev_end) FROM item_versions p
             WHERE p.item_id = i.id AND p.rev_end IS NOT NULL
               AND (p.status <> 'done' OR p.archived = 1)),
            (SELECT MIN(f.rev_start) FROM item_versions f WHERE f.item_id = i.id))
        WHERE i.project_id = :project AND v.rev_end IS NULL AND v.status = 'done'
          AND v.archived = 0
          AND MAX(r.created_at, COALESCE((SELECT MAX(e.at) FROM item_events e
                WHERE e.item_id = i.id
                  AND ((e.kind = 'status' AND e.to_status = 'done') OR e.kind = 'restored')),
              '')) < :cutoff
        ORDER BY i.number, i.addendum""",
        {"project": project_id, "cutoff": cutoff},
    )
    return [_view(r) for r in rows]


def get_current(db: Database, item_id: int) -> ItemView | None:
    r = db.query_one(_SELECT + " WHERE i.id = ? AND v.rev_end IS NULL", (item_id,))
    return _view(r) if r else None


def get_current_for_change(
    db: Database, item_id: int
) -> tuple[ItemView, bool, tuple[int, int, bool, str] | None] | None:
    """An item about to change, read in ONE query with what the change needs:
    ``(view, project active, latest revision of the project as in last_revision)``."""
    r = db.query_one(
        _SELECT.replace(
            "\nFROM items i",
            """, p.active AS project_active,
                lr.id AS last_id, lr.number AS last_number, lr.is_open AS last_open,
                lr.created_at AS last_at
FROM items i""",
            1,
        )
        + """ LEFT JOIN revisions lr ON lr.project_id = i.project_id
                AND lr.number = (SELECT MAX(number) FROM revisions WHERE project_id = i.project_id)
              WHERE i.id = ? AND v.rev_end IS NULL""",
        (item_id,),
    )
    if r is None:
        return None
    last = (
        None if r["last_id"] is None
        else (int(r["last_id"]), int(r["last_number"]), bool(r["last_open"]), r["last_at"])
    )
    return _view(r), bool(r["project_active"]), last


def get_current_many(db: Database, item_ids: list[int]) -> list[ItemView]:
    """The current versions of these items, in ONE query (missing or deleted ones are
    absent). Order: the list's (number, addendum)."""
    out: list[ItemView] = []
    for chunk in _chunks(list(item_ids), 500):
        marks = ", ".join("?" * len(chunk))
        rows = db.query(
            _SELECT + f" WHERE i.id IN ({marks}) AND v.rev_end IS NULL ORDER BY i.number, i.addendum",
            chunk,
        )
        out += [_view(r) for r in rows]
    return out


def get_many_at_revision(db: Database, item_ids: list[int], rev: int) -> list[ItemView]:
    """These items at revision ``rev``, in ONE query."""
    out: list[ItemView] = []
    for chunk in _chunks(list(item_ids), 500):
        marks = ", ".join("?" * len(chunk))
        rows = db.query(
            _SELECT
            + f" WHERE i.id IN ({marks}) AND v.rev_start <= ? AND (v.rev_end IS NULL OR v.rev_end > ?)",
            (*chunk, rev, rev),
        )
        out += [_view(r) for r in rows]
    return out


def get_at_revision(db: Database, item_id: int, rev: int) -> ItemView | None:
    r = db.query_one(
        _SELECT + f" WHERE i.id = :item AND {_AT_REVISION}", {"item": item_id, "rev": rev}
    )
    return _view(r) if r else None


def get_current_by_number(
    db: Database, project_id: int, number: int, addendum: int = 0
) -> ItemView | None:
    r = db.query_one(
        _SELECT
        + " WHERE i.project_id = ? AND i.number = ? AND i.addendum = ? AND v.rev_end IS NULL",
        (project_id, number, addendum),
    )
    return _view(r) if r else None


def get_by_number_at_revision(
    db: Database, project_id: int, number: int, addendum: int, rev: int
) -> ItemView | None:
    r = db.query_one(
        _SELECT
        + f""" WHERE i.project_id = :project AND i.number = :number AND i.addendum = :addendum
               AND {_AT_REVISION}""",
        {"project": project_id, "number": number, "addendum": addendum, "rev": rev},
    )
    return _view(r) if r else None


def addenda_at_revision(db: Database, project_id: int, number: int, rev: int) -> list[ItemView]:
    """The addenda of item ``number`` (``number.1``, ``number.2``…) at revision ``rev``."""
    rows = db.query(
        _SELECT
        + f""" WHERE i.project_id = :project AND i.number = :number AND i.addendum > 0
               AND {_AT_REVISION} ORDER BY i.addendum""",
        {"project": project_id, "number": number, "rev": rev},
    )
    return [_view(r) for r in rows]


def item_history(db: Database, item_id: int) -> list[ItemView]:
    rows = db.query(_SELECT + " WHERE i.id = ? ORDER BY v.rev_start", (item_id,))
    return [_view(r) for r in rows]


def all_tags(db: Database) -> list[str]:
    """Tags used by at least one current version (for autocomplete)."""
    rows = db.query(
        """SELECT DISTINCT t.name FROM tags t
           JOIN item_version_tags vt ON vt.tag_id = t.id
           JOIN item_versions v ON v.id = vt.version_id
           WHERE v.rev_end IS NULL
           ORDER BY t.name"""
    )
    return [r[0] for r in rows]
