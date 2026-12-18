//! The ONLY place with SQL. `Database` hides the two drivers (a local SQLite file through
//! rusqlite, or Turso through Hrana over HTTP) behind four methods: `execute`, `query`,
//! `query_one` and `transaction`.
//!
//! Every write goes through [`Database::transaction`], which opens `BEGIN IMMEDIATE` so that
//! a whole change (e.g. a new revision) is atomic and serialized against other processes
//! (the TUI, the CLI and this app may run at the same time, on this or other computers).
//!
//! Parameters are positional (`?`, or `?N` to reuse one); both drivers accept them.
//!
//! On Turso every statement is an HTTP round trip, so writes use
//! [`Database::execute_deferred`] for statements whose result is not read: inside a session
//! they wait and go together with the next statement (and the `COMMIT`). The transaction's
//! `BEGIN IMMEDIATE` is deferred too. [`Database::round_trips`] counts the round trips the
//! same way on both drivers (a local file runs everything at once, but counts as Turso would),
//! so the tests can pin how many each operation needs.

pub mod chats;
pub mod groups;
pub mod items;
pub mod migrations;
pub mod notes;
pub mod projects;
pub mod prs;
pub mod remote;
pub mod repo_checks;
pub mod search;
pub mod settings;
pub mod transfer;

use std::cell::Cell;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::types::{ToSqlOutput, ValueRef};

use crate::config::is_remote_url;
use crate::error::Result;
use remote::RemoteConnection;

/// A SQL value (the same five types on both drivers).
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Value::Integer(v)
    }
}
impl From<i32> for Value {
    fn from(v: i32) -> Self {
        Value::Integer(v.into())
    }
}
impl From<usize> for Value {
    fn from(v: usize) -> Self {
        Value::Integer(v as i64)
    }
}
impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Integer(v.into())
    }
}
impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Value::Real(v)
    }
}
impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::Text(v.to_string())
    }
}
impl From<String> for Value {
    fn from(v: String) -> Self {
        Value::Text(v)
    }
}
impl From<&String> for Value {
    fn from(v: &String) -> Self {
        Value::Text(v.clone())
    }
}
impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(v: Option<T>) -> Self {
        v.map_or(Value::Null, Into::into)
    }
}

impl rusqlite::ToSql for Value {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::Borrowed(match self {
            Value::Null => ValueRef::Null,
            Value::Integer(i) => ValueRef::Integer(*i),
            Value::Real(f) => ValueRef::Real(*f),
            Value::Text(s) => ValueRef::Text(s.as_bytes()),
            Value::Blob(b) => ValueRef::Blob(b),
        }))
    }
}

impl From<ValueRef<'_>> for Value {
    fn from(v: ValueRef<'_>) -> Self {
        match v {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(i) => Value::Integer(i),
            ValueRef::Real(f) => Value::Real(f),
            ValueRef::Text(t) => Value::Text(String::from_utf8_lossy(t).into_owned()),
            ValueRef::Blob(b) => Value::Blob(b.to_vec()),
        }
    }
}

/// `params![a, b, c]` → `&[Value]`.
#[macro_export]
macro_rules! params {
    () => { &[] as &[$crate::db::Value] };
    ($($v:expr),+ $(,)?) => { &[$($crate::db::Value::from($v)),+] as &[$crate::db::Value] };
}

/// Conversion of a column value into a Rust type.
pub trait FromValue: Sized {
    fn from_value(v: &Value) -> Option<Self>;
}

impl FromValue for i64 {
    fn from_value(v: &Value) -> Option<Self> {
        match v {
            Value::Integer(i) => Some(*i),
            Value::Real(f) => Some(*f as i64),
            Value::Text(s) => s.parse().ok(),
            _ => None,
        }
    }
}
impl FromValue for bool {
    fn from_value(v: &Value) -> Option<Self> {
        i64::from_value(v).map(|i| i != 0)
    }
}
impl FromValue for String {
    fn from_value(v: &Value) -> Option<Self> {
        match v {
            Value::Text(s) => Some(s.clone()),
            Value::Integer(i) => Some(i.to_string()),
            Value::Real(f) => Some(f.to_string()),
            _ => None,
        }
    }
}
impl FromValue for Value {
    fn from_value(v: &Value) -> Option<Self> {
        Some(v.clone())
    }
}
impl<T: FromValue> FromValue for Option<T> {
    fn from_value(v: &Value) -> Option<Self> {
        match v {
            Value::Null => Some(None),
            other => T::from_value(other).map(Some),
        }
    }
}

/// A row with access by column name or by position.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    columns: Arc<Vec<String>>,
    values: Vec<Value>,
}

impl Row {
    pub fn new(columns: Arc<Vec<String>>, values: Vec<Value>) -> Self {
        Row { columns, values }
    }

    pub fn columns(&self) -> &[String] {
        &self.columns
    }

    pub fn values(&self) -> &[Value] {
        &self.values
    }

    pub fn into_values(self) -> Vec<Value> {
        self.values
    }

    /// Column by name. Panics on a column the query does not select (a programming error).
    pub fn get<T: FromValue>(&self, name: &str) -> T {
        let idx = self
            .columns
            .iter()
            .position(|c| c == name)
            .unwrap_or_else(|| panic!("coluna inexistente na consulta: {name}"));
        self.at(idx)
    }

    /// Column by position.
    pub fn at<T: FromValue>(&self, idx: usize) -> T {
        let v = &self.values[idx];
        T::from_value(v).unwrap_or_else(|| {
            panic!("tipo inesperado na coluna {}: {v:?}", self.columns.get(idx).map_or("?", |s| s))
        })
    }
}

/// Result of a statement that does not return rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exec {
    pub rows_affected: u64,
    pub last_insert_rowid: i64,
}

enum Backend {
    Local(rusqlite::Connection),
    Remote(RemoteConnection),
}

/// A local SQLite file (or `:memory:`) or a Turso/libSQL URL (`libsql://...`, with a token).
pub struct Database {
    backend: Backend,
    location: String,
    depth: Cell<u32>,
    /// Nesting of `session` (deferred statements wait only inside one).
    sessions: Cell<u32>,
    round_trips: Cell<u64>,
}

impl Database {
    /// Open (and migrate) a database.
    pub fn open(location: &str, auth_token: Option<&str>) -> Result<Database> {
        let backend = if is_remote_url(location) {
            Backend::Remote(RemoteConnection::new(location, auth_token.unwrap_or(""))?)
        } else {
            if location != ":memory:" {
                if let Some(parent) = Path::new(location).parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent)?;
                    }
                }
            }
            let conn = rusqlite::Connection::open(location)?;
            conn.busy_timeout(Duration::from_millis(5000))?;
            Backend::Local(conn)
        };
        let db = Database {
            backend,
            location: location.to_string(),
            depth: Cell::new(0),
            sessions: Cell::new(0),
            round_trips: Cell::new(0),
        };
        db.execute("PRAGMA foreign_keys = ON", params![])?;
        if !db.is_remote() && location != ":memory:" {
            db.query("PRAGMA journal_mode = WAL", params![])?;
        }
        migrations::migrate(&db)?;
        Ok(db)
    }

    /// Another connection to the same database, only for reading (GIANO-15.2: the desktop
    /// app reads while a write holds the writer). No migrations (the writer did them); a
    /// local file is `query_only` (a write by mistake fails instead of skipping the writer's
    /// lock); on Turso it shares this connection's HTTP agent and waits less (15 s) for an
    /// answer. `auth_token`: the token this one was opened with.
    pub fn open_reader(&self, auth_token: Option<&str>) -> Result<Database> {
        let backend = match &self.backend {
            Backend::Remote(r) => Backend::Remote(RemoteConnection::with_agent(
                r.url(),
                auth_token.unwrap_or(""),
                r.agent(),
                Duration::from_secs(15),
            )?),
            Backend::Local(_) => {
                if self.location == ":memory:" {
                    return Err(crate::Error::Database("um banco em memória não tem leitores".into()));
                }
                let conn = rusqlite::Connection::open(&self.location)?;
                conn.busy_timeout(Duration::from_millis(5000))?;
                Backend::Local(conn)
            }
        };
        let db = Database {
            backend,
            location: self.location.clone(),
            depth: Cell::new(0),
            sessions: Cell::new(0),
            round_trips: Cell::new(0),
        };
        if !db.is_remote() {
            db.execute("PRAGMA foreign_keys = ON", params![])?;
            db.execute("PRAGMA query_only = ON", params![])?;
        }
        Ok(db)
    }

    pub fn open_local(path: impl AsRef<Path>) -> Result<Database> {
        Database::open(&path.as_ref().to_string_lossy(), None)
    }

    /// File path or Turso URL (never the token).
    pub fn location(&self) -> &str {
        &self.location
    }

    pub fn is_remote(&self) -> bool {
        matches!(self.backend, Backend::Remote(_))
    }

    /// Round trips to the database so far (HTTP requests on Turso; on a local file, the
    /// statements that would be one on Turso). For tests and diagnostics.
    pub fn round_trips(&self) -> u64 {
        self.round_trips.get()
    }

    fn count(&self) {
        self.round_trips.set(self.round_trips.get() + 1);
    }

    /// Run a statement whose result is not needed (no `last_insert_rowid`/`rows_affected`).
    /// On Turso, inside a session (a transaction), it waits and goes with the next statement
    /// or the `COMMIT`, in the same round trip; an error shows up there and the transaction
    /// rolls back. On a local file it runs now.
    pub fn execute_deferred(&self, sql: &str, params: &[Value]) -> Result<()> {
        if self.sessions.get() == 0 {
            self.execute(sql, params)?;
            return Ok(());
        }
        match &self.backend {
            Backend::Local(_) => {
                self.run_local(sql, params)?;
            }
            Backend::Remote(r) => r.defer(sql, params)?,
        }
        Ok(())
    }

    pub fn execute(&self, sql: &str, params: &[Value]) -> Result<Exec> {
        self.count();
        match &self.backend {
            Backend::Local(_) => self.run_local(sql, params),
            Backend::Remote(r) => {
                let res = r.execute(sql, params)?;
                Ok(Exec {
                    rows_affected: res.affected_row_count,
                    last_insert_rowid: res.last_insert_rowid.unwrap_or(0),
                })
            }
        }
    }

    fn run_local(&self, sql: &str, params: &[Value]) -> Result<Exec> {
        match &self.backend {
            Backend::Local(conn) => {
                let mut stmt = conn.prepare_cached(sql)?;
                // query() instead of execute(): PRAGMAs may return a row.
                let mut rows = stmt.query(rusqlite::params_from_iter(params.iter()))?;
                while rows.next()?.is_some() {}
                Ok(Exec { rows_affected: conn.changes(), last_insert_rowid: conn.last_insert_rowid() })
            }
            Backend::Remote(_) => unreachable!("run_local on Turso"),
        }
    }

    pub fn query(&self, sql: &str, params: &[Value]) -> Result<Vec<Row>> {
        self.count();
        match &self.backend {
            Backend::Local(conn) => {
                let mut stmt = conn.prepare_cached(sql)?;
                let columns: Arc<Vec<String>> =
                    Arc::new(stmt.column_names().iter().map(|c| c.to_string()).collect());
                let n = columns.len();
                let mut rows = stmt.query(rusqlite::params_from_iter(params.iter()))?;
                let mut out = Vec::new();
                while let Some(row) = rows.next()? {
                    let mut values = Vec::with_capacity(n);
                    for i in 0..n {
                        values.push(Value::from(row.get_ref(i)?));
                    }
                    out.push(Row::new(columns.clone(), values));
                }
                Ok(out)
            }
            Backend::Remote(r) => {
                let res = r.execute(sql, params)?;
                let columns = Arc::new(res.columns);
                Ok(res.rows.into_iter().map(|values| Row::new(columns.clone(), values)).collect())
            }
        }
    }

    pub fn query_one(&self, sql: &str, params: &[Value]) -> Result<Option<Row>> {
        Ok(self.query(sql, params)?.into_iter().next())
    }

    /// Several statements separated by `;` (migrations).
    pub fn execute_script(&self, sql: &str) -> Result<()> {
        self.count();
        match &self.backend {
            Backend::Local(conn) => Ok(conn.execute_batch(sql)?),
            Backend::Remote(r) => r.execute_script(sql),
        }
    }

    /// Keep one connection state for the whole block. A no-op on a local file; on Turso it
    /// keeps the same Hrana stream (a transaction and `PRAGMA`s only live in their stream).
    pub fn session<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        self.sessions.set(self.sessions.get() + 1);
        let result = self.pinned(f);
        self.sessions.set(self.sessions.get() - 1);
        result
    }

    fn pinned<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        match &self.backend {
            Backend::Local(_) => f(),
            Backend::Remote(r) => {
                r.pin();
                let result = f();
                let closed = r.unpin();
                match (result, closed) {
                    (Ok(v), Ok(())) => Ok(v),
                    (Ok(_), Err(e)) => Err(e),
                    (Err(e), _) => Err(e),
                }
            }
        }
    }

    /// Run a block in a single transaction. Nested calls join the outer one.
    pub fn transaction<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        if self.depth.get() > 0 {
            self.depth.set(self.depth.get() + 1);
            let result = f();
            self.depth.set(self.depth.get() - 1);
            return result;
        }
        self.session(|| {
            // Goes with the first statement of the block (or with the COMMIT).
            self.execute_deferred("BEGIN IMMEDIATE", params![])?;
            self.depth.set(1);
            let result = f();
            self.depth.set(0);
            match result {
                Ok(v) => match self.commit() {
                    Ok(()) => Ok(v),
                    Err(e) => {
                        self.rollback();
                        Err(e)
                    }
                },
                Err(e) => {
                    self.rollback();
                    Err(e)
                }
            }
        })
    }

    pub fn in_transaction(&self) -> bool {
        self.depth.get() > 0
    }

    /// `COMMIT`, with the deferred statements still waiting (one round trip).
    fn commit(&self) -> Result<()> {
        self.count();
        match &self.backend {
            Backend::Local(_) => self.run_local("COMMIT", params![]).map(|_| ()),
            Backend::Remote(r) => r.commit(),
        }
    }

    fn rollback(&self) {
        // Never hide the original error (e.g. the network dropped and ROLLBACK fails too).
        let _ = match &self.backend {
            Backend::Local(_) => self.run_local("ROLLBACK", params![]).map(|_| ()),
            Backend::Remote(r) => r.rollback(),
        };
    }
}

#[cfg(test)]
mod tests {
    //! The deferred statements against a fake Hrana server (no network): what goes in each
    //! request, and that an error in the middle of the queue never commits.

    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use serde_json::{json, Value as Json};

    use super::*;

    /// A server answering every pipeline; a statement containing `FAIL` fails, and the batch
    /// steps after it are skipped (as Hrana does with `condition: ok`). Returns the URL and
    /// the request bodies received.
    fn fake_server() -> (String, Arc<Mutex<Vec<Json>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body: Json = serde_json::from_slice(&body).unwrap();
                let out = answer(&body);
                log.lock().unwrap().push(body);
                let text = out.to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                );
            }
        });
        (url, seen)
    }

    fn stmt_result(sql: &str) -> Result<Json, Json> {
        if sql.contains("FAIL") {
            Err(json!({"message": "UNIQUE constraint failed: x", "code": "SQLITE_CONSTRAINT"}))
        } else {
            Ok(json!({"cols": [], "rows": [], "affected_row_count": 1, "last_insert_rowid": null}))
        }
    }

    fn answer(body: &Json) -> Json {
        let results: Vec<Json> = body["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| match r["type"].as_str().unwrap() {
                "execute" => match stmt_result(r["stmt"]["sql"].as_str().unwrap()) {
                    Ok(res) => json!({"type": "ok", "response": {"type": "execute", "result": res}}),
                    Err(e) => json!({"type": "error", "error": e}),
                },
                "batch" => {
                    let (mut results, mut errors, mut failed) = (Vec::new(), Vec::new(), false);
                    for step in r["batch"]["steps"].as_array().unwrap() {
                        if failed {
                            results.push(Json::Null);
                            errors.push(Json::Null);
                            continue;
                        }
                        match stmt_result(step["stmt"]["sql"].as_str().unwrap()) {
                            Ok(res) => {
                                results.push(res);
                                errors.push(Json::Null);
                            }
                            Err(e) => {
                                failed = true;
                                results.push(Json::Null);
                                errors.push(e);
                            }
                        }
                    }
                    json!({"type": "ok", "response": {"type": "batch",
                        "result": {"step_results": results, "step_errors": errors}}})
                }
                other => json!({"type": "ok", "response": {"type": other}}),
            })
            .collect();
        json!({"baton": "b1", "base_url": null, "results": results})
    }

    fn remote(url: &str) -> Database {
        Database {
            backend: Backend::Remote(RemoteConnection::new(url, "token").unwrap()),
            location: url.to_string(),
            depth: Cell::new(0),
            sessions: Cell::new(0),
            round_trips: Cell::new(0),
        }
    }

    /// The SQL of each step of a request (`execute` = one step), `close` as "close".
    fn sqls(request: &Json) -> Vec<String> {
        let mut out = Vec::new();
        for r in request["requests"].as_array().unwrap() {
            match r["type"].as_str().unwrap() {
                "execute" => out.push(r["stmt"]["sql"].as_str().unwrap().to_string()),
                "batch" => {
                    for (i, step) in r["batch"]["steps"].as_array().unwrap().iter().enumerate() {
                        // Every step after the first runs only if the previous one succeeded.
                        if i > 0 {
                            assert_eq!(step["condition"], json!({"type": "ok", "step": i - 1}));
                        }
                        out.push(step["stmt"]["sql"].as_str().unwrap().to_string());
                    }
                }
                other => out.push(other.to_string()),
            }
        }
        out
    }

    #[test]
    fn deferred_statements_go_with_the_next_one_and_the_commit() {
        let (url, seen) = fake_server();
        let db = remote(&url);
        db.transaction(|| {
            db.execute_deferred("INSERT a", params![])?;
            db.query("SELECT x", params![])?;
            db.execute_deferred("INSERT b", params![1])?;
            db.execute_deferred("INSERT c", params![])?;
            Ok(())
        })
        .unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(db.round_trips(), 2);
        assert_eq!(
            sqls(&seen[0]),
            ["PRAGMA foreign_keys = ON", "BEGIN IMMEDIATE", "INSERT a", "SELECT x"]
        );
        assert_eq!(seen[1]["baton"], "b1");
        assert_eq!(sqls(&seen[1]), ["INSERT b", "INSERT c", "COMMIT", "close"]);
    }

    #[test]
    fn an_error_in_the_queue_never_commits() {
        let (url, seen) = fake_server();
        let db = remote(&url);
        let result = db.transaction(|| {
            db.execute_deferred("INSERT FAIL", params![])?;
            db.execute_deferred("INSERT after", params![])?;
            Ok(())
        });
        assert!(matches!(result, Err(crate::Error::Integrity(_))), "{result:?}");
        let seen = seen.lock().unwrap();
        // One request: the COMMIT step is skipped (its condition fails) and the stream is
        // closed in the same request, which rolls the transaction back on the server.
        assert_eq!(seen.len(), 1);
        assert_eq!(
            sqls(&seen[0]),
            ["PRAGMA foreign_keys = ON", "BEGIN IMMEDIATE", "INSERT FAIL", "INSERT after", "COMMIT", "close"]
        );
    }

    #[test]
    fn an_error_in_the_middle_rolls_back() {
        let (url, seen) = fake_server();
        let db = remote(&url);
        let result = db.transaction(|| {
            db.execute_deferred("INSERT a", params![])?;
            db.query("SELECT FAIL", params![])?;
            db.execute_deferred("INSERT never", params![])?;
            Ok(())
        });
        assert!(result.is_err());
        {
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 2);
            assert_eq!(sqls(&seen[0]), ["PRAGMA foreign_keys = ON", "BEGIN IMMEDIATE", "INSERT a", "SELECT FAIL"]);
            assert_eq!(sqls(&seen[1]), ["ROLLBACK", "close"]);
        }
        // Nothing queued is left for the next transaction.
        db.transaction(|| db.execute_deferred("INSERT next", params![])).unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(
            sqls(&seen[2]),
            ["PRAGMA foreign_keys = ON", "BEGIN IMMEDIATE", "INSERT next", "COMMIT", "close"]
        );
    }

    /// Against a real Turso, read-only (`GIANO_TEST_TURSO_URL` / `GIANO_TEST_TURSO_TOKEN`):
    /// `cargo test -p giano-core --lib real_turso -- --ignored`.
    #[test]
    #[ignore]
    fn real_turso_batches() {
        let url = std::env::var("GIANO_TEST_TURSO_URL").expect("GIANO_TEST_TURSO_URL");
        let token = std::env::var("GIANO_TEST_TURSO_TOKEN").expect("GIANO_TEST_TURSO_TOKEN");
        let db = Database {
            backend: Backend::Remote(RemoteConnection::new(&url, &token).unwrap()),
            location: url.clone(),
            depth: Cell::new(0),
            sessions: Cell::new(0),
            round_trips: Cell::new(0),
        };
        let start = std::time::Instant::now();
        let x: i64 = db
            .transaction(|| {
                db.execute_deferred("SELECT 1", params![])?;
                let r = db.query_one("SELECT ? + 1 AS x", params![41])?.unwrap();
                db.execute_deferred("SELECT 2", params![])?;
                Ok(r.get("x"))
            })
            .unwrap();
        assert_eq!(x, 42);
        assert_eq!(db.round_trips(), 2);
        eprintln!("transaction: 2 round trips in {:?}", start.elapsed());
        let err = db
            .transaction(|| {
                db.execute_deferred("SELECT * FROM no_such_table_giano", params![])?;
                db.query("SELECT 3", params![])
            })
            .unwrap_err();
        assert!(err.to_string().contains("no_such_table_giano"), "{err}");
        // The connection is fine afterwards.
        let r = db.query_one("SELECT 7 AS y", params![]).unwrap().unwrap();
        assert_eq!(r.get::<i64>("y"), 7);
    }

    #[test]
    fn deferred_outside_a_transaction_runs_now() {
        let (url, seen) = fake_server();
        let db = remote(&url);
        db.execute_deferred("INSERT a", params![]).unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(sqls(&seen[0]), ["PRAGMA foreign_keys = ON", "INSERT a", "close"]);
    }
}
