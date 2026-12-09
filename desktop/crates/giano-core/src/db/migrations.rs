//! Schema migrations controlled by the `schema_version` table.
//!
//! The SQL is NOT here: it is the same `.sql` files the Python CLI/TUI use
//! (`src/giano/migrations/NNNN_descricao.sql` at the repository root), embedded by
//! `build.rs`. To change the schema, add a new file there (`giano migracao nova "..."`);
//! never edit an already released one.

use crate::db::Database;
use crate::error::{Error, Result};
use crate::params;

/// One migration file: `version` from the `NNNN` prefix, `name` = file name without `.sql`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Migration {
    pub version: i64,
    pub name: &'static str,
    pub sql: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/migrations.rs"));

/// SQL of a migration (tests build old databases with it).
pub fn script(version: i64) -> &'static str {
    MIGRATIONS[(version - 1) as usize].sql
}

pub fn current_version(db: &Database) -> Result<i64> {
    db.execute("CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL)", params![])?;
    let row = db.query_one("SELECT MAX(version) FROM schema_version", params![])?;
    Ok(row.and_then(|r| r.at::<Option<i64>>(0)).unwrap_or(0))
}

/// `schema_version.name` (the file applied) came after V8: add it to older tables and fill
/// in the names of what they already applied. Only runs when migrating.
fn ensure_name_column(db: &Database) -> Result<()> {
    let has_name = db
        .query("PRAGMA table_info(schema_version)", params![])?
        .iter()
        .any(|r| r.at::<String>(1) == "name");
    if has_name {
        return Ok(());
    }
    let cases: Vec<String> =
        MIGRATIONS.iter().map(|m| format!("WHEN {} THEN '{}'", m.version, m.name)).collect();
    db.execute_script(&format!(
        "BEGIN IMMEDIATE;\nALTER TABLE schema_version ADD COLUMN name TEXT;\n\
         UPDATE schema_version SET name = CASE version {} END;\nCOMMIT;",
        cases.join(" ")
    ))
}

/// Apply pending migrations. Returns the resulting schema version.
///
/// Foreign keys are switched off while migrating (the pragma is a no-op inside a
/// transaction), so a script can rebuild a referenced table; each migration is checked with
/// `PRAGMA foreign_key_check` before it commits.
pub fn migrate(db: &Database) -> Result<i64> {
    db.session(|| {
        let mut version = current_version(db)?;
        let pending: Vec<_> = MIGRATIONS.iter().filter(|m| m.version > version).collect();
        if pending.is_empty() {
            return Ok(version);
        }
        ensure_name_column(db)?;
        let fk_on = db
            .query_one("PRAGMA foreign_keys", params![])?
            .map(|r| r.at::<i64>(0) != 0)
            .unwrap_or(true);
        db.execute("PRAGMA foreign_keys = OFF", params![])?;
        let result: Result<i64> = (|| {
            for m in pending {
                let (target, name) = (m.version, m.name);
                let applied: Result<()> = (|| {
                    db.execute_script(&format!(
                        "BEGIN IMMEDIATE;\n{}\nINSERT INTO schema_version (version, name) VALUES ({target}, '{name}');",
                        m.sql
                    ))?;
                    let broken = db.query("PRAGMA foreign_key_check", params![])?;
                    if !broken.is_empty() {
                        let sample: Vec<String> =
                            broken.iter().take(5).map(|r| format!("{:?}", r.values())).collect();
                        return Err(Error::Database(format!(
                            "Migração {name}: chaves estrangeiras inválidas {}",
                            sample.join(", ")
                        )));
                    }
                    db.execute("COMMIT", params![])?;
                    Ok(())
                })();
                if let Err(e) = applied {
                    let _ = db.execute("ROLLBACK", params![]);
                    return Err(e);
                }
                version = target;
            }
            Ok(version)
        })();
        let restore = db.execute(
            if fk_on { "PRAGMA foreign_keys = ON" } else { "PRAGMA foreign_keys = OFF" },
            params![],
        );
        let version = result?;
        restore?;
        Ok(version)
    })
}
