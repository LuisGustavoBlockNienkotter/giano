"""Statements per write (GIANO-15.1): on Turso each one is a round trip, so the number must
not grow with the number of items. BEGIN/COMMIT are not counted."""

from __future__ import annotations

from dataclasses import replace

from giano.domain import ItemStatus
from tests.conftest import make


def count(g, fn) -> int:
    before = g.db.statements
    fn()
    return g.db.statements - before


def test_single_item_writes(g, project):
    a = g.items.create(project.id, make("A", tags=("x", "y")))
    # item + latest revision in one query, close, version, tags (2), search row, revision, line
    assert count(g, lambda: g.items.update(a.item_id, replace(a.data, title="B"))) == 8
    assert count(g, lambda: g.items.set_status(a.item_id, ItemStatus.APPROVED)) == 8
    # No tags: two statements less.
    b = g.items.create(project.id, make("B"))
    assert count(g, lambda: g.items.set_status(b.item_id, ItemStatus.APPROVED)) == 6
    # No real change: only the read.
    assert count(g, lambda: g.items.set_status(b.item_id, ItemStatus.APPROVED)) == 1


def test_batches_do_not_grow_with_the_items(g, project):
    ids = [g.items.create(project.id, make(f"Item {i}", tags=("t",))).item_id for i in range(10)]
    two = count(g, lambda: g.items.set_status_many(ids[:2], ItemStatus.ANALYSIS))
    ten = count(g, lambda: g.items.set_status_many(ids, ItemStatus.APPROVED))
    assert two == ten
    url = "https://github.com/o/r/pull/1"
    linked = count(g, lambda: g.items.link_pr(ids[:2], url))
    assert count(g, lambda: g.items.link_pr(ids, url.replace("1", "2"))) == linked
