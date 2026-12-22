"""Pull requests of a group (GIANO-18.2): one PR for the whole group, shown by its items."""

from __future__ import annotations

import pytest
from typer.testing import CliRunner

from giano.cli import app
from giano.domain import ItemStatus, ValidationError, pr_summary
from tests.conftest import cut, make

PR = "https://github.com/acme/loja/pull/40"
OWN = "https://github.com/acme/loja/pull/41"


def cli(g, *args):
    return CliRunner().invoke(app, ["--db", g.db_path, *args])


@pytest.fixture
def grouped(g, project):
    a = g.items.create(project.id, make("A"))
    b = g.items.create(project.id, make("B", status=ItemStatus.DONE))
    c = g.items.create(project.id, make("C", status=ItemStatus.IN_PROGRESS))
    out = g.items.create(project.id, make("Fora"))
    group = g.groups.create(project.id, "Checkout", item_ids=[a.item_id, b.item_id, c.item_id])
    cut(g, project.id)
    return group, a, b, c, out


def test_link_moves_the_items_in_one_revision(g, project, grouped):
    group, a, b, c, out = grouped
    rev = g.items.latest_revision(project.id)
    r = g.items.link_group_pr(group.id, PR + "/files")
    assert r.url == PR and not r.already
    assert sorted(v.code for v in r.changed) == [a.code, c.code]  # b is done already
    assert g.items.latest_revision(project.id) == rev + 1
    assert g.items.get(a.item_id).data.status is ItemStatus.DEVELOPED
    assert g.items.get(b.item_id).data.status is ItemStatus.DONE
    assert g.items.get(out.item_id).data.status is ItemStatus.OPEN
    # Again: nothing changes.
    assert g.items.link_group_pr(group.id, PR).already
    assert g.items.latest_revision(project.id) == rev + 1


def test_keep_status(g, project, grouped):
    group, a, *_ = grouped
    rev = g.items.latest_revision(project.id)
    r = g.items.link_group_pr(group.id, PR, set_developed=False)
    assert r.changed == [] and g.items.latest_revision(project.id) == rev
    assert g.items.get(a.item_id).data.status is ItemStatus.OPEN


def test_items_show_the_group_pr(g, project, grouped):
    group, a, b, c, out = grouped
    g.items.link_pr([a.item_id], OWN)
    g.items.link_group_pr(group.id, PR)
    by_item = g.items.prs_by_item(project.id)
    assert [(p.url, p.group_code) for p in by_item[a.item_id]] == [(OWN, None), (PR, "G1")]
    assert [p.url for p in by_item[b.item_id]] == [PR]
    assert out.item_id not in by_item
    assert [p.url for p in g.items.prs(c.item_id)] == [PR]
    assert pr_summary(by_item[a.item_id]).label == "PRs vinculados"
    # The same URL linked to the item and to its group shows once.
    g.items.link_pr([b.item_id], PR)
    assert [p.group_id for p in g.items.prs(b.item_id)] == [None]
    # An item that leaves the group stops showing it; one that joins starts.
    g.groups.remove([c.item_id])
    g.groups.add(group.id, [out.item_id])
    by_item = g.items.prs_by_item(project.id)
    assert c.item_id not in by_item and [p.url for p in by_item[out.item_id]] == [PR]
    assert [p.url for p in g.items.group_prs(group.id)] == [PR]
    assert list(g.items.group_prs_by_group(project.id)) == [group.id]


def test_unlink(g, project, grouped):
    group, a, *_ = grouped
    g.items.link_group_pr(group.id, PR)
    with pytest.raises(ValidationError, match="do grupo G1"):
        g.items.unlink_pr(a.item_id, PR)
    g.items.unlink_group_pr(group.id, PR)
    assert g.items.prs(a.item_id) == []
    assert g.items.get(a.item_id).data.status is ItemStatus.DEVELOPED  # unchanged
    with pytest.raises(ValidationError):
        g.items.unlink_group_pr(group.id, PR)


def test_delete_group_drops_its_prs(g, project, grouped):
    group, a, *_ = grouped
    g.items.link_group_pr(group.id, PR)
    g.groups.delete(group.id)
    assert g.items.prs(a.item_id) == []


def test_archived_items_are_left_as_they_are(g, project, grouped):
    group, a, *_ = grouped
    g.items.archive(a.item_id)
    r = g.items.link_group_pr(group.id, PR)
    assert a.code not in [v.code for v in r.changed]
    assert g.items.get(a.item_id).data.archived


def test_cli(g, project, grouped):
    group, a, *_ = grouped
    r = cli(g, "grupo", "pr", "G1", PR, "-p", "MERC")
    assert r.exit_code == 0, r.output
    assert "vinculado ao grupo G1" in r.output and f"{a.code}: status → Desenvolvido" in r.output
    r = cli(g, "grupo", "pr", "Checkout", "-p", "MERC")
    assert "acme/loja#40" in r.output
    r = cli(g, "item", "pr", a.code)
    assert "(do grupo G1)" in r.output
    r = cli(g, "grupo", "ver", "G1", "-p", "MERC")
    assert "PR do grupo: acme/loja#40" in r.output
    r = cli(g, "grupo", "pr", "G1", PR, "-p", "MERC", "--remover")
    assert r.exit_code == 0 and "desvinculado" in r.output
    assert g.items.group_prs(group.id) == []
