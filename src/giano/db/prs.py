"""Repository: item_prs (pull requests linked to items; not versioned)."""

from __future__ import annotations

from giano.db.connection import Database
from giano.domain import ItemPr, PrState


def _pr(r) -> ItemPr:
    return ItemPr(
        id=r["id"],
        item_id=r["item_id"],
        url=r["url"],
        created_at=r["created_at"],
        state=PrState(r["state"]) if r["state"] else None,
        merged_at=r["merged_at"],
        checked_at=r["checked_at"],
    )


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
    return [_pr(r) for r in db.query("SELECT * FROM item_prs WHERE item_id = ? ORDER BY id", (item_id,))]


def for_project(db: Database, project_id: int) -> dict[int, list[ItemPr]]:
    """The PRs of every item of a project, by item id (one query)."""
    out: dict[int, list[ItemPr]] = {}
    rows = db.query(
        "SELECT p.* FROM item_prs p JOIN items i ON i.id = p.item_id WHERE i.project_id = ? "
        "ORDER BY p.id",
        (project_id,),
    )
    for r in rows:
        out.setdefault(r["item_id"], []).append(_pr(r))
    return out
