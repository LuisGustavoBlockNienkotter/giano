"""Automatic archiving of done items after the project's deadline (GIANO-4)."""

from __future__ import annotations

from dataclasses import replace
from datetime import timedelta

import pytest
from typer.testing import CliRunner

from giano.cli import app
from giano.domain import ItemStatus, ValidationError, auto_archive_label
from tests.conftest import make


def advance(clock, days: int) -> None:
    clock.now += timedelta(days=days)


def codes(views) -> list[str]:
    return [v.code for v in views]


def test_off_by_default_archives_nothing(g, clock, project):
    assert project.auto_archive_days is None
    g.items.create(project.id, make("Feito", status=ItemStatus.DONE))
    advance(clock, 400)
    before = g.items.latest_revision(project.id)
    assert g.items.auto_archive(project) == []
    assert g.items.latest_revision(project.id) == before


def test_archives_items_done_longer_than_the_deadline_in_one_revision(g, clock, project):
    items = g.items
    old1 = items.create(project.id, make("Velho 1"))
    old2 = items.create(project.id, make("Velho 2", status=ItemStatus.DONE))
    items.create(project.id, make("Descartado", status=ItemStatus.DISCARDED))
    items.create(project.id, make("Desenvolvido", status=ItemStatus.DEVELOPED))
    items.create_addendum(old1.item_id, make("Adendo", status=ItemStatus.DONE))
    advance(clock, 2)
    items.set_status(old1.item_id, ItemStatus.DONE)
    advance(clock, 10)
    items.create(project.id, make("Recente", status=ItemStatus.DONE))
    # Editing the text of a done item does not restart the count.
    items.update(old2.item_id, replace(old2.data, body="texto novo"))
    advance(clock, 19)  # old1: 29 days, old2 / addendum: 31, recent: 19

    p = g.projects.set_auto_archive_days(project.id, 30)
    before = items.latest_revision(p.id)
    archived = items.auto_archive(p)
    assert codes(archived) == ["MERC-1.1", "MERC-2"]
    assert all(v.data.archived for v in archived)
    assert items.latest_revision(p.id) == before + 1
    # GIANO-23: into the open revision of the day; the events say it was automatic.
    assert items.revision(p.id, before + 1).is_open
    assert items.events(old2.item_id)[-1]["source"] == "auto_archive"

    advance(clock, 2)
    assert codes(items.auto_archive(p)) == ["MERC-1"]
    assert codes(items.list_items(p.id, archived=False)) == ["MERC-3", "MERC-4", "MERC-5"]

    before = items.latest_revision(p.id)
    assert items.auto_archive(p) == []
    assert items.latest_revision(p.id) == before


def test_counts_from_the_last_time_it_became_done_or_was_restored(g, clock, project):
    p = g.projects.set_auto_archive_days(project.id, 7)
    items = g.items
    v = items.create(p.id, make("Vai e volta", status=ItemStatus.DONE))
    advance(clock, 5)
    items.set_status(v.item_id, ItemStatus.IN_PROGRESS)
    items.set_status(v.item_id, ItemStatus.DONE)
    advance(clock, 5)
    assert items.auto_archive(p) == []
    advance(clock, 3)
    assert codes(items.auto_archive(p)) == ["MERC-1"]

    items.unarchive(v.item_id)  # restored by the user: the count starts again
    advance(clock, 3)
    assert items.auto_archive(p) == []
    advance(clock, 5)
    assert codes(items.auto_archive(p)) == ["MERC-1"]


def test_goes_into_the_open_revision_and_skips_archived_projects(g, clock, project):
    p = g.projects.set_auto_archive_days(project.id, 15)
    items = g.items
    items.create(p.id, make("A", status=ItemStatus.DONE))
    items.create(p.id, make("B", status=ItemStatus.DONE))
    advance(clock, 16)
    rev = items.open_revision(p.id, "Minha revisão")
    assert len(items.auto_archive(p)) == 2
    assert items.latest_revision(p.id) == rev.number
    assert len(items.revision(p.id, rev.number).changes) == 2
    items.close_revision(p.id)

    q = g.projects.set_auto_archive_days(g.projects.create("RH", "RH").id, 7)
    items.create(q.id, make("C", status=ItemStatus.DONE))
    advance(clock, 30)
    q = g.projects.set_active(q.id, False)
    assert items.auto_archive(q) == []


def test_deadline_options_are_validated(g, project):
    for days in (7, 15, 30, 90, 180, None):
        assert g.projects.set_auto_archive_days(project.id, days).auto_archive_days == days
    with pytest.raises(ValidationError):
        g.projects.set_auto_archive_days(project.id, 10)
    assert auto_archive_label(90) == "3 meses"
    assert auto_archive_label(None) == "Desativado"


def test_cli_projeto_arquivamento(g, project):
    def cli(*args):
        return CliRunner().invoke(app, ["--db", g.db_path, *args])

    g.items.create(project.id, make("Feito", status=ItemStatus.DONE))
    res = cli("projeto", "arquivamento", "MERC")
    assert res.exit_code == 0 and "MERC: arquivamento automático Desativado." in res.output
    res = cli("projeto", "arquivamento", "MERC", "10")
    assert res.exit_code == 1 and "Prazo inválido" in res.output
    # The CLI runs with the real clock: the item (fake clock, March 2026) is long done.
    res = cli("projeto", "arquivamento", "MERC", "3m", "--executar")
    assert res.exit_code == 0, res.output
    assert "3 meses" in res.output and "Arquivados (Rev. 2): MERC-1." in res.output
    assert g.projects.get(project.id).auto_archive_days == 90
    res = cli("projeto", "arquivamento", "MERC", "desativado")
    assert res.exit_code == 0 and "Desativado" in res.output
