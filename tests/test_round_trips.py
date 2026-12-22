"""Statements per write (GIANO-15.1): on Turso each one is a round trip, so the number must
not grow with the number of items. BEGIN/COMMIT are not counted."""

from __future__ import annotations

from dataclasses import replace

from giano.domain import ItemStatus
from tests.conftest import cut, make


def count(g, fn) -> int:
    before = g.db.statements
    fn()
    return g.db.statements - before


def test_single_item_writes(g, project):
    a = g.items.create(project.id, make("A", tags=("x", "y")))
    b = g.items.create(project.id, make("B"))
    cut(g, project.id)
    # read: item + latest revision in one query; close, version, tags (2), search row, the open
    # revision (first change after a milestone), line, event (GIANO-23)
    assert count(g, lambda: g.items.update(a.item_id, replace(a.data, title="B"))) == 9
    # The open revision exists now; no tags: three statements less.
    assert count(g, lambda: g.items.set_status(b.item_id, ItemStatus.APPROVED)) == 6
    # Changed again in the same revision: the version is rewritten (read the one before,
    # drop this one: 3), version, tags (2), search row, line, event.
    assert count(g, lambda: g.items.set_status(a.item_id, ItemStatus.APPROVED)) == 11
    # No real change: only the read.
    assert count(g, lambda: g.items.set_status(b.item_id, ItemStatus.APPROVED)) == 1


def test_batches_do_not_grow_with_the_items(g, project):
    ids = [g.items.create(project.id, make(f"Item {i}", tags=("t",))).item_id for i in range(10)]
    cut(g, project.id)
    g.items.create(project.id, make("Abre a revisão"))
    two = count(g, lambda: g.items.set_status_many(ids[:2], ItemStatus.ANALYSIS))
    ten = count(g, lambda: g.items.set_status_many(ids[2:], ItemStatus.ANALYSIS))
    assert two == ten
    # Changed again in the same open revision (rewritten): still a fixed number.
    two = count(g, lambda: g.items.set_status_many(ids[:2], ItemStatus.APPROVED))
    eight = count(g, lambda: g.items.set_status_many(ids[2:], ItemStatus.APPROVED))
    assert two == eight
    url = "https://github.com/o/r/pull/1"
    linked = count(g, lambda: g.items.link_pr(ids[:2], url))
    assert count(g, lambda: g.items.link_pr(ids, url.replace("1", "2"))) == linked
