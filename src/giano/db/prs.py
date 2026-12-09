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
