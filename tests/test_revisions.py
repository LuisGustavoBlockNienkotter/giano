"""Revision rules: append-only versions, reconstruction, no-op edits, deletes."""

from __future__ import annotations

from dataclasses import replace

import pytest

from giano.db import Database
from giano.db.migrations import MIGRATIONS
from giano.domain import ItemStatus, ItemType, Priority, ValidationError
from tests.conftest import cut, make


def titles(views):
    return [v.data.title for v in views]


def test_new_project_starts_at_revision_zero(g, project):
    assert g.items.latest_revision(project.id) == 0
    assert g.items.list_items(project.id) == []
    assert g.items.revisions(project.id) == []


def test_create_assigns_sequential_ids_and_revisions(g, project):
    a = g.items.create(project.id, make("Primeiro"))
    cut(g, project.id)
    b = g.items.create(project.id, make("Segundo"))
    assert (a.code, b.code) == ("MERC-1", "MERC-2")
    assert (a.rev_start, b.rev_start) == (1, 2)
    assert a.rev_end is None
    revs = g.items.revisions(project.id)
    assert [r.number for r in revs] == [2, 1]
    assert revs[1].summary == "MERC-1 criado: Primeiro"
    assert revs[0].is_open and [c.summary for c in revs[0].changes] == ["MERC-2 criado: Segundo"]


def test_numbering_is_per_project(g, project):
    other = g.projects.create("P2K", "P2000")
    g.items.create(project.id, make("A"))
    cut(g, project.id)
    g.items.create(project.id, make("B"))
    x = g.items.create(other.id, make("X"))
    assert x.code == "P2K-1"
    assert g.items.latest_revision(other.id) == 1
    assert g.items.latest_revision(project.id) == 2


def test_update_closes_version_and_inserts_new(g, project):
    a = g.items.create(project.id, make("Item", priority=Priority.HIGH))
    cut(g, project.id)
    new = g.items.update(a.item_id, replace(a.data, priority=Priority.MEDIUM))
    assert new.rev_start == 2 and new.rev_end is None
    history = g.items.history(a.item_id)
    assert [(h.rev_start, h.rev_end) for h in history] == [(1, 2), (2, None)]
    assert cut(g, project.id).summary == "MERC-1: prioridade Alta → Média"


def test_save_without_change_creates_no_revision(g, project):
    a = g.items.create(project.id, make("Item", tags=("b", "a"), body="texto"))
    # Same content, different formatting: tag order/case, trailing whitespace, CRLF.
    same = replace(a.data, title="  Item ", tags=("A", "b"), body="texto  \r\n\n")
    assert g.items.update(a.item_id, same) is None
    assert g.items.latest_revision(project.id) == 1
    assert len(g.items.history(a.item_id)) == 1


def test_list_reconstruction_at_any_revision(g, project):
    a = g.items.create(project.id, make("A"))                      # rev 1
    cut(g, project.id)
    b = g.items.create(project.id, make("B"))                      # rev 2
    cut(g, project.id)
    g.items.update(a.item_id, replace(a.data, title="A2"))         # rev 3
    cut(g, project.id)
    g.items.delete(b.item_id)                                      # rev 4
    cut(g, project.id)
    c = g.items.create(project.id, make("C"))                      # rev 5
    cut(g, project.id)
    g.items.set_status(c.item_id, ItemStatus.DONE)                 # rev 6

    expected = {
        0: [],
        1: ["A"],
        2: ["A", "B"],
        3: ["A2", "B"],
        4: ["A2"],
        5: ["A2", "C"],
        6: ["A2", "C"],
    }
    for rev, names in expected.items():
        assert titles(g.items.list_items(project.id, rev)) == names, rev
    assert g.items.list_items(project.id, 5)[1].data.status == ItemStatus.OPEN
    assert g.items.list_items(project.id, 6)[1].data.status == ItemStatus.DONE
    assert titles(g.items.list_items(project.id)) == ["A2", "C"]


def test_delete_only_closes_current_version(g, project):
    a = g.items.create(project.id, make("A"))
    cut(g, project.id)
    rev = g.items.delete(a.item_id)
    assert rev == 2
    history = g.items.history(a.item_id)
    assert [(h.rev_start, h.rev_end) for h in history] == [(1, 2)]
    assert g.items.get(a.item_id) is None
    assert g.items.get(a.item_id, rev=1).data.title == "A"
    assert g.items.revisions(project.id)[0].changes[0].summary == "MERC-1 excluído: A"
    with pytest.raises(ValidationError):
        g.items.delete(a.item_id)
    with pytest.raises(ValidationError):
        g.items.update(a.item_id, make("ressuscitar"))


def test_deleted_number_is_never_reused(g, project):
    a = g.items.create(project.id, make("A"))
    g.items.delete(a.item_id)
    b = g.items.create(project.id, make("B"))
    assert b.code == "MERC-2"


def test_tags_belong_to_versions(g, project):
    a = g.items.create(project.id, make("A", tags=("ux",)))
    cut(g, project.id)
    g.items.set_tags(a.item_id, ("ux", "api"))
    cut(g, project.id)
    g.items.set_tags(a.item_id, "api")
    cut(g, project.id)
    assert g.items.list_items(project.id, 1)[0].data.tags == ("ux",)
    assert g.items.list_items(project.id, 2)[0].data.tags == ("api", "ux")
    assert g.items.list_items(project.id, 3)[0].data.tags == ("api",)
    summaries = [r.summary for r in g.items.revisions(project.id)]
    assert summaries[1] == "MERC-1: tags +api"
    assert summaries[0] == "MERC-1: tags −ux"
    assert g.items.all_tags() == ["api"]


def test_multi_field_summary(g, project):
    a = g.items.create(project.id, make("A"))
    cut(g, project.id)
    g.items.update(
        a.item_id,
        replace(a.data, status=ItemStatus.APPROVED, difficulty=5, body="novo", type=ItemType.ADJUSTMENT),
    )
    s = cut(g, project.id).summary
    assert s == "MERC-1: tipo Melhoria → Ajuste; dificuldade 3/5 → 5/5; status Aberto → Aprovado; corpo alterado"


def test_change_is_atomic(g, project, monkeypatch):
    a = g.items.create(project.id, make("A"))
    from giano.db import items as repo

    def boom(*args, **kwargs):
        raise RuntimeError("falha simulada")
    monkeypatch.setattr(repo, "insert_versions", boom)  # after the current version was closed
    monkeypatch.setattr(repo, "insert_version", boom)
    with pytest.raises(RuntimeError):
        g.items.update(a.item_id, replace(a.data, title="B"))
    # Nothing half-written: no new revision, the version is still current.
    assert g.items.latest_revision(project.id) == 1
    assert g.items.get(a.item_id).data.title == "A"
    assert g.items.get(a.item_id).rev_end is None


def test_validation(g, project):
    with pytest.raises(ValidationError):
        g.items.create(project.id, make("   "))
    with pytest.raises(ValidationError):
        g.items.create(project.id, make("x", difficulty=6))
    assert g.items.latest_revision(project.id) == 0


def test_archived_project_rejects_new_items(g, project):
    g.projects.set_active(project.id, False)
    with pytest.raises(ValidationError):
        g.items.create(project.id, make("A"))


def test_get_by_code(g, project):
    a = g.items.create(project.id, make("A"))
    assert g.items.get_by_code("merc-1").item_id == a.item_id
    assert g.items.get_by_code("MERC-99") is None
    assert g.items.get_by_code("bogus") is None


def test_migrations_are_idempotent(tmp_path):
    path = tmp_path / "m.db"
    db = Database(path)
    db.close()
    db = Database(path)
    assert db.query_one("SELECT MAX(version) FROM schema_version")[0] >= 1
    assert db.query_one("SELECT COUNT(*) FROM schema_version")[0] == len(MIGRATIONS)
    db.close()


def test_project_chats_table(g, project):
    """V7: chats of the desktop app, shared by the CLI's database (the CLI does not use them)."""
    g.db.execute(
        "INSERT INTO project_chats (project_id, session_id, title, computer, cwd, created_at, "
        "last_activity_at) VALUES (?, 's1', 'Chat', 'PC', 'C:/dev/x', '2026-01-01', '2026-01-01')",
        (project.id,),
    )
    assert g.db.query_one("SELECT title FROM project_chats")["title"] == "Chat"


def test_set_status_many_one_revision_for_the_block(g, project):
    a = g.items.create(project.id, make("A"))
    b = g.items.create(project.id, make("B", status=ItemStatus.IN_PROGRESS))
    c = g.items.create(project.id, make("C"))
    cut(g, project.id)  # rev 1
    g.items.open_revision(project.id)
    cut(g, project.id)  # empty: dropped
    for v in (a, b, c):
        g.items.set_tags(v.item_id, ("x",))
        cut(g, project.id)  # revs 2, 3, 4
    seen = []
    changed = g.items.set_status_many(
        [a.item_id, b.item_id, c.item_id, a.item_id], ItemStatus.IN_PROGRESS,
        progress=lambda d, t: seen.append((d, t)),
    )
    assert [v.code for v in changed] == ["MERC-1", "MERC-3"]  # B already was; A once
    assert [v.rev_start for v in changed] == [5, 5]
    assert seen == [(0, 2), (2, 2)]  # one write for all (GIANO-15.1)
    rev = g.items.revisions(project.id)[0]
    assert (rev.number, rev.is_open) == (5, True)  # into the open revision (GIANO-23)
    assert [c.summary for c in rev.changes] == [
        "MERC-1: status Aberto → Em desenvolvimento",
        "MERC-3: status Aberto → Em desenvolvimento",
    ]
    assert {v.data.status for v in g.items.list_items(project.id)} == {ItemStatus.IN_PROGRESS}
    # Nothing to change: no revision.
    assert g.items.set_status_many([a.item_id, b.item_id], ItemStatus.IN_PROGRESS) == []
    assert g.items.latest_revision(project.id) == 5


def test_set_status_many_is_all_or_nothing(g, project):
    a = g.items.create(project.id, make("A"))
    b = g.items.create(project.id, make("B"))
    g.items.archive(b.item_id)
    cut(g, project.id)  # rev 1
    with pytest.raises(ValidationError, match="MERC-2 está arquivado"):
        g.items.set_status_many([a.item_id, b.item_id], ItemStatus.DONE)
    with pytest.raises(ValidationError):
        g.items.set_status_many([a.item_id, 999], ItemStatus.DONE)
    assert g.items.get(a.item_id).data.status == ItemStatus.OPEN
    assert g.items.latest_revision(project.id) == 1
