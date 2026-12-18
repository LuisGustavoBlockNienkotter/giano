"""Groups of items (GIANO-18): not versioned, one item in one group, derived summary."""

from __future__ import annotations

from dataclasses import replace

import pytest
from typer.testing import CliRunner

from giano.cli import app
from giano.domain import (
    GROUP_COLORS,
    GroupStatus,
    ItemStatus,
    Priority,
    ValidationError,
    group_summary,
    next_group_color,
    normalize_group_color,
    parse_group_number,
)
from tests.conftest import make


def cli(g, *args):
    return CliRunner().invoke(app, ["--db", g.db_path, *args])


def count(g, fn) -> int:
    before = g.db.statements
    fn()
    return g.db.statements - before


def test_palette_and_refs():
    assert normalize_group_color("Verde") == "emerald"
    assert normalize_group_color("blue") == "blue"
    with pytest.raises(ValidationError):
        normalize_group_color("marrom")
    assert next_group_color([]) == "blue"
    assert next_group_color(["blue", "emerald"]) == "orange"
    every = [c for c, _ in GROUP_COLORS]
    assert next_group_color(every + ["blue"]) == "emerald"  # all used: the least used
    assert parse_group_number("G3") == 3
    assert parse_group_number("g12") == 12
    assert parse_group_number("7") == 7
    assert parse_group_number("MERC-G2") == 2
    assert parse_group_number("Checkout") is None


def test_create_list_and_numbers(g, project):
    a = g.items.create(project.id, make("A"))
    rev = g.items.latest_revision(project.id)
    g1 = g.groups.create(project.id, "  Checkout   novo ", item_ids=[a.item_id])
    g2 = g.groups.create(project.id, "Relatórios", color="rosa", description="Objetivo\n\n")
    assert (g1.code, g1.name, g1.data.color, g1.item_ids) == ("G1", "Checkout novo", "blue", [a.item_id])
    assert (g2.code, g2.data.color, g2.data.description) == ("G2", "pink", "Objetivo")
    # Not versioned: no revision.
    assert g.items.latest_revision(project.id) == rev
    assert [x.code for x in g.groups.list(project.id)] == ["G1", "G2"]
    assert g.groups.find(project.id, "g2").id == g2.id
    assert g.groups.find(project.id, "checkout NOVO").id == g1.id
    with pytest.raises(ValidationError):
        g.groups.find(project.id, "G9")
    with pytest.raises(ValidationError):
        g.groups.create(project.id, "   ")
    # Next free color skips the ones in use.
    assert g.groups.create(project.id, "Terceiro").data.color == "emerald"


def test_one_item_one_group_and_move(g, project):
    a = g.items.create(project.id, make("A"))
    b = g.items.create(project.id, make("B"))
    g1 = g.groups.create(project.id, "Um", item_ids=[a.item_id, b.item_id])
    g2 = g.groups.create(project.id, "Dois")
    with pytest.raises(ValidationError, match="já está no grupo G1"):
        g.groups.add(g2.id, [b.item_id])
    r = g.groups.add(g2.id, [b.item_id], move=True)
    assert [v.code for v in r.added] == ["MERC-2"]
    assert [(v.code, other.code) for v, other in r.moved] == [("MERC-2", "G1")]
    assert g.groups.require(g1.id).item_ids == [a.item_id]
    assert g.groups.require(g2.id).item_ids == [b.item_id]
    assert g.groups.group_of(b.item_id).id == g2.id
    again = g.groups.add(g2.id, [b.item_id])
    assert [v.code for v in again.already] == ["MERC-2"] and not again.added


def test_order_remove_and_delete(g, project):
    ids = [g.items.create(project.id, make(t)).item_id for t in "ABC"]
    grp = g.groups.create(project.id, "G", item_ids=ids[:2])
    g.groups.add(grp.id, [ids[2]])
    assert g.groups.require(grp.id).item_ids == ids
    assert g.groups.reorder(grp.id, [ids[2], ids[0], ids[1]]).item_ids == [ids[2], ids[0], ids[1]]
    with pytest.raises(ValidationError):
        g.groups.reorder(grp.id, ids[:2])
    assert [v.item_id for v in g.groups.remove([ids[0], ids[0]])] == [ids[0]]
    assert g.groups.require(grp.id).item_ids == [ids[2], ids[1]]
    assert g.groups.group_of(ids[0]) is None
    g.groups.delete(grp.id)
    assert g.groups.list(project.id) == []
    assert g.groups.group_of(ids[1]) is None
    assert len(g.items.list_items(project.id)) == 3  # the items stay


def test_refuses_archived_items_and_projects(g, project):
    a = g.items.create(project.id, make("A"))
    g.items.archive(a.item_id)
    grp = g.groups.create(project.id, "G")
    with pytest.raises(ValidationError, match="arquivado"):
        g.groups.add(grp.id, [a.item_id])
    other = g.projects.create("RH", "RH")
    b = g.items.create(other.id, make("B"))
    with pytest.raises(ValidationError, match="não é do projeto"):
        g.groups.add(grp.id, [b.item_id])
    g.projects.set_active(project.id, False)
    with pytest.raises(ValidationError, match="somente leitura"):
        g.groups.create(project.id, "Outro")


def test_edit_and_auto_values(g, project):
    a = g.items.create(project.id, make("A", difficulty=2, priority=Priority.LOW))
    b = g.items.create(project.id, make("B", difficulty=4, priority=Priority.HIGH))
    c = g.items.create(project.id, make("C", difficulty=5, priority=Priority.CRITICAL))
    grp = g.groups.create(project.id, "G", item_ids=[a.item_id, b.item_id, c.item_id])
    g.items.archive(c.item_id)  # archived items stay in the group, out of the summary
    s = g.groups.summary(grp)
    assert (s.difficulty, s.difficulty_auto, s.priority, s.priority_auto) == (4, True, Priority.HIGH, True)
    grp = g.groups.update(grp.id, replace(grp.data, difficulty=1, priority=Priority.LOW, name="Novo"))
    s = g.groups.summary(grp)
    assert (s.difficulty, s.difficulty_auto, s.priority, s.priority_auto) == (1, False, Priority.LOW, False)
    assert g.groups.require(grp.id).name == "Novo"
    grp = g.groups.update(grp.id, replace(grp.data, difficulty=None, priority=None))
    assert g.groups.summary(grp).difficulty == 4


def test_derived_status(g, project):
    ids = [g.items.create(project.id, make(t)).item_id for t in "ABC"]
    grp = g.groups.create(project.id, "G", item_ids=ids)

    def status():
        s = g.groups.summary(g.groups.require(grp.id))
        return s.status, s.done, s.total

    assert status() == (GroupStatus.OPEN, 0, 3)
    g.items.set_status(ids[0], ItemStatus.IN_PROGRESS)
    assert status() == (GroupStatus.IN_PROGRESS, 0, 3)
    g.items.set_status_many(ids, ItemStatus.DEVELOPED)
    assert status() == (GroupStatus.DEVELOPED, 0, 3)
    g.items.set_status(ids[0], ItemStatus.DONE)
    g.items.set_status(ids[1], ItemStatus.DONE)
    g.items.set_status(ids[2], ItemStatus.DISCARDED)  # left out of the progress
    assert status() == (GroupStatus.DONE, 2, 2)
    empty = g.groups.create(project.id, "Vazio")
    s = group_summary(empty, [])
    assert (s.status, s.total, s.difficulty, s.priority) == (GroupStatus.OPEN, 0, None, None)


def test_statements_do_not_grow_with_the_items(g, project):
    ids = [g.items.create(project.id, make(f"Item {i}")).item_id for i in range(10)]
    grp = g.groups.create(project.id, "G")
    other = g.groups.create(project.id, "H")
    two = count(g, lambda: g.groups.add(grp.id, ids[:2]))
    eight = count(g, lambda: g.groups.add(grp.id, ids[2:]))
    assert two == eight
    assert count(g, lambda: g.groups.list(project.id)) == 1
    moved = count(g, lambda: g.groups.add(other.id, ids, move=True))
    assert moved == two + 1  # + the groups the items come from
    assert count(g, lambda: g.groups.reorder(other.id, list(reversed(ids)))) == count(
        g, lambda: g.groups.reorder(other.id, ids)
    )


def test_cli(g, project):
    g.items.create(project.id, make("A", difficulty=2))
    g.items.create(project.id, make("B", difficulty=4))
    r = cli(g, "grupo", "criar", "Checkout", "-p", "MERC", "--cor", "verde", "--itens", "MERC-1")
    assert r.exit_code == 0, r.output
    assert "Grupo G1 criado: Checkout (verde, 1 itens)." in r.output
    r = cli(g, "grupo", "adicionar", "G1", "MERC-2", "-p", "MERC")
    assert "MERC-2 → G1 Checkout." in r.output
    r = cli(g, "grupo", "listar", "-p", "MERC")
    assert "G1 · Checkout · verde · Aberto · 0/2 concluídos · prioridade Média (auto) · dif. 4/5 (auto)" in r.output
    r = cli(g, "grupo", "editar", "checkout", "-p", "MERC", "--nome", "Pagamento", "-d", "5",
            "--descricao", "Fazer o checkout.")
    assert r.exit_code == 0, r.output
    r = cli(g, "grupo", "ver", "G1", "-p", "MERC")
    assert "dif. 5/5\n" in r.output and "Fazer o checkout." in r.output
    assert r.output.index("MERC-1 ·") < r.output.index("MERC-2 ·")
    r = cli(g, "grupo", "editar", "G1", "-p", "MERC", "-d", "auto")
    assert "dif. 4/5 (auto)" in cli(g, "grupo", "listar", "-p", "MERC").output
    assert "· grupo G1 Pagamento" in cli(g, "itens", "-p", "MERC").output
    assert "Grupo: G1 Pagamento" in cli(g, "item", "ver", "MERC-1").output
    cli(g, "grupo", "criar", "Outro", "-p", "MERC")
    r = cli(g, "grupo", "adicionar", "G2", "MERC-1", "-p", "MERC")
    assert r.exit_code == 1 and "já está no grupo G1" in r.output
    r = cli(g, "grupo", "adicionar", "G2", "MERC-1", "-p", "MERC", "--mover")
    assert "(saiu de G1 Pagamento)" in r.output
    r = cli(g, "grupo", "remover", "MERC-1,MERC-2")
    assert "Fora do grupo: MERC-1, MERC-2." in r.output
    r = cli(g, "grupo", "excluir", "G2", "-p", "MERC")
    assert "Grupo G2 excluído: Outro." in r.output
    r = cli(g, "grupo", "editar", "G1", "-p", "MERC", "-d", "x")
    assert r.exit_code == 1
