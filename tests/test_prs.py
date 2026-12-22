"""Pull requests linked to items and the status "Desenvolvido" (V8)."""

from __future__ import annotations

import sqlite3

import pytest
from typer.testing import CliRunner

from giano.cli import app
from giano.db import Database
from giano.domain import (
    ItemStatus,
    PrState,
    ValidationError,
    normalize_pr_url,
    parse_choice,
    pr_label,
    pr_summary,
)
from tests.conftest import cut, make

PR = "https://github.com/acme/loja/pull/12"


def cli(g, *args):
    return CliRunner().invoke(app, ["--db", g.db_path, *args])


def test_developed_status():
    assert parse_choice(ItemStatus, "desenvolvido") is ItemStatus.DEVELOPED
    assert parse_choice(ItemStatus, "Em desenvolvimento") is ItemStatus.IN_PROGRESS
    order = list(ItemStatus)
    assert order.index(ItemStatus.IN_PROGRESS) < order.index(ItemStatus.DEVELOPED) < order.index(ItemStatus.DONE)
    assert ItemStatus.DEVELOPED.label == "Desenvolvido"


def test_developed_is_stored(g, project):
    v = g.items.create(project.id, make("A", status=ItemStatus.DEVELOPED))
    assert g.items.get(v.item_id).data.status is ItemStatus.DEVELOPED


def test_pr_urls():
    assert normalize_pr_url(" https://github.com/acme/loja/pull/12/files ") == PR
    assert normalize_pr_url("https://gitlab.com/g/sub/proj/-/merge_requests/7/diffs").endswith("/merge_requests/7")
    assert normalize_pr_url("https://example.com/review/9/") == "https://example.com/review/9"
    with pytest.raises(ValidationError):
        normalize_pr_url("acme/loja#12")
    assert pr_label(PR) == "acme/loja#12"
    assert pr_label("https://dev.azure.com/org/proj/_git/repo/pullrequest/5") == "org/proj/repo#5"
    assert pr_label("https://example.com/review/9") == "https://example.com/review/9"


def test_link_pr_moves_to_developed_in_one_revision(g, project):
    a = g.items.create(project.id, make("A", status=ItemStatus.IN_PROGRESS))
    b = g.items.create(project.id, make("B"))
    c = g.items.create(project.id, make("C", status=ItemStatus.DONE))
    cut(g, project.id)
    before = g.items.latest_revision(project.id)

    result = g.items.link_pr([a.item_id, b.item_id, c.item_id, a.item_id], PR + "/files")
    assert [v.code for v in result.linked] == ["MERC-1", "MERC-2", "MERC-3"]
    assert [(v.code, v.data.status) for v in result.changed] == [
        ("MERC-1", ItemStatus.DEVELOPED),
        ("MERC-2", ItemStatus.DEVELOPED),
    ]
    assert g.items.get(c.item_id).data.status is ItemStatus.DONE  # done stays done
    assert g.items.latest_revision(project.id) == before + 1
    rev = g.items.revisions(project.id)[0]
    assert rev.is_open and len(rev.changes) == 2  # into the open revision (GIANO-23)
    assert [(e["kind"], e["source"]) for e in g.items.events(b.item_id)] == [
        ("created", "manual"), ("status", "pr")]
    assert [p.url for p in g.items.prs(a.item_id)] == [PR]
    assert set(g.items.prs_by_item(project.id)) == {a.item_id, b.item_id, c.item_id}

    # Again: nothing new, no revision.
    again = g.items.link_pr([a.item_id], PR)
    assert (again.linked, [v.code for v in again.already], again.changed) == ([], ["MERC-1"], [])
    assert g.items.latest_revision(project.id) == before + 1

    # The link is not versioned: unlinking keeps the status and makes no revision.
    g.items.unlink_pr(a.item_id, PR + "/")
    assert g.items.prs(a.item_id) == []
    assert g.items.get(a.item_id).data.status is ItemStatus.DEVELOPED
    assert g.items.latest_revision(project.id) == before + 1
    with pytest.raises(ValidationError, match="não está vinculado"):
        g.items.unlink_pr(a.item_id, PR)


def test_link_pr_keep_status_and_refusals(g, project):
    a = g.items.create(project.id, make("A"))
    result = g.items.link_pr([a.item_id], PR, set_developed=False)
    assert result.changed == [] and g.items.get(a.item_id).data.status is ItemStatus.OPEN

    b = g.items.create(project.id, make("B"))
    g.items.archive(b.item_id)
    with pytest.raises(ValidationError, match="arquivado"):
        g.items.link_pr([a.item_id, b.item_id], "https://github.com/acme/loja/pull/13")
    assert len(g.items.prs(a.item_id)) == 1  # all or nothing
    with pytest.raises(ValidationError):
        g.items.link_pr([], PR)


def test_link_pr_into_open_revision(g, project):
    a = g.items.create(project.id, make("A"))
    rev = g.items.open_revision(project.id, "Sprint")
    g.items.link_pr([a.item_id], PR)
    assert g.items.get(a.item_id).rev_start == rev.number
    assert g.items.get_open_revision(project.id).number == rev.number


def test_cli_item_pr(g, project):
    g.items.create(project.id, make("A", status=ItemStatus.IN_PROGRESS))
    g.items.create(project.id, make("B", status=ItemStatus.DONE))
    r = cli(g, "item", "pr", "MERC-1,MERC-2", PR)
    assert r.exit_code == 0, r.output
    assert "PR acme/loja#12 vinculado a MERC-1, MERC-2." in r.output
    assert "MERC-1: status → Desenvolvido" in r.output
    assert "MERC-2: status mantido (Concluído)." in r.output

    r = cli(g, "item", "pr", "MERC-1")
    assert "MERC-1: acme/loja#12 · " + PR in r.output
    r = cli(g, "item", "ver", "MERC-1")
    assert f"PR: acme/loja#12 · {PR}" in r.output
    r = cli(g, "item", "pr", "MERC-1", PR, "--remover")
    assert r.exit_code == 0 and "desvinculado" in r.output
    r = cli(g, "item", "pr", "MERC-1")
    assert "nenhum PR vinculado" in r.output
    r = cli(g, "item", "pr", "MERC-1", "nada")
    assert r.exit_code != 0 and "https://" in r.output
    r = cli(g, "item", "editar", "MERC-1", "--status", "desenvolvido")
    assert r.exit_code == 0


def test_v8_keeps_versions_tags_and_search(tmp_path):
    """A database at V7 migrates: same version ids, tags and search still linked."""
    from giano.db.migrations import MIGRATIONS

    path = tmp_path / "v7.db"
    conn = sqlite3.connect(path)
    conn.execute("CREATE TABLE schema_version (version INTEGER NOT NULL)")
    for version, _name, sql in MIGRATIONS:
        if version > 7:
            break
        conn.executescript(sql)
        conn.execute("INSERT INTO schema_version VALUES (?)", (version,))
    conn.executescript(
        """
        INSERT INTO projects (id, code, name, created_at) VALUES (1, 'MERC', 'M', '2026-01-01');
        INSERT INTO revisions (project_id, number, created_at, summary) VALUES (1, 1, '2026-01-01', 'x');
        INSERT INTO items (id, project_id, number, created_at) VALUES (1, 1, 1, '2026-01-01');
        INSERT INTO item_versions (id, item_id, rev_start, title, type, priority, difficulty, status, archived)
            VALUES (40, 1, 1, 'Login', 'improvement', 'high', 2, 'in_progress', 0);
        INSERT INTO tags (id, name) VALUES (1, 'sso');
        INSERT INTO item_version_tags VALUES (40, 1);
        INSERT INTO item_fts (rowid, title, body, tags) VALUES (40, 'Login', '', 'sso');
        """
    )
    conn.commit()
    conn.close()

    db = Database(path)
    assert db.query_one("SELECT MAX(version) FROM schema_version")[0] == len(MIGRATIONS)
    row = db.query_one("SELECT id, status, archived FROM item_versions")
    assert (row["id"], row["status"], row["archived"]) == (40, "in_progress", 0)
    assert db.query_one("SELECT version_id FROM item_version_tags")[0] == 40
    db.execute("UPDATE item_versions SET status = 'developed' WHERE id = 40")
    with pytest.raises(sqlite3.IntegrityError):
        db.execute("UPDATE item_versions SET status = 'bogus' WHERE id = 40")
    with pytest.raises(sqlite3.IntegrityError):
        db.execute(
            "INSERT INTO item_versions (item_id, rev_start, title, type, priority, difficulty, status) "
            "VALUES (1, 2, 'x', 'improvement', 'high', 2, 'open')"
        )  # still one current version per item
    db.close()


def _set_state(g, url, state, merged_at=None):
    """What the desktop app stores after reading the PR from GitHub (V9)."""
    g.db.execute(
        "UPDATE item_prs SET state = ?, merged_at = ?, checked_at = ? WHERE url = ?",
        (state, merged_at, "2026-12-09T10:00:00", url),
    )


def test_pr_status_and_summary(g, project):
    a = g.items.create(project.id, make("A"))
    g.items.link_pr([a.item_id], PR)
    [p] = g.items.prs(a.item_id)
    assert (p.state, p.merged_at, p.checked_at) == (None, None, None)
    assert pr_summary([p]).kind == "unknown"
    assert pr_summary([]) is None

    _set_state(g, PR, "merged", "2026-12-08T15:30:00Z")
    [p] = g.items.prs_by_item(project.id)[a.item_id]
    assert p.state is PrState.MERGED and p.merged_at == "2026-12-08T15:30:00Z"
    assert pr_summary([p]).label == "PR mergeado"
    with pytest.raises(sqlite3.IntegrityError):
        g.db.execute("UPDATE item_prs SET state = 'bogus'")

    pr2 = "https://github.com/acme/loja/pull/13"
    pr3 = "https://github.com/acme/loja/pull/14"
    g.items.link_pr([a.item_id], pr2)
    g.items.link_pr([a.item_id], pr3)
    _set_state(g, pr2, "open")
    _set_state(g, pr3, "closed")
    s = pr_summary(g.items.prs(a.item_id))
    assert (s.kind, s.merged, s.total, s.label) == ("partial", 1, 2, "PRs: 1 de 2 mergeados")
    _set_state(g, pr2, "merged")  # the closed one was replaced: the item counts as merged
    assert pr_summary(g.items.prs(a.item_id)).kind == "merged"
    _set_state(g, PR, "closed")
    _set_state(g, pr2, "closed")
    assert pr_summary(g.items.prs(a.item_id)).label == "PRs fechados"
    _set_state(g, pr2, "open")
    assert pr_summary(g.items.prs(a.item_id)).label == "PR aberto"


def test_cli_shows_pr_status(g, project):
    g.items.create(project.id, make("A"))
    g.items.create(project.id, make("B"))
    g.items.link_pr([1], PR)
    r = cli(g, "itens", "-p", "MERC")
    lines = r.output.splitlines()
    assert lines[0].endswith("· PR vinculado") and "PR" not in lines[1]
    _set_state(g, PR, "merged", "2026-12-08T15:30:00")
    r = cli(g, "itens", "-p", "MERC")
    assert r.output.splitlines()[0].endswith("tags: — · PR mergeado")
    r = cli(g, "item", "ver", "MERC-1")
    assert f"PR: acme/loja#12 · {PR} · Mergeado em 08/12/2026 15:30" in r.output
    r = cli(g, "item", "pr", "MERC-1")
    assert "· Mergeado em 08/12/2026 15:30" in r.output
