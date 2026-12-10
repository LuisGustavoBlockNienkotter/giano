//! Migration files: the app embeds the SAME `.sql` files as the Python CLI/TUI
//! (`src/giano/migrations`), and `schema_version` records the name of each one.

use giano_core::db::migrations::{script, MIGRATIONS};
use giano_core::db::Database;
use giano_core::params;
use std::path::PathBuf;

fn folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../src/giano/migrations")
}

#[test]
fn embeds_the_python_migration_files() {
    let mut files: Vec<(String, String)> = std::fs::read_dir(folder())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("sql"))
        .map(|p| {
            let sql = std::fs::read_to_string(&p).unwrap();
            (p.file_stem().unwrap().to_str().unwrap().to_string(), sql)
        })
        .collect();
    files.sort();
    let embedded: Vec<(String, String)> =
        MIGRATIONS.iter().map(|m| (m.name.to_string(), m.sql.to_string())).collect();
    assert_eq!(embedded, files);
    let versions: Vec<i64> = MIGRATIONS.iter().map(|m| m.version).collect();
    assert_eq!(versions, (1..=files.len() as i64).collect::<Vec<_>>());
    assert_eq!(MIGRATIONS[0].name, "0001_schema_inicial");
    assert_eq!(MIGRATIONS[7].name, "0008_desenvolvido_e_prs");
    assert_eq!(MIGRATIONS[8].name, "0009_status_dos_prs");
    assert_eq!(MIGRATIONS[9].name, "0010_arquivamento_automatico");
    assert!(script(1).contains("CREATE TABLE projects"));
}

fn names(db: &Database) -> Vec<(i64, String)> {
    db.query("SELECT version, name FROM schema_version ORDER BY version", params![])
        .unwrap()
        .iter()
        .map(|r| (r.get::<i64>("version"), r.get::<String>("name")))
        .collect()
}

fn expected() -> Vec<(i64, String)> {
    MIGRATIONS.iter().map(|m| (m.version, m.name.to_string())).collect()
}

#[test]
fn schema_version_records_names() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open_local(&dir.path().join("x.db")).unwrap();
    assert_eq!(names(&db), expected());
}

#[test]
fn old_schema_version_gets_names() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v7.db");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL)").unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version <= 7) {
            conn.execute_batch(m.sql).unwrap();
            conn.execute("INSERT INTO schema_version VALUES (?1)", [m.version]).unwrap();
        }
    }
    let db = Database::open_local(&path).unwrap();
    assert_eq!(names(&db), expected());
}
