"""History by milestones (GIANO-23): one open revision per day that closes by itself, on an
export, by hand or on a new version, plus the light log of each item (item_events)."""

from __future__ import annotations

from dataclasses import replace
from datetime import timedelta

from typer.testing import CliRunner

from giano.cli import app
from giano.domain import ItemStatus
from tests.conftest import make


def next_day(clock, days: int = 1) -> None:
    clock.now += timedelta(days=days)


def test_every_change_of_the_day_goes_into_the_open_revision(g, project):
    a = g.items.create(project.id, make("A"))
    g.items.set_status(a.item_id, ItemStatus.APPROVED)
    b = g.items.create(project.id, make("B"))
    g.items.link_pr([b.item_id], "https://github.com/o/r/pull/1")
    g.items.archive(a.item_id)
    revs = g.items.revisions(project.id)
    assert [(r.number, r.is_open) for r in revs] == [(1, True)]
    assert [c.summary for c in revs[0].changes] == [
        "MERC-1 criado: A", "MERC-2 criado: B"]  # net change: created in this revision


def test_turn_of_the_day_closes_the_revision_with_changes(g, clock, project):
    a = g.items.create(project.id, make("A"))
    g.items.set_status(a.item_id, ItemStatus.APPROVED)
    last_change = g.items.events(a.item_id)[-1]["at"]
    next_day(clock)
    v = g.items.set_status(a.item_id, ItemStatus.IN_PROGRESS)
    assert v.rev_start == 2
    first = g.items.revision(project.id, 1)
    assert (first.is_open, first.summary, first.created_at) == (
        False, "Alterações de 10/03/2026", last_change)
    assert g.items.revision(project.id, 2).is_open
    # The list of the closed day stays as it was.
    assert g.items.list_items(project.id, 1)[0].data.status == ItemStatus.APPROVED


def test_turn_of_the_day_with_an_empty_revision_restarts_the_timer(g, clock, project):
    a = g.items.create(project.id, make("A"))
    g.items.close_revision(project.id)
    opened = g.items.open_revision(project.id)  # empty
    next_day(clock, 2)
    g.items.set_status(a.item_id, ItemStatus.APPROVED)
    revs = g.items.revisions(project.id)
    assert [(r.number, r.is_open) for r in revs] == [(2, True), (1, False)]
    assert revs[0].created_at > opened.created_at  # restarted, not closed
    assert revs[0].created_at.startswith("2026-03-12")


def test_roll_day_on_loading_a_project(g, clock, project):
    g.items.create(project.id, make("A"))
    assert g.items.roll_day(project.id) is False  # same day
    next_day(clock)
    assert g.items.roll_day(project.id) is True
    assert g.items.get_open_revision(project.id) is None
    assert g.items.revision(project.id, 1).summary.startswith("Alterações de ")
    # An empty open revision only restarts.
    g.items.open_revision(project.id)
    next_day(clock)
    assert g.items.roll_day(project.id) is False
    assert g.items.get_open_revision(project.id).number == 2


def test_events_record_what_happened(g, project):
    a = g.items.create(project.id, make("A"))
    g.items.set_status(a.item_id, ItemStatus.IN_PROGRESS)
    g.items.update(a.item_id, replace(g.items.get(a.item_id).data, title="A2"))
    g.items.update(a.item_id, replace(g.items.get(a.item_id).data, body="corpo"))  # same revision
    g.items.set_status(a.item_id, ItemStatus.OPEN)
    g.items.archive(a.item_id)
    g.items.unarchive(a.item_id)
    events = [(e["kind"], e["from_status"], e["to_status"], e["source"], e["revision"])
              for e in g.items.events(a.item_id)]
    assert events == [
        ("created", None, "open", "manual", 1),
        ("status", "open", "in_progress", "manual", 1),
        ("edited", None, None, "manual", 1),  # once per revision
        ("status", "in_progress", "open", "manual", 1),
        ("archived", None, None, "manual", 1),
        ("restored", None, None, "manual", 1),
    ]


def test_events_survive_going_back_to_what_it_was(g, project):
    a = g.items.create(project.id, make("A"))
    g.items.close_revision(project.id)
    g.items.set_status(a.item_id, ItemStatus.APPROVED)
    g.items.set_status(a.item_id, ItemStatus.OPEN)  # back: the item leaves the revision
    assert g.items.get_open_revision(project.id).changes == ()
    assert [(e["kind"], e["to_status"], e["revision"]) for e in g.items.events(a.item_id)] == [
        ("created", "open", 1), ("status", "approved", 2), ("status", "open", 2)]


def test_html_export_is_a_milestone(g, project):
    a = g.items.create(project.id, make("A"))
    r = g.exports.export_html("MERC", mark_in_progress=True)
    rev = g.items.revision(project.id, 1)
    assert (rev.is_open, rev.summary) == (False, "Exportação HTML")
    assert r.path.name.startswith("giano_MERC_rev1_")
    assert g.items.get(a.item_id).data.status == ItemStatus.IN_PROGRESS
    assert g.items.events(a.item_id)[-1]["source"] == "export"
    # Nothing changed since: the export uses the last closed revision, nothing is created.
    r = g.exports.export_html("MERC", mark_in_progress=True)
    assert r.path.name.startswith("giano_MERC_rev1_") and g.items.latest_revision(project.id) == 1


def test_claude_export_is_a_milestone(g, project):
    g.items.create(project.id, make("A"))
    r = g.exports.export_claude("MERC")
    assert "lista na Rev. 1" in r.content
    assert g.items.revision(project.id, 1).summary == "Exportação Claude"
    g.items.open_revision(project.id)  # empty: dropped by the next export
    g.exports.export_claude("MERC")
    assert g.items.latest_revision(project.id) == 1


def test_close_for_a_new_version(g, project):
    g.items.create(project.id, make("A"))
    assert g.items.close_for(project.id, "Versão 1.0.0") == 1
    assert g.items.revision(project.id, 1).summary == "Versão 1.0.0"
    assert g.items.close_for(project.id, "Versão 1.0.1") == 1  # nothing new


def test_cli_changes_are_recorded_as_cli(g, project):
    g.items.create(project.id, make("A"))
    res = CliRunner().invoke(app, ["--db", g.db_path, "item", "editar", "MERC-1", "-s", "aprovado"])
    assert res.exit_code == 0, res.output
    assert g.items.events(g.items.get_by_code("MERC-1").item_id)[-1]["source"] == "cli"
    res = CliRunner().invoke(app, ["--db", g.db_path, "revisao", "abrir", "-p", "MERC"])
    # The CLI runs with the real clock: a later day than the fake one, so the edit above
    # closed the revision of 10/03 and opened Rev. 2 (shown, not opened again).
    assert "Rev. 2 aberta." in res.output
