"""Groups (3/4, GIANO-18.3): archiving groups (by hand and with the automatic archiving),
search by group name and export by group."""

from __future__ import annotations

from datetime import timedelta

import pytest
from typer.testing import CliRunner

from giano.cli import app
from giano.domain import ItemStatus, ValidationError, group_search_snippet
from tests.conftest import make


def cli(g, *args):
    return CliRunner().invoke(app, ["--db", g.db_path, *args])


def test_archive_and_restore_a_group(g, project):
    a = g.items.create(project.id, make("A"))
    b = g.items.create(project.id, make("B"))
    group = g.groups.create(project.id, "Checkout", item_ids=[a.item_id])
    rev = g.items.latest_revision(project.id)

    archived = g.groups.set_archived(group.id, True)
    assert archived.archived and g.groups.require(group.id).archived
    # Its items stay in the group and in the list; no revision.
    assert g.groups.require(group.id).item_ids == [a.item_id]
    assert g.items.latest_revision(project.id) == rev
    # An archived group takes no items and leaves its color free.
    with pytest.raises(ValidationError, match="arquivado"):
        g.groups.add(group.id, [b.item_id])
    assert g.groups.create(project.id, "Outro").data.color == group.data.color

    assert not g.groups.set_archived(group.id, False).archived
    assert g.groups.add(group.id, [b.item_id]).added


def test_auto_archive_archives_groups_whose_items_are_all_archived(g, clock, project):
    items = g.items
    a = items.create(project.id, make("A", status=ItemStatus.DONE))
    b = items.create(project.id, make("B", status=ItemStatus.DONE))
    c = items.create(project.id, make("C", status=ItemStatus.DONE))
    d = items.create(project.id, make("D"))
    done = g.groups.create(project.id, "Pronto", item_ids=[a.item_id, b.item_id])
    mixed = g.groups.create(project.id, "Misto", item_ids=[c.item_id, d.item_id])
    clock.now += timedelta(days=40)
    p = g.projects.set_auto_archive_days(project.id, 30)

    r = items.auto_archive_all(p)
    assert sorted(v.code for v in r.items) == ["MERC-1", "MERC-2", "MERC-3"]
    assert [x.code for x in r.groups] == [done.code]
    assert g.groups.require(done.id).archived
    assert not g.groups.require(mixed.id).archived  # D is still open

    # A group restored by hand stays restored on the next run.
    g.groups.set_archived(done.id, False)
    assert items.auto_archive_all(p).groups == []
    assert not g.groups.require(done.id).archived


def test_auto_archive_keeps_a_group_without_done_items(g, clock, project):
    a = g.items.create(project.id, make("A", status=ItemStatus.DONE))
    b = g.items.create(project.id, make("B", status=ItemStatus.DISCARDED))
    group = g.groups.create(project.id, "G", item_ids=[b.item_id])
    g.items.archive(b.item_id)
    clock.now += timedelta(days=40)
    p = g.projects.set_auto_archive_days(project.id, 30)
    # A is archived, but it is not in the group: the group is not touched.
    assert [v.item_id for v in g.items.auto_archive(p)] == [a.item_id]
    assert not g.groups.require(group.id).archived


def test_group_search_snippet():
    assert group_search_snippet(1, "Feature Grupos", "grup") == "Grupo G1 · Feature [Grupos]"
    assert group_search_snippet(1, "Checkout rápido", "RAPIDO check") == "Grupo G1 · [Checkout] [rápido]"
    assert group_search_snippet(3, "Checkout", "g3") == "Grupo G3 · Checkout"
    assert group_search_snippet(3, "Checkout", "kout") is None
    assert group_search_snippet(3, "Checkout", "checkout pagamento") is None
    assert group_search_snippet(3, "Checkout", "  ") is None


def test_search_finds_items_by_group_name(g, project):
    a = g.items.create(project.id, make("Botão de pagar"))
    b = g.items.create(project.id, make("Revisar textos"))
    g.items.create(project.id, make("Fora"))
    group = g.groups.create(project.id, "Checkout rápido", item_ids=[a.item_id, b.item_id])

    hits = g.search.search("checkout", project.id)
    assert [(h.label, h.snippet) for h in hits] == [
        ("MERC-1", "Grupo G1 · [Checkout] rápido"),
        ("MERC-2", "Grupo G1 · [Checkout] rápido"),
    ]
    # Found by its text too: listed once (the full-text hit first).
    hits = g.search.search("pagar", project.id)
    assert [h.label for h in hits] == ["MERC-1"]
    # An archived group is not searched.
    g.groups.set_archived(group.id, True)
    assert g.search.search("checkout", project.id) == []


def test_claude_export_of_a_group(g, project, tmp_path):
    a = g.items.create(project.id, make("Primeiro"))
    b = g.items.create(project.id, make("Segundo"))
    g.items.create(project.id, make("Fora do grupo"))
    group = g.groups.create(project.id, "Checkout", description="# Objetivo\n\nPagar rápido.",
                            item_ids=[b.item_id, a.item_id])
    r = g.exports.export_claude("MERC", output=tmp_path, group_id=group.id)
    assert r.path.name.startswith("giano_MERC_G1_claude_")
    content = r.content
    assert "## 2. Grupo G1 — Checkout (Rev." in content
    assert "### Objetivo" in content
    assert "Fora do grupo" not in content
    # In the group's order.
    assert content.index("MERC-2 — Segundo") < content.index("MERC-1 — Primeiro")
    assert "grupo G1 · 2 itens" in content


def test_html_export_by_group_from_the_cli(g, project, tmp_path):
    a = g.items.create(project.id, make("Primeiro"))
    g.items.create(project.id, make("Fora do grupo"))
    g.groups.create(project.id, "Checkout", item_ids=[a.item_id])
    r = cli(g, "export", "html", "-p", "MERC", "--grupo", "G1", "-o", str(tmp_path),
            "--sem-data-controle")
    assert r.exit_code == 0, r.output
    html = next(tmp_path.glob("*.html")).read_text(encoding="utf-8")
    assert "Primeiro" in html and "Fora do grupo" not in html
    r = cli(g, "export", "html", "-p", "MERC", "--grupo", "G1", "--itens", "1")
    assert r.exit_code != 0 and "não os dois" in r.output


def test_cli_archive_restore_and_list(g, project, tmp_path):
    a = g.items.create(project.id, make("A"))
    g.groups.create(project.id, "Checkout", item_ids=[a.item_id])
    g.groups.create(project.id, "Relatórios")
    r = cli(g, "grupo", "arquivar", "G1", "-p", "MERC")
    assert r.exit_code == 0 and "Grupo G1 arquivado: Checkout." in r.output
    r = cli(g, "grupo", "listar", "-p", "MERC")
    assert "G1" not in r.output and "G2 · Relatórios" in r.output
    r = cli(g, "grupo", "listar", "-p", "MERC", "--arquivados")
    assert "G1 · Checkout" in r.output and "arquivado" in r.output
    r = cli(g, "grupo", "restaurar", "Checkout", "-p", "MERC")
    assert r.exit_code == 0 and "Grupo G1 restaurado" in r.output
    r = cli(g, "export", "claude", "-p", "MERC", "--grupo", "G1", "--sem-copiar", "-o", str(tmp_path))
    assert r.exit_code == 0, r.output
