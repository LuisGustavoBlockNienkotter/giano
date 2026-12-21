"""Migration files: discovery, schema_version names, the skeleton command, and the
check that the desktop app (Rust) embeds the same list."""

from __future__ import annotations

import re
import sqlite3
from pathlib import Path

import pytest

from giano.cli import app
from giano.db.connection import Database
from giano.db.migrations import (
    MIGRATIONS,
    load_migrations,
    migrations_dir,
    new_migration_file,
    script,
    slugify,
)
from giano.domain import ValidationError
from typer.testing import CliRunner

ROOT = Path(__file__).resolve().parents[1]


def test_files_are_the_migrations():
    folder = ROOT / "src" / "giano" / "migrations"
    assert migrations_dir().resolve() == folder.resolve()
    names = sorted(p.stem for p in folder.glob("*.sql"))
    assert [m.name for m in MIGRATIONS] == names
    assert [m.version for m in MIGRATIONS] == list(range(1, len(names) + 1))
    assert names[:10] == [
        "0001_schema_inicial",
        "0002_itens_arquivados",
        "0003_adendos",
        "0004_revisoes_em_bloco",
        "0005_data_de_controle",
        "0006_repositorio_do_projeto",
        "0007_chats_do_projeto",
        "0008_desenvolvido_e_prs",
        "0009_status_dos_prs",
        "0010_arquivamento_automatico",
    ]
    assert "CREATE TABLE projects" in script(1)


def test_rust_embeds_the_same_folder():
    """giano-core's build.rs reads this same folder: no second copy of the SQL in Rust."""
    core = ROOT / "desktop" / "crates" / "giano-core"
    build = (core / "build.rs").read_text(encoding="utf-8")
    assert "src/giano/migrations" in build
    rust = (core / "src" / "db" / "migrations.rs").read_text(encoding="utf-8")
    assert "CREATE TABLE projects" not in rust and "pub const V1" not in rust
    assert not list(core.rglob("*.sql"))


def test_schema_version_records_names(tmp_path):
    db = Database(tmp_path / "x.db")
    rows = db.query("SELECT version, name FROM schema_version ORDER BY version")
    assert [(r["version"], r["name"]) for r in rows] == [(m.version, m.name) for m in MIGRATIONS]


def test_old_schema_version_gets_names(tmp_path):
    """A database migrated before the files (no name column) keeps its versions, gets the
    names filled in and applies only what is pending."""
    path = tmp_path / "v7.db"
    conn = sqlite3.connect(path)
    conn.execute("CREATE TABLE schema_version (version INTEGER NOT NULL)")
    for m in MIGRATIONS[:7]:
        conn.executescript(m.sql)
        conn.execute("INSERT INTO schema_version VALUES (?)", (m.version,))
    conn.commit()
    conn.close()

    db = Database(path)
    rows = db.query("SELECT version, name FROM schema_version ORDER BY version")
    assert [(r["version"], r["name"]) for r in rows] == [(m.version, m.name) for m in MIGRATIONS]


def test_invalid_folder(tmp_path):
    (tmp_path / "0001_a.sql").write_text("SELECT 1;")
    (tmp_path / "0003_c.sql").write_text("SELECT 1;")
    with pytest.raises(RuntimeError, match="fora de sequência"):
        load_migrations(tmp_path)
    (tmp_path / "0002-B.sql").write_text("SELECT 1;")
    with pytest.raises(RuntimeError, match="nome inválido"):
        load_migrations(tmp_path)


def test_new_migration_file(tmp_path):
    for m in MIGRATIONS:
        (tmp_path / f"{m.name}.sql").write_text(m.sql, encoding="utf-8")
    path = new_migration_file("Índice de notas por data!", tmp_path)
    assert path.name == f"{len(MIGRATIONS) + 1:04d}_indice_de_notas_por_data.sql"
    assert path.read_text(encoding="utf-8").startswith("-- Índice de notas por data!\n")
    assert load_migrations(tmp_path)[-1].name == path.stem
    with pytest.raises(ValidationError):
        new_migration_file("  !!  ", tmp_path)


def test_cli_migracao_nova(tmp_path):
    r = CliRunner().invoke(app, ["migracao", "nova", "tabela de anexos", "--pasta", str(tmp_path)])
    assert r.exit_code == 0, r.output
    assert (tmp_path / "0001_tabela_de_anexos.sql").exists()
    assert re.search(r"0001_tabela_de_anexos\.sql", r.output.replace("\n", ""))


def test_slugify():
    assert slugify("Ação: PRs & chats") == "acao_prs_chats"


def test_chats_can_be_archived(tmp_path):
    # V13 (GIANO-21): project_chats.archived_at, NULL = active (used by the desktop app).
    db = Database(tmp_path / "g.db")
    cols = {r["name"] for r in db.query("PRAGMA table_info(project_chats)")}
    assert "archived_at" in cols
