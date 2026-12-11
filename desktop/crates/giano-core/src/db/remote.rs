//! Turso (libSQL) over the Hrana HTTP protocol (`POST /v2/pipeline`), synchronous.
//!
//! Each request carries a list of statements; the server answers with one result per
//! statement and a `baton` that continues the same *stream* (a server-side connection).
//! Outside a session every call opens a stream and closes it in the same round trip; inside
//! [`RemoteConnection::pin`] / [`RemoteConnection::unpin`] (a transaction, the migrations)
//! the baton is kept, so `BEGIN ... COMMIT` and `PRAGMA`s run on one connection.
//!
//! Every new stream starts with `PRAGMA foreign_keys = ON` in the same round trip (SQLite
//! keeps that setting per connection).
//!
//! Inside a session, statements whose result is not used (`BEGIN`, closing a version, tags,
//! search index, revision lines) can be *deferred* ([`RemoteConnection::defer`]): they wait
//! in a queue and go in the next request, as one Hrana `batch` where every step runs only if
//! the previous one succeeded. The first error of the batch is returned like the error of a
//! plain statement, and the steps after it do not run. `commit` sends the queue, `COMMIT`
//! and the `close` of the stream in one round trip.
//!
//! Network and access failures become [`Error::Unavailable`] with a pt-BR message, so the UI
//! shows them like any refused operation.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use base64::Engine;
use serde_json::{json, Value as Json};

use super::Value;
use crate::error::{Error, Result};

pub struct StmtResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    pub affected_row_count: u64,
    pub last_insert_rowid: Option<i64>,
}

pub struct RemoteConnection {
    agent: ureq::Agent,
    /// Limit of each request (a reader gives up sooner than a writer).
    timeout: Duration,
    url: String,
    token: String,
    baton: RefCell<Option<String>>,
    /// The server may ask to continue a stream on another URL.
    stream_url: RefCell<Option<String>>,
    pinned: Cell<u32>,
    /// Deferred statements (Hrana `stmt` objects), sent before the next one.
    pending: RefCell<Vec<Json>>,
    /// HTTP requests made (what costs time on Turso); read by the tests.
    requests: Cell<u64>,
}

/// `libsql://db-org.turso.io` → `https://db-org.turso.io`.
pub fn http_url(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    let lower = url.to_lowercase();
    for (scheme, http) in [("libsql://", "https://"), ("wss://", "https://"), ("ws://", "http://")] {
        if lower.starts_with(scheme) {
            return format!("{http}{}", &url[scheme.len()..]);
        }
    }
    url.to_string()
}

impl RemoteConnection {
    pub fn new(url: &str, token: &str) -> Result<RemoteConnection> {
        let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).build();
        RemoteConnection::with_agent(url, token, agent, Duration::from_secs(60))
    }

    /// Another connection to the same server sharing `agent` (its TLS connections: opening
    /// one costs ~300 ms), with its own stream state.
    pub fn with_agent(url: &str, token: &str, agent: ureq::Agent, timeout: Duration) -> Result<RemoteConnection> {
        Ok(RemoteConnection {
            agent,
            timeout,
            url: http_url(url),
            token: token.trim().to_string(),
            baton: RefCell::new(None),
            stream_url: RefCell::new(None),
            pinned: Cell::new(0),
            pending: RefCell::new(Vec::new()),
            requests: Cell::new(0),
        })
    }

    pub fn agent(&self) -> ureq::Agent {
        self.agent.clone()
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// HTTP requests made so far.
    pub fn requests(&self) -> u64 {
        self.requests.get()
    }

    pub fn pin(&self) {
        self.pinned.set(self.pinned.get() + 1);
    }

    /// End a session; the outermost one closes the stream.
    pub fn unpin(&self) -> Result<()> {
        let n = self.pinned.get().saturating_sub(1);
        self.pinned.set(n);
        if n == 0 && !self.pending.borrow().is_empty() {
            // Deferred statements of a session without a transaction: send them now.
            let result = self.send(None, true);
            self.reset_stream();
            return result.map(|_| ());
        }
        if n == 0 && self.baton.borrow().is_some() {
            let result = self.pipeline(vec![json!({"type": "close"})], false);
            self.reset_stream();
            result?;
        }
        Ok(())
    }

    /// Queue a statement whose result is not needed. Outside a session it runs now (a
    /// request of its own would be needed anyway).
    pub fn defer(&self, sql: &str, params: &[Value]) -> Result<()> {
        if self.pinned.get() == 0 {
            return self.execute(sql, params).map(|_| ());
        }
        self.pending.borrow_mut().push(stmt(sql, params));
        Ok(())
    }

    /// Send the deferred statements and `COMMIT` in one request; the outermost session also
    /// closes the stream in it (a failed step leaves the transaction open on the server until
    /// the stream closes, which rolls it back).
    pub fn commit(&self) -> Result<()> {
        let close = self.pinned.get() <= 1;
        let result = self.send(Some(stmt("COMMIT", &[])), close);
        if close {
            self.reset_stream();
        }
        result.map(|_| ())
    }

    /// Undo a transaction: drop what was not sent yet and, if something was (there is a
    /// stream), roll it back.
    pub fn rollback(&self) -> Result<()> {
        self.pending.borrow_mut().clear();
        if self.baton.borrow().is_none() {
            return Ok(());
        }
        let close = self.pinned.get() <= 1;
        let result = self.send(Some(stmt("ROLLBACK", &[])), close);
        if close {
            self.reset_stream();
        }
        result.map(|_| ())
    }

    fn reset_stream(&self) {
        *self.baton.borrow_mut() = None;
        *self.stream_url.borrow_mut() = None;
    }

    pub fn execute(&self, sql: &str, params: &[Value]) -> Result<StmtResult> {
        let close = self.pinned.get() == 0;
        let result = self.send(Some(stmt(sql, params)), close)?;
        decode_stmt(&result.expect("a statement was sent"))
    }

    pub fn execute_script(&self, sql: &str) -> Result<()> {
        self.flush()?;
        let mut results = self.request(json!({"type": "sequence", "sql": sql}))?;
        check(results.remove(0)).map(|_| ())
    }

    /// Send the deferred statements (if any) on the current stream.
    fn flush(&self) -> Result<()> {
        if self.pending.borrow().is_empty() {
            return Ok(());
        }
        self.send(None, self.pinned.get() == 0).map(|_| ())
    }

    /// One request with the deferred statements and `last` (if any): a plain `execute` when
    /// nothing is queued, else one `batch` where each step needs the previous one to succeed.
    /// Returns the result (`StmtResult` JSON) of `last`.
    fn send(&self, last: Option<Json>, close: bool) -> Result<Option<Json>> {
        let mut steps: Vec<Json> = std::mem::take(&mut *self.pending.borrow_mut());
        let has_last = last.is_some();
        steps.extend(last);
        if steps.is_empty() {
            return Ok(None);
        }
        if steps.len() == 1 {
            let req = json!({"type": "execute", "stmt": steps.remove(0)});
            let mut results = self.request_with(req, close)?;
            let response = check(results.remove(0))?;
            return Ok(Some(response["result"].clone()));
        }
        let n = steps.len();
        let steps: Vec<Json> = steps
            .into_iter()
            .enumerate()
            .map(|(i, s)| {
                if i == 0 {
                    json!({"stmt": s})
                } else {
                    json!({"stmt": s, "condition": {"type": "ok", "step": i - 1}})
                }
            })
            .collect();
        let mut results = self.request_with(json!({"type": "batch", "batch": {"steps": steps}}), close)?;
        let response = check(results.remove(0))?;
        let result = &response["result"];
        let errors = result["step_errors"].as_array().cloned().unwrap_or_default();
        if let Some(err) = errors.iter().find(|e| !e.is_null()) {
            return Err(stmt_error(err));
        }
        let outputs = result["step_results"].as_array().cloned().unwrap_or_default();
        if outputs.len() != n || outputs.iter().any(Json::is_null) {
            return Err(Error::Database(format!("resposta inesperada do Turso: {response}")));
        }
        Ok(if has_last { outputs.last().cloned() } else { None })
    }

    /// One request on the current stream (opening/closing it as needed).
    fn request(&self, req: Json) -> Result<Vec<Json>> {
        self.request_with(req, self.pinned.get() == 0)
    }

    fn request_with(&self, req: Json, close: bool) -> Result<Vec<Json>> {
        let new_stream = self.baton.borrow().is_none();
        let mut reqs = Vec::new();
        if new_stream {
            reqs.push(json!({"type": "execute", "stmt": {"sql": "PRAGMA foreign_keys = ON"}}));
        }
        reqs.push(req);
        if close {
            reqs.push(json!({"type": "close"}));
        }
        let mut results = self.pipeline(reqs, close)?;
        if new_stream {
            results.remove(0);
        }
        results.truncate(1);
        Ok(results)
    }

    fn pipeline(&self, requests: Vec<Json>, closing: bool) -> Result<Vec<Json>> {
        self.requests.set(self.requests.get() + 1);
        let base = self.stream_url.borrow().clone().unwrap_or_else(|| self.url.clone());
        let body = json!({"baton": *self.baton.borrow(), "requests": requests});
        let response = self
            .agent
            .post(&format!("{}/v2/pipeline", base.trim_end_matches('/')))
            .timeout(self.timeout)
            .set("Authorization", &format!("Bearer {}", self.token))
            .send_json(body);
        let response = match response {
            Ok(r) => r,
            Err(e) => {
                self.pending.borrow_mut().clear();
                self.reset_stream();
                return Err(translate_http(e));
            }
        };
        let resp: Json = response.into_json().map_err(|e| {
            self.reset_stream();
            unavailable(&format!("resposta inválida do Turso: {e}"))
        })?;
        if closing {
            self.reset_stream();
        } else {
            *self.baton.borrow_mut() = resp["baton"].as_str().map(str::to_string);
            if let Some(url) = resp["base_url"].as_str() {
                *self.stream_url.borrow_mut() = Some(url.to_string());
            }
        }
        match resp.get("results").and_then(Json::as_array) {
            Some(results) => Ok(results.clone()),
            None => Err(Error::Database(format!("resposta inesperada do Turso: {resp}"))),
        }
    }
}

fn unavailable(detail: &str) -> Error {
    Error::Unavailable(format!("Sem conexão com o Turso (verifique a internet). Detalhe: {detail}"))
}

fn translate_http(e: ureq::Error) -> Error {
    match e {
        ureq::Error::Status(code, resp) => {
            let detail = format!("HTTP {code}: {}", resp.into_string().unwrap_or_default());
            if code == 401 || code == 403 {
                Error::Unavailable(format!(
                    "O Turso recusou o token (inválido ou expirado). Gere outro e configure de \
                     novo. Detalhe: {detail}"
                ))
            } else {
                Error::Unavailable(format!("O Turso recusou a conexão. Detalhe: {detail}"))
            }
        }
        ureq::Error::Transport(t) => unavailable(&t.to_string()),
    }
}

fn stmt(sql: &str, params: &[Value]) -> Json {
    json!({"sql": sql, "args": params.iter().map(encode).collect::<Vec<_>>(), "want_rows": true})
}

/// A pipeline result: `{"type": "ok", "response": ...}` or `{"type": "error", "error": ...}`.
fn check(result: Json) -> Result<Json> {
    match result["type"].as_str() {
        Some("ok") => Ok(result["response"].clone()),
        Some("error") => Err(stmt_error(&result["error"])),
        _ => Err(Error::Database(format!("resposta inesperada do Turso: {result}"))),
    }
}

/// A Hrana error (`{"message": ..., "code": ...}`).
fn stmt_error(error: &Json) -> Error {
    let message = error["message"].as_str().unwrap_or("erro desconhecido");
    let code = error["code"].as_str().unwrap_or("");
    if message.to_lowercase().contains("constraint failed") || code.contains("CONSTRAINT") {
        Error::Integrity(message.to_string())
    } else {
        Error::Database(message.to_string())
    }
}

fn decode_stmt(r: &Json) -> Result<StmtResult> {
    let columns = r["cols"]
        .as_array()
        .map(|cols| cols.iter().map(|c| c["name"].as_str().unwrap_or("").to_string()).collect())
        .unwrap_or_default();
    let rows = r["rows"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| row.as_array().map(|vs| vs.iter().map(decode).collect()).unwrap_or_default())
                .collect()
        })
        .unwrap_or_default();
    Ok(StmtResult {
        columns,
        rows,
        affected_row_count: r["affected_row_count"].as_u64().unwrap_or(0),
        last_insert_rowid: match &r["last_insert_rowid"] {
            Json::String(s) => s.parse().ok(),
            Json::Number(n) => n.as_i64(),
            _ => None,
        },
    })
}

pub fn encode(v: &Value) -> Json {
    match v {
        Value::Null => json!({"type": "null"}),
        Value::Integer(i) => json!({"type": "integer", "value": i.to_string()}),
        Value::Real(f) => json!({"type": "float", "value": f}),
        Value::Text(s) => json!({"type": "text", "value": s}),
        Value::Blob(b) => {
            json!({"type": "blob", "base64": base64::engine::general_purpose::STANDARD.encode(b)})
        }
    }
}

pub fn decode(v: &Json) -> Value {
    match v["type"].as_str() {
        Some("integer") => match &v["value"] {
            Json::String(s) => s.parse().map(Value::Integer).unwrap_or(Value::Null),
            Json::Number(n) => n.as_i64().map(Value::Integer).unwrap_or(Value::Null),
            _ => Value::Null,
        },
        Some("float") => v["value"].as_f64().map(Value::Real).unwrap_or(Value::Null),
        Some("text") => Value::Text(v["value"].as_str().unwrap_or("").to_string()),
        Some("blob") => {
            let b64 = v["base64"].as_str().unwrap_or("");
            let engine = base64::engine::general_purpose::GeneralPurpose::new(
                &base64::alphabet::STANDARD,
                base64::engine::GeneralPurposeConfig::new()
                    .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
            );
            engine.decode(b64).map(Value::Blob).unwrap_or(Value::Null)
        }
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(http_url("libsql://db-org.turso.io"), "https://db-org.turso.io");
        assert_eq!(http_url("LIBSQL://x.io/"), "https://x.io");
        assert_eq!(http_url("https://x.io"), "https://x.io");
        assert_eq!(http_url("ws://localhost:8080"), "http://localhost:8080");
    }

    #[test]
    fn values_roundtrip() {
        for v in [
            Value::Null,
            Value::Integer(-42),
            Value::Integer(i64::MAX),
            Value::Real(1.5),
            Value::Text("ação → ✓".into()),
            Value::Blob(vec![0, 1, 2, 255]),
        ] {
            assert_eq!(decode(&encode(&v)), v);
        }
    }

    #[test]
    fn errors() {
        let err = check(json!({"type": "error", "error": {"message": "UNIQUE constraint failed: x"}}));
        assert!(matches!(err, Err(Error::Integrity(_))));
        let err = check(json!({"type": "error", "error": {"message": "no such table: x"}}));
        assert!(matches!(err, Err(Error::Database(_))));
    }
}
