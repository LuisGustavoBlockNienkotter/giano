"""Repository: item_prs and group_prs (pull requests linked to items and to groups of
items; not versioned).

An item shows its own PRs plus the PRs of its group (GIANO-18.2), read through
``group_items`` in the same query: ``ItemPr.group_id`` tells them apart.
"""

from __future__ import annotations

from giano.db.connection import Database
from giano.domain import ItemPr, PrState

# Own PRs and the PRs of the item's group, as the same columns. ``{own}`` / ``{grp}`` are
# the conditions of each half.
_BOTH = (
    "SELECT p.id, p.item_id, p.url, p.created_at, p.state, p.merged_at, p.checked_at, "
    "NULL AS group_id, NULL AS group_number "
    "FROM item_prs p JOIN items i ON i.id = p.item_id WHERE {own} "
    "UNION ALL "
    "SELECT gp.id, m.item_id, gp.url, gp.created_at, gp.state, gp.merged_at, gp.checked_at, "
    "gp.group_id, g.number "
    "FROM group_prs gp JOIN item_groups g ON g.id = gp.group_id "
    "JOIN group_items m ON m.group_id = gp.group_id WHERE {grp} "
    "ORDER BY 4, 1"  # created_at, id
)


def _pr(r) -> ItemPr:
    return ItemPr(
        id=r["id"],
        item_id=r["item_id"],
        url=r["url"],
        created_at=r["created_at"],
        state=PrState(r["state"]) if r["state"] else None,
        merged_at=r["merged_at"],
        checked_at=r["checked_at"],
        group_id=r["group_id"],
        group_number=r["group_number"],
    )


def _by_item(rows) -> dict[int, list[ItemPr]]:
    """Rows of ``_BOTH`` by item; a group PR also linked to the item itself shows once (own)."""
    out: dict[int, list[ItemPr]] = {}
    for r in rows:
        out.setdefault(r["item_id"], []).append(_pr(r))
    for item_id, prs in out.items():
        own = {p.url for p in prs if p.group_id is None}
        out[item_id] = [p for p in prs if p.group_id is None or p.url not in own]
    return out


def insert(db: Database, item_id: int, url: str, now: str) -> None:
    db.execute(
        "INSERT INTO item_prs (item_id, url, created_at) VALUES (?, ?, ?)", (item_id, url, now)
    )


def insert_many(db: Database, item_ids: list[int], url: str, now: str) -> None:
    """Link ``url`` to these items in one statement."""
    if not item_ids:
        return
    marks = ", ".join(["(?, ?, ?)"] * len(item_ids))
    params = [v for item_id in item_ids for v in (item_id, url, now)]
    db.execute(f"INSERT INTO item_prs (item_id, url, created_at) VALUES {marks}", params)


def items_with(db: Database, item_ids: list[int], url: str) -> set[int]:
    """Which of these items already have ``url`` linked (one query)."""
    if not item_ids:
        return set()
    marks = ", ".join("?" * len(item_ids))
    rows = db.query(
        f"SELECT item_id FROM item_prs WHERE url = ? AND item_id IN ({marks})", (url, *item_ids)
    )
    return {int(r[0]) for r in rows}


def delete(db: Database, item_id: int, url: str) -> int:
    return db.execute("DELETE FROM item_prs WHERE item_id = ? AND url = ?", (item_id, url)).rowcount


def for_item(db: Database, item_id: int) -> list[ItemPr]:
    """The item's own PRs and its group's."""
    rows = db.query(_BOTH.format(own="p.item_id = ?", grp="m.item_id = ?"), (item_id, item_id))
    return _by_item(rows).get(item_id, [])


def for_project(db: Database, project_id: int) -> dict[int, list[ItemPr]]:
    """The PRs of every item of a project (their own and their group's), by item id (one
    query)."""
    rows = db.query(
        _BOTH.format(own="i.project_id = ?", grp="g.project_id = ?"), (project_id, project_id)
    )
    return _by_item(rows)


# -- group_prs ----------------------------------------------------------------


def _group_pr(r) -> ItemPr:
    return ItemPr(
        id=r["id"],
        item_id=0,
        url=r["url"],
        created_at=r["created_at"],
        state=PrState(r["state"]) if r["state"] else None,
        merged_at=r["merged_at"],
        checked_at=r["checked_at"],
        group_id=r["group_id"],
        group_number=r["number"],
    )


def for_group(db: Database, group_id: int) -> list[ItemPr]:
    """The PRs linked to a group (``item_id`` 0)."""
    rows = db.query(
        "SELECT gp.*, g.number FROM group_prs gp JOIN item_groups g ON g.id = gp.group_id "
        "WHERE gp.group_id = ? ORDER BY gp.created_at, gp.id",
        (group_id,),
    )
    return [_group_pr(r) for r in rows]


def for_project_groups(db: Database, project_id: int) -> dict[int, list[ItemPr]]:
    """The PRs of every group of a project, by group id (one query)."""
    out: dict[int, list[ItemPr]] = {}
    rows = db.query(
        "SELECT gp.*, g.number FROM group_prs gp JOIN item_groups g ON g.id = gp.group_id "
        "WHERE g.project_id = ? ORDER BY gp.created_at, gp.id",
        (project_id,),
    )
    for r in rows:
        out.setdefault(r["group_id"], []).append(_group_pr(r))
    return out


def group_has(db: Database, group_id: int, url: str) -> bool:
    return db.query_one(
        "SELECT 1 FROM group_prs WHERE group_id = ? AND url = ?", (group_id, url)
    ) is not None


def insert_group(db: Database, group_id: int, url: str, now: str) -> None:
    db.execute(
        "INSERT INTO group_prs (group_id, url, created_at) VALUES (?, ?, ?)", (group_id, url, now)
    )


def delete_group(db: Database, group_id: int, url: str) -> int:
    return db.execute(
        "DELETE FROM group_prs WHERE group_id = ? AND url = ?", (group_id, url)
    ).rowcount
