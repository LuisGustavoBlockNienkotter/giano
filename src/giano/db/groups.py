"""Repository: item_groups and group_items (groups of items; not versioned, GIANO-18)."""

from __future__ import annotations

from giano.db.connection import Database
from giano.domain import GroupData, GroupMember, ItemGroup, Priority

# A group and its members in ONE query (a group without items has one row with NULLs).
_WITH_MEMBERS = (
    "SELECT g.*, m.item_id AS m_item_id, m.position AS m_position, m.added_at AS m_added_at "
    "FROM item_groups g LEFT JOIN group_items m ON m.group_id = g.id "
)


def _groups(rows) -> list[ItemGroup]:
    """Rows of ``_WITH_MEMBERS`` (ordered by group, then position) → groups."""
    out: dict[int, tuple[dict, list[GroupMember]]] = {}
    for r in rows:
        gid = r["id"]
        if gid not in out:
            out[gid] = (
                {
                    "id": gid,
                    "project_id": r["project_id"],
                    "number": r["number"],
                    "data": GroupData(
                        name=r["name"],
                        color=r["color"],
                        description=r["description"],
                        difficulty=r["difficulty"],
                        priority=Priority(r["priority"]) if r["priority"] else None,
                    ),
                    "archived": bool(r["archived"]),
                    "created_at": r["created_at"],
                },
                [],
            )
        if r["m_item_id"] is not None:
            out[gid][1].append(GroupMember(r["m_item_id"], gid, r["m_position"], r["m_added_at"]))
    return [ItemGroup(**fields, members=tuple(members)) for fields, members in out.values()]


def for_project(db: Database, project_id: int) -> list[ItemGroup]:
    """Every group of a project with its members, by number (one query)."""
    rows = db.query(
        _WITH_MEMBERS + "WHERE g.project_id = ? ORDER BY g.number, m.position, m.item_id",
        (project_id,),
    )
    return _groups(rows)


def get(db: Database, group_id: int) -> ItemGroup | None:
    rows = db.query(_WITH_MEMBERS + "WHERE g.id = ? ORDER BY m.position, m.item_id", (group_id,))
    found = _groups(rows)
    return found[0] if found else None


def insert(db: Database, project_id: int, data: GroupData, now: str) -> int:
    """A new group with the next number of the project (computed in the statement)."""
    row = db.query_one(
        "INSERT INTO item_groups "
        "(project_id, number, name, color, description, difficulty, priority, created_at) "
        "VALUES (?, (SELECT COALESCE(MAX(number), 0) + 1 FROM item_groups WHERE project_id = ?), "
        "?, ?, ?, ?, ?, ?) RETURNING id",
        (project_id, project_id, data.name, data.color, data.description, data.difficulty,
         data.priority.value if data.priority else None, now),
    )
    return int(row[0])  # type: ignore[index]


def update(db: Database, group_id: int, data: GroupData) -> None:
    db.execute(
        "UPDATE item_groups SET name = ?, color = ?, description = ?, difficulty = ?, priority = ? "
        "WHERE id = ?",
        (data.name, data.color, data.description, data.difficulty,
         data.priority.value if data.priority else None, group_id),
    )


def delete(db: Database, group_id: int) -> None:
    """The group, its members and its PRs; its chats stay in the project, unlinked."""
    db.execute("UPDATE project_chats SET group_id = NULL WHERE group_id = ?", (group_id,))
    db.execute("DELETE FROM group_prs WHERE group_id = ?", (group_id,))
    db.execute("DELETE FROM group_items WHERE group_id = ?", (group_id,))
    db.execute("DELETE FROM item_groups WHERE id = ?", (group_id,))


def memberships(db: Database, item_ids: list[int], group_id: int) -> tuple[dict[int, int], int]:
    """The group of each of these items that is in one (``{item_id: group_id}``) and the
    last position used in ``group_id`` (-1 = empty), in ONE query."""
    marks = ", ".join("?" * len(item_ids)) or "NULL"
    rows = db.query(
        f"SELECT item_id, group_id, position FROM group_items "
        f"WHERE group_id = ? OR item_id IN ({marks})",
        (group_id, *item_ids),
    )
    wanted = set(item_ids)
    found = {int(r[0]): int(r[1]) for r in rows if int(r[0]) in wanted}
    last = max((int(r[2]) for r in rows if int(r[1]) == group_id), default=-1)
    return found, last


def add(db: Database, group_id: int, item_ids: list[int], first_position: int, now: str) -> None:
    """Put these items in the group from ``first_position`` on, in this order (one
    statement). An item in another group moves (the primary key on ``item_id``: one item,
    one group)."""
    if not item_ids:
        return
    rows = ", ".join("(?, ?, ?, ?)" for _ in item_ids)
    params = [
        v for i, item_id in enumerate(item_ids) for v in (item_id, group_id, first_position + i, now)
    ]
    db.execute(
        f"INSERT INTO group_items (item_id, group_id, position, added_at) VALUES {rows} "
        "ON CONFLICT (item_id) DO UPDATE SET group_id = excluded.group_id, "
        "position = excluded.position, added_at = excluded.added_at",
        params,
    )


def remove(db: Database, item_ids: list[int]) -> int:
    if not item_ids:
        return 0
    marks = ", ".join("?" * len(item_ids))
    return db.execute(f"DELETE FROM group_items WHERE item_id IN ({marks})", tuple(item_ids)).rowcount


def reorder(db: Database, group_id: int, item_ids: list[int]) -> None:
    """Positions 0..N-1 in the order of ``item_ids`` (one statement)."""
    if not item_ids:
        return
    cases = " ".join("WHEN ? THEN ?" for _ in item_ids)
    params = [v for i, item_id in enumerate(item_ids) for v in (item_id, i)]
    marks = ", ".join("?" * len(item_ids))
    db.execute(
        f"UPDATE group_items SET position = CASE item_id {cases} END "
        f"WHERE group_id = ? AND item_id IN ({marks})",
        (*params, group_id, *item_ids),
    )


def used_colors(db: Database, project_id: int) -> list[str]:
    """The colors of the project's groups that are not archived."""
    rows = db.query(
        "SELECT color FROM item_groups WHERE project_id = ? AND archived = 0", (project_id,)
    )
    return [r[0] for r in rows]


def set_archived(db: Database, group_id: int, archived: bool) -> None:
    db.execute("UPDATE item_groups SET archived = ? WHERE id = ?", (int(archived), group_id))


def archive_done(db: Database, item_ids: list[int]) -> list[int]:
    """Automatic archiving of groups (GIANO-18.3): archive the groups of these items (just
    archived automatically) that are not archived, whose items are all archived now and at
    least one of them "Concluído". Returns their ids (one statement)."""
    if not item_ids:
        return []
    marks = ", ".join("?" * len(item_ids))
    rows = db.query(
        "UPDATE item_groups SET archived = 1 WHERE archived = 0 "
        f"AND id IN (SELECT group_id FROM group_items WHERE item_id IN ({marks})) "
        "AND NOT EXISTS (SELECT 1 FROM group_items m JOIN item_versions v "
        "  ON v.item_id = m.item_id AND v.rev_end IS NULL "
        "  WHERE m.group_id = item_groups.id AND v.archived = 0) "
        "AND EXISTS (SELECT 1 FROM group_items m JOIN item_versions v "
        "  ON v.item_id = m.item_id AND v.rev_end IS NULL "
        "  WHERE m.group_id = item_groups.id AND v.status = 'done') "
        "RETURNING id",
        tuple(item_ids),
    )
    return [int(r[0]) for r in rows]


def items_by_group_name(db: Database, project_id: int | None = None):
    """The current items of every group that is not archived, with the group's number and
    name (search by group name, GIANO-18.3: the name is matched by the caller). One query."""
    sql = (
        "SELECT i.id AS item_id, p.id AS project_id, "
        "p.code || '-' || i.number "
        "  || CASE WHEN i.addendum > 0 THEN '.' || i.addendum ELSE '' END AS code, "
        "v.title, v.status, v.archived, g.number AS group_number, g.name AS group_name "
        "FROM item_groups g JOIN group_items m ON m.group_id = g.id "
        "JOIN items i ON i.id = m.item_id "
        "JOIN item_versions v ON v.item_id = i.id AND v.rev_end IS NULL "
        "JOIN projects p ON p.id = g.project_id "
        "WHERE g.archived = 0"
    )
    params: list = []
    if project_id is not None:
        sql += " AND g.project_id = ?"
        params.append(project_id)
    return db.query(sql + " ORDER BY p.code, g.number, m.position", params)
