"""Schema migrations: one ``.sql`` file per migration, controlled by ``schema_version``.

The files live in ``src/giano/migrations/`` (package data), named
``NNNN_descricao.sql``: a 4-digit version (1, 2, 3... with no gaps) and a description.
They are the single source for both stacks: the desktop app (Rust) embeds the same
folder at build time (``desktop/crates/giano-core/build.rs``).

To change the schema, add a new file (``giano migracao nova "descricao"``); never edit
an already released one.
"""

from __future__ import annotations

import re
import unicodedata
from importlib import resources
from pathlib import Path
from typing import TYPE_CHECKING, NamedTuple

if TYPE_CHECKING:
    from giano.db.connection import Database

FILE_RE = re.compile(r"^(\d{4})_([a-z0-9]+(?:_[a-z0-9]+)*)\.sql$")

NEW_MIGRATION_TEMPLATE = """\
-- {description}
--
-- Runs once, in its own transaction, with foreign keys off (checked with
-- PRAGMA foreign_key_check before the commit). Never edit a released migration:
-- add a new one. The SQL must work on SQLite and Turso (libSQL).

"""


class Migration(NamedTuple):
    version: int
    name: str  # file name without ".sql", e.g. "0001_schema_inicial"
    sql: str


def migrations_dir() -> Path:
    """Folder with the migration files (``src/giano/migrations`` in a checkout)."""
    return Path(str(resources.files("giano").joinpath("migrations")))


def load_migrations(folder: Path | None = None) -> list[Migration]:
    """Read and validate the migration files, ordered by version."""
    folder = folder or migrations_dir()
    found: list[Migration] = []
    for path in folder.iterdir():
        if path.suffix != ".sql":
            continue
        m = FILE_RE.match(path.name)
        if not m:
            raise RuntimeError(
                f"Migração com nome inválido: {path.name} (esperado NNNN_descricao.sql)"
            )
        sql = path.read_text(encoding="utf-8").replace("\r\n", "\n")
        found.append(Migration(int(m.group(1)), path.stem, sql))
    found.sort()
    for expected, mig in enumerate(found, start=1):
        if mig.version != expected:
            raise RuntimeError(
                f"Migrações fora de sequência: esperado {expected:04d}, achado {mig.name}"
            )
    return found


MIGRATIONS: list[Migration] = load_migrations()


def script(version: int) -> str:
    """SQL of a migration (tests build old databases with it)."""
    return MIGRATIONS[version - 1].sql


def slugify(description: str) -> str:
    text = unicodedata.normalize("NFKD", description).encode("ascii", "ignore").decode()
    return re.sub(r"[^a-z0-9]+", "_", text.lower()).strip("_")


def new_migration_file(description: str, folder: Path | None = None) -> Path:
    """Create the skeleton of the next migration (like ``make:migration``)."""
    from giano.domain import ValidationError

    slug = slugify(description)
    if not slug:
        raise ValidationError("Informe uma descrição para a migração.")
    folder = folder or migrations_dir()
    if not folder.is_dir():
        raise ValidationError(f"Pasta de migrações não encontrada: {folder}")
    version = len(load_migrations(folder)) + 1
    path = folder / f"{version:04d}_{slug}.sql"
    path.write_text(
        NEW_MIGRATION_TEMPLATE.format(description=description.strip()),
        encoding="utf-8",
        newline="\n",
    )
    return path


def current_version(db: Database) -> int:
    db.conn.execute("CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL)")
    row = db.conn.execute("SELECT MAX(version) FROM schema_version").fetchone()
    return row[0] or 0


def _ensure_name_column(db: Database) -> None:
    """``schema_version.name`` (the file applied) came after V8: add it to older tables
    and fill in the names of what they already applied. Only runs when migrating."""
    columns = {r[1] for r in db.conn.execute("PRAGMA table_info(schema_version)").fetchall()}
    if "name" in columns:
        return
    cases = " ".join(f"WHEN {m.version} THEN '{m.name}'" for m in MIGRATIONS)
    db.conn.executescript(
        "BEGIN IMMEDIATE;\n"
        "ALTER TABLE schema_version ADD COLUMN name TEXT;\n"
        f"UPDATE schema_version SET name = CASE version {cases} END;\n"
        "COMMIT;"
    )


def migrate(db: Database) -> int:
    """Apply pending migrations. Returns the resulting schema version.

    Foreign keys are switched off while migrating (the pragma is a no-op inside a
    transaction), so a script can rebuild a referenced table; each migration is
    checked with ``PRAGMA foreign_key_check`` before it commits.
    """
    version = current_version(db)
    pending = [m for m in MIGRATIONS if m.version > version]
    if not pending:
        return version
    _ensure_name_column(db)
    fk_on = db.conn.execute("PRAGMA foreign_keys").fetchone()[0]
    db.conn.execute("PRAGMA foreign_keys = OFF")
    try:
        for target, name, sql in pending:
            # executescript commits a pending transaction first: open it in the script.
            try:
                db.conn.executescript(
                    f"BEGIN IMMEDIATE;\n{sql}\n"
                    f"INSERT INTO schema_version (version, name) VALUES ({target}, '{name}');"
                )
                broken = db.conn.execute("PRAGMA foreign_key_check").fetchall()
                if broken:
                    raise RuntimeError(
                        f"Migração {name}: chaves estrangeiras inválidas {[tuple(r) for r in broken[:5]]}"
                    )
                db.conn.execute("COMMIT")
            except Exception:
                if db.conn.in_transaction:
                    db.conn.execute("ROLLBACK")
                raise
            version = target
    finally:
        db.conn.execute(f"PRAGMA foreign_keys = {'ON' if fk_on else 'OFF'}")
    return version
