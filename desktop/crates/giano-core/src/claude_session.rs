//! A chat with Claude Code in streaming mode: the process stays open while the chat is open
//! and messages go in and out as JSON lines (the protocol of the Agent SDK):
//!
//! `claude -p --input-format stream-json --output-format stream-json --verbose
//!  --include-partial-messages --permission-prompt-tool stdio ...`
//!
//! - In: `{"type":"user",...}` messages and `control_request`s (initialize, interrupt,
//!   set_permission_mode); answers (`control_response`) to the permission requests.
//! - Out: `system/init`, `stream_event` (text as it is written), `assistant` and `user`
//!   (tool results) messages, `control_request` `can_use_tool` (ask the user) and `result`
//!   (end of the turn).
//!
//! The conversation is kept by Claude Code in its session file
//! (`~/.claude/projects/<folder>/<session_id>.jsonl`); `load_transcript` reads it back. That
//! format is internal to Claude Code: only user/assistant messages and tool calls are read,
//! anything else is ignored. The protocol is isolated here (see `claude_cli` for the
//! one-shot print mode of "Atualizar e verificar").

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{json, Value as Json};

use crate::domain::Project;
use crate::error::{Error, Result};
use crate::process;

/// Characters kept of a tool input or result (the conversation shows them collapsed).
const DETAIL_CHARS: usize = 4000;
const SUMMARY_CHARS: usize = 160;
/// Entries shown of a long transcript (the most recent ones).
const MAX_ENTRIES: usize = 800;

/// Permission modes offered (Claude Code names): Auto, Perguntar, Aceitar edições, Planejar.
/// `auto` = Claude Code's auto mode (a classifier decides each action, no prompt).
pub const MODES: [&str; 4] = ["auto", "default", "acceptEdits", "plan"];
/// The mode of a new chat, of an unknown mode and after a plan is approved.
pub const DEFAULT_MODE: &str = "auto";

/// The Giano tools (MCP server `giano`) and `giano item ...` / `giano itens` run without
/// asking (the chat manages the list).
const ALLOWED_TOOLS: &str = "mcp__giano,Bash(giano *),PowerShell(giano *)";
/// Claude's questions with options (GIANO-28): asked through `can_use_tool` like a
/// permission, answered in the chat (`Decision::Answers`), shown as a `ChatEntry::Question`.
pub const ASK_TOOL: &str = "AskUserQuestion";
/// What Claude is told when the user dismisses its questions.
pub const DISMISSED: &str = "O usuário preferiu não responder: continue sem essas respostas ou pergunte no texto.";

// ---------------------------------------------------------------------------
// What the interface shows
// ---------------------------------------------------------------------------

/// One line of the conversation. Consecutive `Text`/`Tool` entries are one answer.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatEntry {
    /// What the user typed and the items cited with it (codes; their content went along in a
    /// `<giano-itens>` block, see `with_cited`). `groups`: the groups cited with `@G1`
    /// (GIANO-18.4); their items are among `cited`. `paths`: folders/files given as reference
    /// (GIANO-35).
    User { text: String, cited: Vec<String>, groups: Vec<CitedGroup>, paths: Vec<CitedPath> },
    Text { text: String },
    Tool {
        id: String,
        name: String,
        summary: String,
        /// What the call is for, in Claude's words (`description` of a shell command).
        description: String,
        input: String,
        result: Option<String>,
        is_error: bool,
        /// Asked to run in the background (`run_in_background`).
        background: bool,
        /// The background task it started (its result came at once; the task ends later).
        task: Option<BackgroundTask>,
        /// When it was called and when its result came (ms since the epoch). Only from the
        /// session file: live, the app stamps them as the events arrive.
        started_at: Option<i64>,
        ended_at: Option<i64>,
    },
    /// Something about the conversation itself ("Resposta interrompida.").
    Note { text: String },
    /// Claude asked the user (`AskUserQuestion`, GIANO-28). `answers`: one per question once
    /// answered (None = not answered yet, or dismissed: `dismissed`).
    Question { id: String, questions: Vec<Question>, answers: Option<Vec<String>>, dismissed: bool },
}

/// A model Claude Code offers (`initialize` → `models`): `value` goes to `--model` /
/// `set_model` ("default" = Claude Code's default).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelChoice {
    pub value: String,
    pub label: String,
    pub description: String,
}

/// A short name of a model id: `claude-opus-5-5` → "Opus 5.5", `claude-sonnet-4-5-20250929`
/// → "Sonnet 4.5"; anything else as it is.
pub fn model_label(model: &str) -> String {
    let Some(rest) = model.strip_prefix("claude-") else { return model.to_string() };
    let mut parts = rest.split('-');
    let Some(family) = parts.next().filter(|f| f.chars().all(|c| c.is_ascii_alphabetic()) && !f.is_empty()) else {
        return model.to_string();
    };
    let version: Vec<&str> = parts.take_while(|p| p.len() <= 2 && p.chars().all(|c| c.is_ascii_digit())).collect();
    let mut name = family[..1].to_uppercase() + &family[1..];
    if !version.is_empty() {
        name = format!("{name} {}", version.join("."));
    }
    name
}

/// One of Claude's questions: a header (a short chip), the text and its options; `multi`:
/// more than one option may be chosen. "Outro" (free text) is always possible.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Question {
    pub question: String,
    pub header: String,
    pub options: Vec<QuestionOption>,
    pub multi: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QuestionOption {
    pub label: String,
    pub description: String,
}

/// The questions of an `AskUserQuestion` input.
pub fn questions_of(input: &Json) -> Vec<Question> {
    input["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|q| Question {
            question: str_of(q, "question"),
            header: str_of(q, "header"),
            options: q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|o| QuestionOption { label: str_of(o, "label"), description: str_of(o, "description") })
                .collect(),
            multi: q["multiSelect"].as_bool().unwrap_or(false),
        })
        .collect()
}

/// The answers of a finished `AskUserQuestion` call, one per question: from the `answers` map
/// Claude Code records (`toolUseResult`), else from its result text (`"pergunta"="resposta",
/// ...`). None when the call was refused (dismissed) or nothing matches.
pub fn answers_of(questions: &[Question], recorded: Option<&Json>, result: &str, is_error: bool) -> Option<Vec<String>> {
    if is_error {
        return None;
    }
    if let Some(map) = recorded.and_then(|r| r["answers"].as_object()) {
        let answers: Vec<String> = questions.iter().map(|q| map.get(&q.question).and_then(Json::as_str).unwrap_or("").to_string()).collect();
        if answers.iter().any(|a| !a.is_empty()) {
            return Some(answers);
        }
    }
    // The text: each `"<question>"="` is followed by the answer, up to the next question's
    // `", "<question>"="` (or the last `"`).
    let mut answers = Vec::new();
    let mut found = false;
    for (i, q) in questions.iter().enumerate() {
        let key = format!("\"{}\"=\"", q.question);
        let Some(at) = result.find(&key) else {
            answers.push(String::new());
            continue;
        };
        let rest = &result[at + key.len()..];
        let end = questions[i + 1..]
            .iter()
            .find_map(|n| rest.find(&format!("\", \"{}\"=\"", n.question)))
            .or_else(|| rest.rfind('"'))
            .unwrap_or(rest.len());
        answers.push(rest[..end].to_string());
        found = true;
    }
    found.then_some(answers)
}

/// A task Claude Code runs in the background (a shell command with `run_in_background`, an
/// agent): it keeps running after the tool result and even after the answer; Claude Code
/// says when it ends (`system/task_notification` live, a `<task-notification>` message in
/// the session file).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BackgroundTask {
    pub id: String,
    /// `running`, Claude Code's end states (`completed`, `failed`, `killed`...) or `unknown`
    /// (no notice and the process is gone: see `unfinished_tasks_unknown`).
    pub status: String,
    /// Claude Code's line about it (`Background command "x" completed (exit code 0)`).
    pub summary: String,
    /// The file its output is written to, while it runs and after.
    pub output_file: Option<String>,
    pub duration_ms: Option<i64>,
    /// When the notice came (ms since the epoch; session file only).
    pub ended_at: Option<i64>,
}

impl BackgroundTask {
    pub fn running(&self) -> bool {
        self.status == "running"
    }

    /// Newer information about the same task (a notice keeps the output file it had).
    fn merge(&mut self, newer: BackgroundTask) {
        let output_file = newer.output_file.or(self.output_file.take());
        let summary = if newer.summary.is_empty() { std::mem::take(&mut self.summary) } else { newer.summary };
        *self = BackgroundTask { output_file, summary, ..newer };
    }
}

/// Claude asks to use a tool; the user allows or denies it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PermissionRequest {
    pub request_id: String,
    pub tool: String,
    pub summary: String,
    /// Claude Code's own description of the call, when it gives one.
    pub description: String,
    pub input: String,
    /// `ExitPlanMode`: the plan to approve (Markdown).
    pub plan: Option<String>,
    /// `AskUserQuestion` (GIANO-28): the questions to answer instead of allowing/denying.
    pub questions: Option<Vec<Question>>,
    /// "Sempre neste chat" is possible (Claude Code suggested a rule or a mode).
    pub can_always: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChatEvent {
    Init { session_id: String, model: String, permission_mode: String },
    /// Text of the answer as it is written (replaced by the `Text` entry when it ends).
    Delta { text: String },
    Entry { entry: ChatEntry },
    /// `task`: the call started a background task (still running). `answers`: the result of
    /// Claude's questions (a `ChatEntry::Question`), one per question.
    ToolResult { id: String, result: String, is_error: bool, task: Option<BackgroundTask>, answers: Option<Vec<String>> },
    /// A background task started or ended (`tool_id` = the call that started it). It may
    /// come after the end of the answer: the process keeps running until the task ends.
    Task { tool_id: String, task: BackgroundTask },
    Permission { request: PermissionRequest },
    /// The permission mode changed (approved plan, "Sempre" with a mode).
    Mode { mode: String },
    /// The models Claude Code offers (answer to `initialize`, GIANO-29).
    Models { models: Vec<ModelChoice> },
    /// The model in use changed (`set_model` answered with the resolved model id).
    Model { model: String },
    /// End of the turn.
    Result {
        is_error: bool,
        message: Option<String>,
        cost_usd: Option<f64>,
        input_tokens: i64,
        output_tokens: i64,
        duration_ms: i64,
        /// The answer ran `giano` or changed items with the Giano tools (reload the list).
        used_giano: bool,
        /// Revision the Giano tools opened in this answer (the app closes it).
        chat_revision: Option<i64>,
        /// Claude built the Giano and asked to restart into the new build (`reiniciar_giano`):
        /// the app offers it now that the answer ended.
        restart: Option<crate::self_update::RestartRequest>,
    },
}

// ---------------------------------------------------------------------------
// Parsing the output (pure, tested)
// ---------------------------------------------------------------------------

/// A permission request as it came (the answer needs the input and the suggestions).
#[derive(Debug, Clone)]
struct Pending {
    request: PermissionRequest,
    tool: String,
    input: Json,
    suggestions: Vec<Json>,
}

#[derive(Debug)]
enum Out {
    Event(ChatEvent),
    Permission(Pending),
    /// A control request this app does not handle: answered with an error.
    Unsupported(String),
}

#[derive(Debug, Default)]
struct Parser {
    cwd: PathBuf,
    used_giano: bool,
    /// Calls of the Giano tools waiting for their result (tool_use ids).
    giano_calls: std::collections::HashSet<String>,
    /// Revision opened by the Giano tools in this answer, not closed yet.
    chat_revision: Option<i64>,
    /// `reiniciar_giano` was called in this answer.
    restart: Option<crate::self_update::RestartRequest>,
    /// Calls asked to run in the background, waiting for their result (tool_use ids).
    background_calls: std::collections::HashSet<String>,
    /// Questions asked (`AskUserQuestion`), waiting for their answers (tool_use id -> questions).
    questions: HashMap<String, Vec<Question>>,
    /// The model of the last answer: a different one adds a "Modelo: X" note (GIANO-29).
    model: Option<String>,
}

impl Parser {
    fn new(cwd: &Path) -> Self {
        Parser { cwd: cwd.to_path_buf(), ..Default::default() }
    }

    /// A result of a Giano tool that changes items: `"revisao": N`, `"revisao_do_chat": true`;
    /// or groups/PRs (not versioned, GIANO-22): `"recarregar": true` (the app reloads the project).
    fn giano_result(&mut self, result: &str) {
        if let Some(r) = crate::self_update::RestartRequest::from_result(result) {
            self.restart = Some(r);
        }
        static RELOAD: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        if RELOAD.get_or_init(|| regex::Regex::new(r#""recarregar":\s*true"#).unwrap()).is_match(result) {
            self.used_giano = true;
        }
        static NUM: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        static OURS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        let num = NUM.get_or_init(|| regex::Regex::new(r#""revisao":\s*(\d+)"#).unwrap());
        let ours = OURS.get_or_init(|| regex::Regex::new(r#""revisao_do_chat":\s*true"#).unwrap());
        let Some(n) = num.captures(result).and_then(|c| c[1].parse::<i64>().ok()) else { return };
        self.used_giano = true;
        if ours.is_match(result) {
            self.chat_revision = Some(n);
        }
    }

    fn line(&mut self, line: &str) -> Vec<Out> {
        let Ok(msg) = serde_json::from_str::<Json>(line.trim()) else {
            return vec![];
        };
        let top_level = msg.get("parent_tool_use_id").is_none_or(Json::is_null);
        match msg.get("type").and_then(Json::as_str).unwrap_or("") {
            "system" if msg["subtype"] == "init" => {
                let model = str_of(&msg, "model");
                if self.model.is_none() && !model.is_empty() {
                    self.model = Some(model.clone());
                }
                vec![Out::Event(ChatEvent::Init {
                    session_id: str_of(&msg, "session_id"),
                    model,
                    permission_mode: str_of(&msg, "permissionMode"),
                })]
            }
            // The answer to `initialize` lists the models (GIANO-29).
            "control_response" => {
                let body = &msg["response"]["response"];
                if let Some(model) = body["model"].as_str().filter(|m| !m.is_empty()) {
                    return vec![Out::Event(ChatEvent::Model { model: model.to_string() })];
                }
                let Some(list) = body["models"].as_array() else { return vec![] };
                let models = list
                    .iter()
                    .filter_map(|m| {
                        let value = str_of(m, "value");
                        (!value.is_empty()).then(|| ModelChoice {
                            label: Some(str_of(m, "displayName")).filter(|d| !d.is_empty()).unwrap_or_else(|| value.clone()),
                            description: str_of(m, "description"),
                            value,
                        })
                    })
                    .collect();
                vec![Out::Event(ChatEvent::Models { models })]
            }
            "system" if msg["subtype"] == "task_started" && msg["is_backgrounded"] == true => {
                let tool_id = str_of(&msg, "tool_use_id");
                if tool_id.is_empty() {
                    return vec![];
                }
                let task = BackgroundTask {
                    id: str_of(&msg, "task_id"),
                    status: "running".into(),
                    summary: str_of(&msg, "description"),
                    output_file: None,
                    duration_ms: None,
                    ended_at: None,
                };
                vec![Out::Event(ChatEvent::Task { tool_id, task })]
            }
            "system" if msg["subtype"] == "task_notification" => {
                let tool_id = str_of(&msg, "tool_use_id");
                let status = str_of(&msg, "status");
                if tool_id.is_empty() || status.is_empty() {
                    return vec![];
                }
                let task = BackgroundTask {
                    id: str_of(&msg, "task_id"),
                    status,
                    summary: str_of(&msg, "summary"),
                    output_file: Some(str_of(&msg, "output_file")).filter(|f| !f.is_empty()),
                    duration_ms: msg["duration_ms"].as_i64(),
                    ended_at: None,
                };
                vec![Out::Event(ChatEvent::Task { tool_id, task })]
            }
            "stream_event" if top_level => {
                let ev = &msg["event"];
                if ev["type"] == "content_block_delta" && ev["delta"]["type"] == "text_delta" {
                    let text = ev["delta"]["text"].as_str().unwrap_or("").to_string();
                    if !text.is_empty() {
                        return vec![Out::Event(ChatEvent::Delta { text })];
                    }
                }
                vec![]
            }
            "assistant" if top_level => {
                for b in msg["message"]["content"].as_array().into_iter().flatten() {
                    if b["type"] == "tool_use" {
                        let name = b["name"].as_str().unwrap_or("");
                        self.used_giano |= runs_giano(name, b["input"]["command"].as_str().unwrap_or(""));
                        if name.starts_with(crate::mcp::TOOL_PREFIX) {
                            self.giano_calls.insert(str_of(b, "id"));
                        }
                        if b["input"]["run_in_background"] == true {
                            self.background_calls.insert(str_of(b, "id"));
                        }
                        if name == ASK_TOOL {
                            self.questions.insert(str_of(b, "id"), questions_of(&b["input"]));
                        }
                    }
                }
                let note = model_change(&mut self.model, &msg["message"]);
                note.into_iter()
                    .chain(assistant_entries(&msg["message"], &self.cwd))
                    .map(|entry| Out::Event(ChatEvent::Entry { entry }))
                    .collect()
            }
            "user" if top_level => {
                let recorded = msg.get("tool_use_result").or_else(|| msg.get("toolUseResult"));
                tool_results(&msg["message"])
                    .into_iter()
                    .map(|(id, result, is_error)| {
                        if self.giano_calls.remove(&id) {
                            self.giano_result(&result);
                        }
                        let task = if self.background_calls.remove(&id) { background_task(&result) } else { None };
                        let answers = self.questions.remove(&id).and_then(|q| answers_of(&q, recorded, &result, is_error));
                        Out::Event(ChatEvent::ToolResult { id, result, is_error, task, answers })
                    })
                    .collect()
            }
            "control_request" => {
                let request_id = str_of(&msg, "request_id");
                let req = &msg["request"];
                if req["subtype"] != "can_use_tool" {
                    return vec![Out::Unsupported(request_id)];
                }
                let tool = str_of(req, "tool_name");
                let input = req.get("input").cloned().unwrap_or(json!({}));
                let suggestions = req["permission_suggestions"].as_array().cloned().unwrap_or_default();
                let plan = (tool == "ExitPlanMode").then(|| str_of(&input, "plan")).filter(|p| !p.is_empty());
                let questions = (tool == ASK_TOOL).then(|| questions_of(&input)).filter(|q| !q.is_empty());
                vec![Out::Permission(Pending {
                    request: PermissionRequest {
                        request_id,
                        summary: tool_summary(&tool, &input, &self.cwd),
                        description: str_of(req, "description"),
                        input: detail(&pretty(&input)),
                        can_always: !suggestions.is_empty() && tool != "ExitPlanMode" && tool != ASK_TOOL,
                        plan,
                        questions,
                        tool: Some(str_of(req, "display_name")).filter(|d| !d.is_empty()).unwrap_or_else(|| tool.clone()),
                    },
                    tool,
                    input,
                    suggestions,
                })]
            }
            "result" => {
                let is_error = msg["is_error"].as_bool().unwrap_or(false) || msg["subtype"] != "success";
                let message = is_error.then(|| {
                    let text = str_of(&msg, "result");
                    let errors: Vec<String> = msg["errors"]
                        .as_array()
                        .map(|a| a.iter().filter_map(|e| e.as_str().map(String::from)).collect())
                        .unwrap_or_default();
                    if !text.trim().is_empty() {
                        text
                    } else if !errors.is_empty() {
                        errors.join("\n")
                    } else {
                        str_of(&msg, "subtype")
                    }
                });
                let usage = &msg["usage"];
                let n = |k: &str| usage[k].as_i64().unwrap_or(0);
                let used_giano = std::mem::take(&mut self.used_giano);
                let chat_revision = self.chat_revision.take();
                let restart = self.restart.take();
                vec![Out::Event(ChatEvent::Result {
                    is_error,
                    message,
                    cost_usd: msg["total_cost_usd"].as_f64(),
                    input_tokens: n("input_tokens") + n("cache_read_input_tokens") + n("cache_creation_input_tokens"),
                    output_tokens: n("output_tokens"),
                    duration_ms: msg["duration_ms"].as_i64().unwrap_or(0),
                    used_giano,
                    chat_revision,
                    restart,
                })]
            }
            _ => vec![],
        }
    }
}

fn str_of(v: &Json, key: &str) -> String {
    v.get(key).and_then(Json::as_str).unwrap_or("").to_string()
}

fn pretty(v: &Json) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut t: String = text.chars().take(max).collect();
    t.push('…');
    t
}

fn detail(text: &str) -> String {
    truncate(text, DETAIL_CHARS)
}

/// The text/tool entries of an assistant message (thinking is not shown).
fn assistant_entries(message: &Json, cwd: &Path) -> Vec<ChatEntry> {
    let Some(blocks) = message["content"].as_array() else {
        return match message["content"].as_str() {
            Some(t) if !t.trim().is_empty() => vec![ChatEntry::Text { text: t.to_string() }],
            _ => vec![],
        };
    };
    blocks
        .iter()
        .filter_map(|b| match b["type"].as_str()? {
            "text" => {
                let text = b["text"].as_str().unwrap_or("");
                (!text.trim().is_empty()).then(|| ChatEntry::Text { text: text.to_string() })
            }
            "tool_use" => {
                let name = str_of(b, "name");
                let input = b.get("input").cloned().unwrap_or(json!({}));
                if name == ASK_TOOL {
                    return Some(ChatEntry::Question { id: str_of(b, "id"), questions: questions_of(&input), answers: None, dismissed: false });
                }
                Some(ChatEntry::Tool {
                    id: str_of(b, "id"),
                    summary: tool_summary(&name, &input, cwd),
                    description: truncate(str_of(&input, "description").trim(), SUMMARY_CHARS),
                    input: detail(&pretty(&input)),
                    name,
                    result: None,
                    is_error: false,
                    background: input["run_in_background"] == true,
                    task: None,
                    started_at: None,
                    ended_at: None,
                })
            }
            _ => None,
        })
        .collect()
}

/// A "Modelo: X" note when an answer comes from another model than the one before (GIANO-29;
/// the first model of the conversation gives none). `last` follows the answers.
fn model_change(last: &mut Option<String>, message: &Json) -> Option<ChatEntry> {
    let model = str_of(message, "model");
    // Claude Code's own messages (errors, interruptions) say "<synthetic>".
    if model.is_empty() || model.starts_with('<') {
        return None;
    }
    let changed = last.as_ref().is_some_and(|m| *m != model);
    *last = Some(model.clone());
    changed.then(|| ChatEntry::Note { text: format!("Modelo: {}", model_label(&model)) })
}

/// `(tool_use_id, text, is_error)` of the tool results in a user message.
fn tool_results(message: &Json) -> Vec<(String, String, bool)> {
    let Some(blocks) = message["content"].as_array() else {
        return vec![];
    };
    blocks
        .iter()
        .filter(|b| b["type"] == "tool_result")
        .map(|b| {
            let text = match &b["content"] {
                Json::String(s) => s.clone(),
                Json::Array(parts) => parts
                    .iter()
                    .filter_map(|p| match p["type"].as_str() {
                        Some("text") => p["text"].as_str().map(String::from),
                        Some("image") => Some("[imagem]".to_string()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => String::new(),
            };
            (str_of(b, "tool_use_id"), detail(&text), b["is_error"].as_bool().unwrap_or(false))
        })
        .collect()
}

/// The background task a tool result says it started ("Command running in background with
/// ID: x. Output is being written to: y.output.").
fn background_task(result: &str) -> Option<BackgroundTask> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r"running in background with ID: ([A-Za-z0-9_-]+)(?:\.\s*Output is being written to: (.+?\.output))?").unwrap()
    });
    let c = re.captures(result)?;
    Some(BackgroundTask {
        id: c[1].to_string(),
        status: "running".into(),
        summary: String::new(),
        output_file: c.get(2).map(|m| m.as_str().trim().to_string()),
        duration_ms: None,
        ended_at: None,
    })
}

/// A `<task-notification>` message of the session file: the call that started the task and
/// how it ended.
fn task_notification(text: &str) -> Option<(String, BackgroundTask)> {
    if !text.trim_start().starts_with("<task-notification>") {
        return None;
    }
    let tag = |name: &str| -> Option<String> {
        let open = format!("<{name}>");
        let start = text.find(&open)? + open.len();
        let end = text[start..].find(&format!("</{name}>"))? + start;
        Some(text[start..end].trim().to_string())
    };
    let tool_id = tag("tool-use-id").filter(|t| !t.is_empty())?;
    Some((
        tool_id,
        BackgroundTask {
            id: tag("task-id").unwrap_or_default(),
            status: tag("status").filter(|s| !s.is_empty()).unwrap_or_else(|| "completed".into()),
            summary: tag("summary").unwrap_or_default(),
            output_file: tag("output-file").filter(|f| !f.is_empty()),
            duration_ms: None,
            ended_at: None,
        },
    ))
}

/// A session file without a running process: a task still "running" never sent its notice
/// (the process ended first), so its end is unknown.
pub fn unfinished_tasks_unknown(entries: &mut [ChatEntry]) {
    for e in entries {
        if let ChatEntry::Tool { task: Some(t), .. } = e {
            if t.running() {
                t.status = "unknown".into();
            }
        }
    }
}

/// Bytes shown of the end of a background task's output.
const TASK_OUTPUT_BYTES: u64 = 16 << 10;

/// The end of the output of a background task: only Claude Code's task files
/// (`...\tasks\<id>.output`), never another file. None: the file is gone.
pub fn task_output(path: &Path) -> Result<Option<String>> {
    use std::io::{Seek, SeekFrom};
    let is_task = path.extension().is_some_and(|e| e == "output")
        && path.parent().and_then(Path::file_name).is_some_and(|d| d == "tasks");
    if !is_task {
        return Err(Error::validation("Não é um arquivo de saída de tarefa do Claude Code."));
    }
    let mut file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let size = file.metadata()?.len();
    let start = size.saturating_sub(TASK_OUTPUT_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf);
    // Cut at a line: the first one may be partial.
    let text = match (start > 0, text.find('\n')) {
        (true, Some(i)) => format!("…\n{}", &text[i + 1..]),
        _ => text.into_owned(),
    };
    Ok(Some(text))
}

/// `"2026-12-09T15:14:22.590Z"` → ms since the epoch.
fn timestamp_ms(msg: &Json) -> Option<i64> {
    let t = msg["timestamp"].as_str()?;
    chrono::DateTime::parse_from_rfc3339(t).ok().map(|d| d.timestamp_millis())
}

/// The text the user wrote in a user message (None = not something the user typed).
fn user_text(message: &Json) -> Option<String> {
    let text = match &message["content"] {
        Json::String(s) => s.clone(),
        Json::Array(parts) => parts
            .iter()
            .filter(|p| p["type"] == "text")
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return None,
    };
    let trimmed = text.trim();
    // Commands, their output and reminders are written by Claude Code, not typed (a message
    // with only cited items starts with their block).
    (!trimmed.is_empty() && (!trimmed.starts_with('<') || trimmed.starts_with(CITED_OPEN))).then_some(text)
}

// ---------------------------------------------------------------------------
// Items cited in a message
// ---------------------------------------------------------------------------

const CITED_OPEN: &str = "<giano-itens>";
const CITED_CLOSE: &str = "</giano-itens>";

/// A group cited with `@G1` (GIANO-18.4): its code, name and the codes of the items that went
/// along (in the group's order).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CitedGroup {
    pub code: String,
    pub name: String,
    pub items: Vec<String>,
}

/// The message sent to Claude: what the user typed and, at the end, the current content of
/// the items cited (`(code, Markdown)`), so Claude does not need to look them up.
pub fn with_cited(text: &str, items: &[(String, String)]) -> String {
    with_cited_groups(text, &[], items)
}

/// A folder or file given as reference in a message (GIANO-35): Claude reads it before acting.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CitedPath {
    pub path: String,
    pub folder: bool,
}

impl CitedPath {
    /// The path as chosen by the user, checked on disk (it must exist; folder or file).
    pub fn of(path: &str) -> Result<CitedPath, String> {
        let path = path.trim();
        match std::fs::metadata(path) {
            Ok(meta) if !path.is_empty() => Ok(CitedPath { path: path.to_string(), folder: meta.is_dir() }),
            _ => Err(format!("Não encontrei a pasta ou o arquivo: {path}")),
        }
    }
}

/// `with_cited` with the groups cited: one `<grupo>` line each (code, name, its items' codes)
/// before the items, so Claude knows they go together and the chip comes back.
pub fn with_cited_groups(text: &str, groups: &[CitedGroup], items: &[(String, String)]) -> String {
    with_cited_all(text, groups, items, &[])
}

/// `with_cited_groups` with folders/files as reference (GIANO-35): one `<caminho>` line each,
/// after the items, asking Claude to read them before acting.
pub fn with_cited_all(text: &str, groups: &[CitedGroup], items: &[(String, String)], paths: &[CitedPath]) -> String {
    let text = text.trim();
    if items.is_empty() && groups.is_empty() && paths.is_empty() {
        return text.to_string();
    }
    let mut out = String::new();
    if !text.is_empty() {
        out.push_str(text);
        out.push_str("\n\n");
    }
    out.push_str(CITED_OPEN);
    out.push('\n');
    if !items.is_empty() || !groups.is_empty() {
        out.push_str("Itens do Giano citados nesta mensagem (conteúdo atual na lista do projeto):\n");
    }
    write_groups_and_items(&mut out, groups, items);
    if !paths.is_empty() {
        if !items.is_empty() || !groups.is_empty() {
            out.push('\n');
        }
        out.push_str("Pastas e arquivos indicados como referência nesta mensagem (leia-os antes de agir):\n\n");
        for p in paths {
            let kind = if p.folder { "pasta" } else { "arquivo" };
            out.push_str(&format!("<caminho tipo=\"{kind}\">{}</caminho>\n", escape_path(&p.path)));
        }
    }
    out.push_str(CITED_CLOSE);
    out
}

fn write_groups_and_items(out: &mut String, groups: &[CitedGroup], items: &[(String, String)]) {
    if !groups.is_empty() {
        out.push('\n');
        for g in groups {
            out.push_str(&format!(
                "<grupo codigo=\"{}\" itens=\"{}\">{}</grupo>\n",
                g.code,
                g.items.join(" "),
                escape(&g.name)
            ));
        }
    }
    for (code, markdown) in items {
        out.push_str(&format!("\n<item codigo=\"{code}\">\n{}\n</item>\n", markdown.trim()));
    }
}

/// A path inside the block: kept as is (spaces included), only the markup escaped.
fn escape_path(path: &str) -> String {
    path.replace(['\r', '\n'], " ").replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// A group's name inside the block: one line, no markup.
fn escape(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn unescape(name: &str) -> String {
    name.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

/// The other way: what the user typed and the codes of the items cited (shown as chips).
pub fn split_cited(message: &str) -> (String, Vec<String>) {
    let (text, cited, _) = split_cited_groups(message);
    (text, cited)
}

/// `split_cited` plus the groups cited.
pub fn split_cited_groups(message: &str) -> (String, Vec<String>, Vec<CitedGroup>) {
    let m = split_cited_all(message);
    (m.text, m.cited, m.groups)
}

/// A user message split back: what was typed and everything cited with it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CitedMessage {
    pub text: String,
    pub cited: Vec<String>,
    pub groups: Vec<CitedGroup>,
    pub paths: Vec<CitedPath>,
}

/// `split_cited_groups` plus the folders/files given as reference (GIANO-35).
pub fn split_cited_all(message: &str) -> CitedMessage {
    let plain = || CitedMessage { text: message.to_string(), ..Default::default() };
    let Some(start) = message.rfind(CITED_OPEN) else { return plain() };
    let block = &message[start..];
    if !block.trim_end().ends_with(CITED_CLOSE) {
        return plain();
    }
    static PATH: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let path = PATH.get_or_init(|| regex::Regex::new(r#"(?m)^<caminho tipo="(pasta|arquivo)">(.*)</caminho>$"#).unwrap());
    let paths = path
        .captures_iter(block)
        .map(|c| CitedPath { path: unescape(&c[2]), folder: &c[1] == "pasta" })
        .collect();
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r#"(?m)^<item codigo="([^"]+)">$"#).unwrap());
    static GROUP: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let group = GROUP.get_or_init(|| regex::Regex::new(r#"(?m)^<grupo codigo="([^"]+)" itens="([^"]*)">(.*)</grupo>$"#).unwrap());
    let cited = re.captures_iter(block).map(|c| c[1].to_string()).collect();
    let groups = group
        .captures_iter(block)
        .map(|c| CitedGroup {
            code: c[1].to_string(),
            name: unescape(&c[3]),
            items: c[2].split_whitespace().map(String::from).collect(),
        })
        .collect();
    CitedMessage { text: message[..start].trim_end().to_string(), cited, groups, paths }
}

/// A shell command that runs `giano` (`giano item novo ...`, `cd x && giano itens`).
fn runs_giano(tool: &str, command: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"(?m)(^|[\s;&|(])giano(\.exe)?(\s|$)").unwrap());
    (tool == "Bash" || tool == "PowerShell") && re.is_match(command)
}

/// One line about a tool call: the command, the file, the pattern...
pub fn tool_summary(name: &str, input: &Json, cwd: &Path) -> String {
    let s = |k: &str| input.get(k).and_then(Json::as_str).map(str::trim).filter(|v| !v.is_empty());
    let text = match name {
        "Bash" | "PowerShell" => s("command").map(String::from),
        "Read" | "Write" | "Edit" | "MultiEdit" => s("file_path").map(|p| relative(p, cwd)),
        "NotebookEdit" => s("notebook_path").map(|p| relative(p, cwd)),
        "Grep" => s("pattern").map(|p| match s("path") {
            Some(dir) => format!("{p}  em {}", relative(dir, cwd)),
            None => p.to_string(),
        }),
        "Glob" => s("pattern").map(String::from),
        "WebFetch" => s("url").map(String::from),
        "WebSearch" => s("query").map(String::from),
        "Task" | "Agent" => s("description").map(String::from),
        "Skill" => s("skill").map(String::from),
        "ExitPlanMode" => Some("plano pronto para aprovar".to_string()),
        "TodoWrite" => Some("lista de tarefas".to_string()),
        n if n.starts_with(crate::mcp::TOOL_PREFIX) => giano_summary(input),
        _ => None,
    }
    .or_else(|| input.as_object()?.values().find_map(|v| v.as_str().map(String::from)))
    .unwrap_or_default();
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string();
    let more = text.trim().lines().count() > 1;
    truncate(&format!("{line}{}", if more { " …" } else { "" }), SUMMARY_CHARS)
}

/// What a call of a Giano tool is about: the items, the title, the new status.
fn giano_summary(input: &Json) -> Option<String> {
    let s = |k: &str| input.get(k).and_then(Json::as_str).map(str::trim).filter(|v| !v.is_empty());
    let codes = match &input["codigos"] {
        Json::Array(a) => a.iter().filter_map(Json::as_str).collect::<Vec<_>>().join(", "),
        Json::String(c) => c.clone(),
        _ => String::new(),
    };
    let mut parts: Vec<String> = Vec::new();
    for v in [s("codigo").map(String::from), Some(codes).filter(|c| !c.is_empty()), s("titulo").map(String::from)]
        .into_iter()
        .flatten()
    {
        parts.push(v);
    }
    if let Some(status) = s("status") {
        parts.push(format!("→ {status}"));
    }
    if let Some(url) = s("url") {
        parts.push(url.to_string());
    }
    if let Some(text) = s("texto").or(s("tag")) {
        parts.push(format!("“{text}”"));
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// A path inside the folder of the chat, relative to it (`src/a.rs`).
fn relative(path: &str, cwd: &Path) -> String {
    let norm = |p: &str| p.replace('\\', "/");
    let (p, base) = (norm(path), norm(&cwd.to_string_lossy()));
    let base = base.trim_end_matches('/');
    if p.len() > base.len() + 1 && p[..base.len()].eq_ignore_ascii_case(base) && p.as_bytes()[base.len()] == b'/' {
        return p[base.len() + 1..].to_string();
    }
    p
}

// ---------------------------------------------------------------------------
// Session files (history)
// ---------------------------------------------------------------------------

/// Claude Code's own folder (`CLAUDE_CONFIG_DIR`, else `~/.claude`).
fn claude_dir() -> Option<PathBuf> {
    match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        Some(d) => Some(PathBuf::from(d)),
        None => dirs::home_dir().map(|h| h.join(".claude")),
    }
}

/// `C:\dev\giano` → `C--dev-giano` (how Claude Code names the folder of a project's sessions).
pub fn project_folder_name(cwd: &str) -> String {
    cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// The session file of a chat: in the folder of `cwd`, else searched in every folder.
pub fn transcript_path(session_id: &str, cwd: &str) -> Option<PathBuf> {
    let projects = claude_dir()?.join("projects");
    let file = format!("{session_id}.jsonl");
    let direct = projects.join(project_folder_name(cwd)).join(&file);
    if direct.is_file() {
        return Some(direct);
    }
    fs::read_dir(&projects).ok()?.flatten().map(|d| d.path().join(&file)).find(|p| p.is_file())
}

/// Id of a new session (`--session-id`), so the chat is linked before Claude answers.
pub fn new_session_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// When the session file last changed (ms), to notice a change made outside the Giano.
pub fn transcript_mtime(path: &Path) -> Option<u64> {
    let t = fs::metadata(path).ok()?.modified().ok()?;
    Some(t.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64)
}

/// The conversation stored in a session file (the most recent `MAX_ENTRIES` entries).
pub fn load_transcript(path: &Path, cwd: &Path) -> Result<Vec<ChatEntry>> {
    let file = fs::File::open(path)?;
    let mut entries: Vec<ChatEntry> = Vec::new();
    let mut tools: HashMap<String, usize> = HashMap::new();
    let mut model: Option<String> = None;
    for line in BufReader::new(file).lines() {
        let Ok(line) = line else { continue };
        // Most lines are bookkeeping of Claude Code: parse only the messages.
        if !line.contains("\"type\":\"user\"") && !line.contains("\"type\":\"assistant\"") {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Json>(&line) else { continue };
        let flag = |k: &str| msg[k].as_bool().unwrap_or(false);
        if flag("isSidechain") || flag("isMeta") || flag("isCompactSummary") {
            continue;
        }
        let at = timestamp_ms(&msg);
        match msg["type"].as_str() {
            Some("assistant") => {
                entries.extend(model_change(&mut model, &msg["message"]));
                for mut e in assistant_entries(&msg["message"], cwd) {
                    if let ChatEntry::Tool { id, started_at, .. } = &mut e {
                        tools.insert(id.clone(), entries.len());
                        *started_at = at;
                    }
                    if let ChatEntry::Question { id, .. } = &e {
                        tools.insert(id.clone(), entries.len());
                    }
                    entries.push(e);
                }
            }
            Some("user") => {
                let results = tool_results(&msg["message"]);
                for (id, text, error) in &results {
                    if let Some(ChatEntry::Question { questions, answers, dismissed, .. }) = tools.get(id).and_then(|&i| entries.get_mut(i)) {
                        *answers = answers_of(questions, msg.get("toolUseResult"), text, *error);
                        *dismissed = answers.is_none();
                        continue;
                    }
                    if let Some(ChatEntry::Tool { result, is_error, ended_at, task, background, .. }) = tools.get(id).and_then(|&i| entries.get_mut(i)) {
                        *result = Some(text.clone());
                        *is_error = *error;
                        *ended_at = at;
                        if let Some(started) = background.then(|| background_task(text)).flatten() {
                            match task {
                                Some(t) => t.merge(started),
                                None => *task = Some(started),
                            }
                        }
                    }
                }
                // The end of a background task (it reaches Claude as a message).
                if let Some((tool_id, mut done)) = msg["message"]["content"].as_str().and_then(task_notification) {
                    if let Some(ChatEntry::Tool { task, started_at, .. }) = tools.get(&tool_id).and_then(|&i| entries.get_mut(i)) {
                        done.ended_at = at;
                        done.duration_ms = at.zip(*started_at).map(|(end, start)| end - start);
                        match task {
                            Some(t) => t.merge(done),
                            None => *task = Some(done),
                        }
                    }
                    continue;
                }
                if results.is_empty() {
                    if let Some(text) = user_text(&msg["message"]) {
                        entries.push(if text.trim_start().starts_with("[Request interrupted") {
                            ChatEntry::Note { text: "Resposta interrompida.".into() }
                        } else {
                            let m = split_cited_all(&text);
                            ChatEntry::User { text: m.text, cited: m.cited, groups: m.groups, paths: m.paths }
                        });
                    }
                }
            }
            _ => {}
        }
    }
    if entries.len() > MAX_ENTRIES {
        entries.drain(..entries.len() - MAX_ENTRIES);
    }
    Ok(entries)
}

/// What Claude is told about the chat (one line: a `.cmd` launcher does not take newlines).
pub fn system_prompt(project: &Project) -> String {
    let c = &project.code;
    format!(
        "Este chat foi aberto no Giano (o gerenciador de melhorias do usuário) e pertence ao projeto {c} \
         ({name}); a pasta atual é o repositório desse projeto. Os itens da lista do projeto têm \
         códigos {c}-N (adendos: {c}-N.M). Para consultar, criar ou alterar itens use as \
         ferramentas do Giano (mcp__giano__listar_itens, ver_item, criar_item, editar_item, \
         mudar_status, criar_adendo, arquivar, restaurar, vincular_pr), não o comando `giano` \
         nem a skill giano: as alterações de cada resposta entram numa revisão só. Nunca abra o \
         banco do Giano diretamente. Ao citar um item, escreva o código ({c}-12): no Giano ele \
         vira um link. Quando abrir um pull request para um item, vincule-o com vincular_pr (o \
         item passa para Desenvolvido).",
        name = project.name.replace(['\n', '\r'], " ")
    )
}

// ---------------------------------------------------------------------------
// Sessions of this computer (to link an existing chat to a project)
// ---------------------------------------------------------------------------

/// Bytes read at the start of a session file (first message, folder) and at its end (the
/// latest title): enough without reading files of several MB whole.
const HEAD_BYTES: u64 = 1 << 20;
const TAIL_BYTES: u64 = 256 << 10;
const FIRST_MESSAGE_CHARS: usize = 300;

/// A Claude Code session found on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionInfo {
    pub session_id: String,
    /// The title Claude Code gave it (or the user's rename), else its first message.
    pub title: String,
    /// Start of the first message the user typed.
    pub first_message: String,
    /// Folder the session runs in (`--resume` must run there).
    pub cwd: String,
    /// Last change of the session file (local time, ISO).
    pub last_activity_at: String,
}

/// What was read of a session file.
#[derive(Default)]
struct Scan {
    title: Option<String>,
    first_message: Option<String>,
    /// Folders seen, in order (message `cwd`, then `relocatedCwd`).
    cwds: Vec<String>,
}

impl Scan {
    fn line(&mut self, line: &str, head: bool) {
        let custom = line.contains("\"custom-title\"");
        let relocated = line.contains("\"relocated\"");
        let user = line.contains("\"type\":\"user\"");
        if !custom && !relocated && !user {
            return;
        }
        let Ok(msg) = serde_json::from_str::<Json>(line) else { return };
        match msg["type"].as_str() {
            Some("custom-title") => {
                if let Some(t) = msg["customTitle"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
                    self.title = Some(t.to_string());
                }
            }
            Some("relocated") => {
                if let Some(c) = msg["relocatedCwd"].as_str() {
                    self.cwds.push(c.to_string());
                }
            }
            Some("user") => {
                let flag = |k: &str| msg[k].as_bool().unwrap_or(false);
                if flag("isSidechain") {
                    return;
                }
                if let Some(c) = msg["cwd"].as_str() {
                    self.cwds.push(c.to_string());
                }
                if head
                    && self.first_message.is_none()
                    && !flag("isMeta")
                    && !flag("isCompactSummary")
                    && tool_results(&msg["message"]).is_empty()
                {
                    self.first_message = user_text(&msg["message"]);
                }
            }
            _ => {}
        }
    }

    /// The head is complete once it has the first message and a folder.
    fn head_done(&self) -> bool {
        self.first_message.is_some() && !self.cwds.is_empty()
    }
}

/// Read what the list shows of one session file (None: not a conversation, e.g. empty).
/// `folder` = name of the folder the file is in (`C--dev-giano`).
fn session_info(path: &Path, folder: &str) -> Option<SessionInfo> {
    let session_id = path.file_stem()?.to_str()?.to_string();
    let meta = fs::metadata(path).ok()?;
    let mut scan = Scan::default();
    let mut file = fs::File::open(path).ok()?;
    let mut head = BufReader::new((&mut file).take(HEAD_BYTES));
    let mut buf = Vec::new();
    while head.read_until(b'\n', &mut buf).ok()? > 0 {
        scan.line(&String::from_utf8_lossy(&buf), true);
        buf.clear();
        if scan.head_done() {
            break;
        }
    }
    drop(head);
    // The end of the file: the latest title (a rename is appended) and folder.
    let size = meta.len();
    let start = size.saturating_sub(TAIL_BYTES);
    if start > 0 || scan.title.is_none() {
        use std::io::{Seek, SeekFrom};
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut tail = BufReader::new(file);
        if start > 0 {
            tail.read_until(b'\n', &mut buf).ok()?; // a partial line
            buf.clear();
        }
        while tail.read_until(b'\n', &mut buf).ok()? > 0 {
            scan.line(&String::from_utf8_lossy(&buf), false);
            buf.clear();
        }
    }
    let first = scan.first_message?;
    if first.trim() == crate::claude_cli::PROMPT {
        return None; // a check of "Atualizar e verificar" (older versions kept them)
    }
    // `--resume` finds the session in the folder of the cwd: prefer a cwd of this folder.
    let cwd = scan
        .cwds
        .iter()
        .rev()
        .find(|c| project_folder_name(c) == folder)
        .or(scan.cwds.last())?
        .clone();
    let modified = meta.modified().ok()?;
    let local: chrono::DateTime<chrono::Local> = modified.into();
    Some(SessionInfo {
        session_id,
        title: scan.title.unwrap_or_else(|| crate::services::chats::title_from(&first)),
        first_message: shorten(&first.split_whitespace().collect::<Vec<_>>().join(" "), FIRST_MESSAGE_CHARS),
        cwd,
        last_activity_at: crate::services::iso(local.naive_local()),
    })
}

fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    format!("{}…", text.chars().take(limit).collect::<String>().trim_end())
}

/// `path` is `folder` or inside it (case-insensitive on Windows).
pub fn is_inside(path: &str, folder: &str) -> bool {
    let norm = |p: &str| {
        let p = p.replace('/', "\\");
        let p = p.trim_end_matches('\\').to_string();
        if cfg!(windows) { p.to_lowercase() } else { p }
    };
    let (p, f) = (norm(path), norm(folder));
    !f.is_empty() && (p == f || p.starts_with(&format!("{f}\\")))
}

/// Session files of this computer (path, folder name, modified), most recent first: of every
/// folder (`within` = None), or of the folder `within` and the ones inside it (worktrees).
fn session_files(within: Option<&Path>) -> Vec<(PathBuf, String, std::time::SystemTime)> {
    let Some(projects) = claude_dir().map(|d| d.join("projects")) else { return Vec::new() };
    let base = within.map(|w| project_folder_name(&w.to_string_lossy()));
    let mut files = Vec::new();
    for dir in fs::read_dir(&projects).into_iter().flatten().flatten() {
        let name = dir.file_name().to_string_lossy().to_string();
        if let Some(base) = &base {
            if name != *base && !name.starts_with(&format!("{base}-")) {
                continue;
            }
        }
        for f in fs::read_dir(dir.path()).into_iter().flatten().flatten() {
            let path = f.path();
            let is_session = path.extension().is_some_and(|e| e == "jsonl")
                && path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| uuid::Uuid::parse_str(s).is_ok());
            if !is_session {
                continue;
            }
            if let Ok(modified) = f.metadata().and_then(|m| m.modified()) {
                files.push((path, name.clone(), modified));
            }
        }
    }
    files.sort_by_key(|f| std::cmp::Reverse(f.2));
    files
}

/// The Claude Code sessions of this computer, most recent first (at most `limit`): of every
/// folder (`within` = None), or of the folder `within` and the folders inside it (a worktree
/// of the repository).
pub fn list_sessions(within: Option<&Path>, limit: usize) -> Vec<SessionInfo> {
    let folder = within.map(|w| w.to_string_lossy().to_string());
    let mut out = Vec::new();
    for (path, name, _) in session_files(within) {
        if out.len() >= limit {
            break;
        }
        let Some(info) = session_info(&path, &name) else { continue };
        if folder.as_deref().is_none_or(|f| is_inside(&info.cwd, f)) {
            out.push(info);
        }
    }
    out
}

/// One session of this computer, by id (searched in every folder).
pub fn find_session(session_id: &str) -> Option<SessionInfo> {
    let projects = claude_dir()?.join("projects");
    let file = format!("{session_id}.jsonl");
    fs::read_dir(&projects).ok()?.flatten().find_map(|d| {
        let path = d.path().join(&file);
        path.is_file().then(|| session_info(&path, &d.file_name().to_string_lossy())).flatten()
    })
}

// ---------------------------------------------------------------------------
// The process
// ---------------------------------------------------------------------------

pub struct StartOptions<'a> {
    pub exe: &'a Path,
    pub cwd: &'a Path,
    pub session_id: &'a str,
    /// Continue the session (`--resume`) instead of creating it (`--session-id`).
    pub resume: bool,
    pub mode: &'a str,
    /// The chat's model (`--model`, GIANO-29); None = Claude Code's default.
    pub model: Option<&'a str>,
    pub system_prompt: &'a str,
    /// MCP configuration file (`--mcp-config`): the Giano server of the chat.
    pub mcp_config: Option<&'a Path>,
    /// Environment of the process (and of what it runs: the Giano MCP server, `giano`):
    /// `None` removes the variable.
    pub env: Vec<(String, Option<String>)>,
}

/// The pipes the reader thread consumes (`Session::read`).
pub struct Streams {
    stdout: ChildStdout,
    stderr: ChildStderr,
}

/// How the user answered a permission request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// Allow and follow Claude Code's suggestion (a rule or a mode) for the rest of the chat.
    Always,
    Deny,
    /// The answers to Claude's questions (`AskUserQuestion`), one per question in order
    /// (several options of a multiple choice joined with ", ").
    Answers(Vec<String>),
}

/// The process ended.
#[derive(Debug, Clone, Serialize)]
pub struct Exit {
    pub code: Option<i32>,
    /// What it wrote to stderr, when it failed.
    pub error: Option<String>,
    /// A revision the Giano tools opened in an answer that never ended (the app closes it).
    pub chat_revision: Option<i64>,
}

pub struct Session {
    cwd: PathBuf,
    stdin: Mutex<Option<ChildStdin>>,
    child: Mutex<Child>,
    pending: Mutex<Vec<Pending>>,
    busy: AtomicBool,
    close_when_idle: AtomicBool,
    interrupted: AtomicBool,
    seq: AtomicU64,
    /// Background tasks still running (ids): the process is kept for their notices.
    tasks: Mutex<std::collections::HashSet<String>>,
}

pub fn valid_mode(mode: &str) -> &str {
    MODES.iter().copied().find(|m| *m == mode).unwrap_or(DEFAULT_MODE)
}

impl Session {
    pub fn start(opts: StartOptions<'_>) -> Result<(Arc<Session>, Streams)> {
        let mut cmd = process::command(opts.exe);
        cmd.current_dir(opts.cwd)
            .args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"])
            .args(["--include-partial-messages", "--permission-prompt-tool", "stdio"])
            .args(["--permission-mode", valid_mode(opts.mode)])
            .args(["--allowedTools", ALLOWED_TOOLS])
            .args(["--append-system-prompt", opts.system_prompt])
            .args([if opts.resume { "--resume" } else { "--session-id" }, opts.session_id])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(config) = opts.mcp_config {
            cmd.arg("--mcp-config").arg(config);
        }
        if let Some(model) = opts.model {
            cmd.args(["--model", model]);
        }
        for (key, value) in &opts.env {
            match value {
                Some(v) => cmd.env(key, v),
                None => cmd.env_remove(key),
            };
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| Error::validation(format!("Não foi possível executar o Claude Code ({}): {e}", opts.exe.display())))?;
        let (Some(stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.kill();
            return Err(Error::validation("Não foi possível conversar com o Claude Code."));
        };
        let session = Arc::new(Session {
            cwd: opts.cwd.to_path_buf(),
            stdin: Mutex::new(Some(stdin)),
            child: Mutex::new(child),
            pending: Mutex::new(Vec::new()),
            busy: AtomicBool::new(false),
            close_when_idle: AtomicBool::new(false),
            interrupted: AtomicBool::new(false),
            seq: AtomicU64::new(0),
            tasks: Mutex::new(Default::default()),
        });
        session.control(json!({ "subtype": "initialize" }))?;
        Ok((session, Streams { stdout, stderr }))
    }

    fn write(&self, msg: &Json) -> Result<()> {
        let mut guard = self.stdin.lock().unwrap_or_else(|e| e.into_inner());
        let pipe = guard.as_mut().ok_or_else(|| Error::validation("O Claude Code já foi encerrado neste chat."))?;
        let mut line = msg.to_string();
        line.push('\n');
        pipe.write_all(line.as_bytes())
            .and_then(|_| pipe.flush())
            .map_err(|_| Error::validation("O Claude Code foi encerrado; envie de novo para retomar o chat."))
    }

    fn control(&self, request: Json) -> Result<()> {
        let id = format!("giano-{}", self.seq.fetch_add(1, Ordering::SeqCst) + 1);
        self.write(&json!({ "type": "control_request", "request_id": id, "request": request }))
    }

    pub fn send(&self, text: &str) -> Result<()> {
        self.close_when_idle.store(false, Ordering::SeqCst);
        self.interrupted.store(false, Ordering::SeqCst);
        self.write(&json!({
            "type": "user",
            "message": { "role": "user", "content": text },
            "parent_tool_use_id": null,
            "session_id": "",
        }))?;
        self.busy.store(true, Ordering::SeqCst);
        Ok(())
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    /// The permission requests not answered yet (shown again when the chat is reopened).
    pub fn pending(&self) -> Vec<PermissionRequest> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|p| p.request.clone()).collect()
    }

    /// Answer a permission request. Returns the new permission mode, when it changed.
    pub fn answer(&self, request_id: &str, decision: Decision) -> Result<Option<String>> {
        let pending = {
            let mut list = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            let i = list
                .iter()
                .position(|p| p.request.request_id == request_id)
                .ok_or_else(|| Error::validation("Esse pedido de permissão já foi respondido."))?;
            list.remove(i)
        };
        let (response, mode) = permission_response(&pending, decision);
        self.write(&json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": request_id, "response": response },
        }))?;
        Ok(mode)
    }

    /// Stop the answer being written (the session stays open).
    pub fn interrupt(&self) -> Result<()> {
        if !self.is_busy() {
            return Ok(());
        }
        self.interrupted.store(true, Ordering::SeqCst);
        self.control(json!({ "subtype": "interrupt" }))
    }

    pub fn set_mode(&self, mode: &str) -> Result<()> {
        self.control(json!({ "subtype": "set_permission_mode", "mode": valid_mode(mode) }))
    }

    /// Change the model of the running session (GIANO-29): from the next answer on, without
    /// restarting. `None` = Claude Code's default.
    pub fn set_model(&self, model: Option<&str>) -> Result<()> {
        if self.is_busy() {
            return Err(Error::validation("Espere a resposta terminar para trocar o modelo."));
        }
        self.control(json!({ "subtype": "set_model", "model": model.unwrap_or("default") }))
    }

    fn tasks_running(&self) -> bool {
        !self.tasks.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
    }

    /// A background task started or ended.
    fn track(&self, task: &BackgroundTask) {
        let mut tasks = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        if task.running() {
            tasks.insert(task.id.clone());
        } else {
            tasks.remove(&task.id);
        }
    }

    /// End the process: now when idle, else at the end of the answer (with background
    /// tasks running: at the end of the answer to the last notice, so the chat opened again
    /// still sees them end and can be continued).
    pub fn release(&self) {
        if self.is_busy() || self.tasks_running() {
            self.close_when_idle.store(true, Ordering::SeqCst);
        } else {
            self.close();
        }
    }

    /// Closing stdin is the end of the conversation: Claude Code exits.
    pub fn close(&self) {
        self.stdin.lock().unwrap_or_else(|e| e.into_inner()).take();
    }

    pub fn kill(&self) {
        self.close();
        let _ = self.child.lock().unwrap_or_else(|e| e.into_inner()).kill();
    }

    /// Read the output until the process ends (blocking: run it on its own thread).
    pub fn read(&self, streams: Streams, on_event: &mut dyn FnMut(ChatEvent)) -> Exit {
        let Streams { stdout, mut stderr } = streams;
        let errors = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).into_owned()
        });
        let mut parser = Parser::new(&self.cwd);
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            for out in parser.line(&line) {
                match out {
                    Out::Event(ChatEvent::Result { is_error, message, cost_usd, input_tokens, output_tokens, duration_ms, used_giano, chat_revision, restart }) => {
                        self.busy.store(false, Ordering::SeqCst);
                        self.pending.lock().unwrap_or_else(|e| e.into_inner()).clear();
                        let interrupted = self.interrupted.swap(false, Ordering::SeqCst);
                        let message = if interrupted { Some("Resposta interrompida.".to_string()) } else { message };
                        // An interrupted answer does not restart the app.
                        let restart = if interrupted { None } else { restart };
                        on_event(ChatEvent::Result { is_error, message, cost_usd, input_tokens, output_tokens, duration_ms, used_giano, chat_revision, restart });
                        if self.close_when_idle.load(Ordering::SeqCst) && !self.tasks_running() {
                            self.close();
                        }
                    }
                    Out::Event(e) => {
                        match &e {
                            ChatEvent::ToolResult { task: Some(t), .. } | ChatEvent::Task { task: t, .. } => self.track(t),
                            // A turn starts (also the one Claude Code starts by itself to tell
                            // Claude a background task ended).
                            ChatEvent::Init { .. } => self.busy.store(true, Ordering::SeqCst),
                            _ => {}
                        }
                        on_event(e)
                    }
                    Out::Permission(p) => {
                        let request = p.request.clone();
                        self.pending.lock().unwrap_or_else(|e| e.into_inner()).push(p);
                        on_event(ChatEvent::Permission { request });
                    }
                    Out::Unsupported(request_id) => {
                        let _ = self.write(&json!({
                            "type": "control_response",
                            "response": { "subtype": "error", "request_id": request_id, "error": "Não suportado pelo Giano." },
                        }));
                    }
                }
            }
        }
        self.close();
        self.busy.store(false, Ordering::SeqCst);
        let code = loop {
            let status = self.child.lock().unwrap_or_else(|e| e.into_inner()).try_wait();
            match status {
                Ok(Some(s)) => break s.code(),
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => break None,
            }
        };
        let stderr = errors.join().unwrap_or_default();
        let failed = code.is_some_and(|c| c != 0);
        Exit {
            code,
            error: (failed && !stderr.trim().is_empty()).then(|| truncate(stderr.trim(), 2000)),
            chat_revision: parser.chat_revision.take(),
        }
    }
}

/// The body of the answer to a permission request, and the mode it switches to (if any).
fn permission_response(p: &Pending, decision: Decision) -> (Json, Option<String>) {
    match decision {
        Decision::Deny => {
            let message = if p.tool == "ExitPlanMode" {
                "O usuário não aprovou o plano: continue planejando e pergunte o que mudar."
            } else if p.tool == ASK_TOOL {
                DISMISSED
            } else {
                "O usuário negou o uso desta ferramenta."
            };
            (json!({ "behavior": "deny", "message": message }), None)
        }
        Decision::Answers(answers) => {
            // The input as it came plus `answers`: question text -> answer (Claude Code's format).
            let questions = questions_of(&p.input);
            let map: serde_json::Map<String, Json> =
                questions.iter().zip(answers).map(|(q, a)| (q.question.clone(), Json::String(a.clone()))).collect();
            let mut input = p.input.clone();
            input["answers"] = Json::Object(map);
            (json!({ "behavior": "allow", "updatedInput": input }), None)
        }
        Decision::Allow | Decision::Always => {
            let mut updates: Vec<Json> = if decision == Decision::Always { p.suggestions.clone() } else { vec![] };
            if p.tool == "ExitPlanMode" {
                // Approving the plan leaves plan mode (back to the default mode, Auto).
                updates = vec![json!({ "type": "setMode", "mode": DEFAULT_MODE, "destination": "session" })];
            }
            let mode = updates.iter().rev().find(|u| u["type"] == "setMode").map(|u| str_of(u, "mode"));
            let mut body = json!({ "behavior": "allow", "updatedInput": p.input });
            if !updates.is_empty() {
                body["updatedPermissions"] = Json::Array(updates);
            }
            (body, mode)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cwd() -> PathBuf {
        PathBuf::from(r"C:\dev\proj")
    }

    fn events(lines: &[&str]) -> Vec<Out> {
        let mut p = Parser::new(&cwd());
        lines.iter().flat_map(|l| p.line(l)).collect()
    }

    #[test]
    fn a_turn_with_a_tool() {
        let out = events(&[
            r#"{"type":"system","subtype":"init","session_id":"s1","model":"claude-x","permissionMode":"default"}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Vou "}},"parent_tool_use_id":null}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"ver"}},"parent_tool_use_id":"toolu_sub"}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":""},{"type":"text","text":"Vou ver"},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"giano itens -p MERC\nmais","description":"Lista"}}]},"parent_tool_use_id":null}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"t1","type":"tool_result","content":[{"type":"text","text":"MERC-1 Login"}]}]},"parent_tool_use_id":null}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"result":"ok","total_cost_usd":0.01,"duration_ms":900,"usage":{"input_tokens":2,"cache_read_input_tokens":10,"output_tokens":7}}"#,
            "not json",
        ]);
        let evs: Vec<ChatEvent> = out.into_iter().map(|o| match o { Out::Event(e) => e, other => panic!("{other:?}") }).collect();
        assert_eq!(evs[0], ChatEvent::Init { session_id: "s1".into(), model: "claude-x".into(), permission_mode: "default".into() });
        assert_eq!(evs[1], ChatEvent::Delta { text: "Vou ".into() });
        assert_eq!(evs[2], ChatEvent::Entry { entry: ChatEntry::Text { text: "Vou ver".into() } });
        match &evs[3] {
            ChatEvent::Entry { entry: ChatEntry::Tool { id, name, summary, .. } } => {
                assert_eq!((id.as_str(), name.as_str(), summary.as_str()), ("t1", "Bash", "giano itens -p MERC …"));
            }
            e => panic!("{e:?}"),
        }
        assert_eq!(evs[4], ChatEvent::ToolResult { id: "t1".into(), result: "MERC-1 Login".into(), is_error: false, task: None, answers: None });
        assert_eq!(
            evs[5],
            ChatEvent::Result {
                is_error: false,
                message: None,
                cost_usd: Some(0.01),
                input_tokens: 12,
                output_tokens: 7,
                duration_ms: 900,
                used_giano: true,
                chat_revision: None,
                restart: None,
            }
        );
        assert_eq!(evs.len(), 6);
    }

    #[test]
    fn errors_and_permissions() {
        let out = events(&[
            r#"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Write","display_name":"Write","input":{"file_path":"C:\\dev\\proj\\src\\a.rs","content":"x"},"description":"a.rs","permission_suggestions":[{"type":"setMode","mode":"acceptEdits","destination":"session"}]}}"#,
            r#"{"type":"control_request","request_id":"r2","request":{"subtype":"hook_callback"}}"#,
            r#"{"type":"result","subtype":"error_max_turns","is_error":true,"result":"","usage":{}}"#,
        ]);
        let Out::Permission(p) = &out[0] else { panic!("{:?}", out[0]) };
        assert_eq!(p.request.summary, "src/a.rs");
        assert!(p.request.can_always && p.request.plan.is_none());
        let (body, mode) = permission_response(p, Decision::Always);
        assert_eq!(body["behavior"], "allow");
        assert_eq!(body["updatedInput"]["content"], "x");
        assert_eq!(body["updatedPermissions"][0]["mode"], "acceptEdits");
        assert_eq!(mode.as_deref(), Some("acceptEdits"));
        let (body, mode) = permission_response(p, Decision::Allow);
        assert!(body.get("updatedPermissions").is_none() && mode.is_none());
        assert_eq!(permission_response(p, Decision::Deny).0["behavior"], "deny");
        assert!(matches!(&out[1], Out::Unsupported(id) if id == "r2"));
        assert!(matches!(&out[2], Out::Event(ChatEvent::Result { is_error: true, message: Some(m), .. }) if m == "error_max_turns"));
    }

    #[test]
    fn approving_a_plan_leaves_plan_mode() {
        let out = events(&[
            r###"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"ExitPlanMode","input":{"plan":"## Plano"},"permission_suggestions":[]}}"###,
        ]);
        let Out::Permission(p) = &out[0] else { panic!() };
        assert_eq!(p.request.plan.as_deref(), Some("## Plano"));
        assert!(!p.request.can_always);
        let (body, mode) = permission_response(p, Decision::Allow);
        assert_eq!(body["updatedPermissions"][0]["mode"], "auto");
        assert_eq!(mode.as_deref(), Some("auto"));
    }

    // -- Model of the chat (GIANO-29) ---------------------------------------------------------

    #[test]
    fn models_offered_and_model_changes() {
        let out = events(&[
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"giano-1","response":{"commands":[],"models":[{"value":"default","displayName":"Default (recommended)","description":"Opus 5.5"},{"value":"sonnet","displayName":"Sonnet 5.5","description":"Rápido"},{"value":""}]}}}"#,
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"giano-2","response":{"model":"claude-sonnet-5-5"}}}"#,
            r#"{"type":"control_response","response":{"subtype":"error","request_id":"giano-3","error":"Model 'x' not found"}}"#,
        ]);
        assert_eq!(out.len(), 2, "{out:?}");
        let Out::Event(ChatEvent::Models { models }) = &out[0] else { panic!("{:?}", out[0]) };
        assert_eq!(models.len(), 2);
        assert_eq!(models[1], ModelChoice { value: "sonnet".into(), label: "Sonnet 5.5".into(), description: "Rápido".into() });
        assert!(matches!(&out[1], Out::Event(ChatEvent::Model { model }) if model == "claude-sonnet-5-5"));

        // A note only when the model of the answers changes (not for the first one).
        let answer = |model: &str| format!(r#"{{"type":"assistant","message":{{"model":"{model}","content":[{{"type":"text","text":"oi"}}]}}}}"#);
        let notes = |out: &[Out]| -> Vec<String> {
            out.iter()
                .filter_map(|o| match o {
                    Out::Event(ChatEvent::Entry { entry: ChatEntry::Note { text } }) => Some(text.clone()),
                    _ => None,
                })
                .collect()
        };
        let lines = [answer("claude-opus-5-5"), answer("claude-opus-5-5"), answer("<synthetic>"), answer("claude-haiku-5-5")];
        let out = events(&lines.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(notes(&out), vec!["Modelo: Haiku 5.5".to_string()]);

        // The same in the session file.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        fs::write(&path, lines.join("\n")).unwrap();
        let entries = load_transcript(&path, &cwd()).unwrap();
        assert!(entries.contains(&ChatEntry::Note { text: "Modelo: Haiku 5.5".into() }));
        assert_eq!(entries.iter().filter(|e| matches!(e, ChatEntry::Note { .. })).count(), 1);

        assert_eq!(model_label("claude-sonnet-4-5-20250929"), "Sonnet 4.5");
        assert_eq!(model_label("claude-fable-5-2"), "Fable 5.2");
        assert_eq!(model_label("opus"), "opus");
    }

    // -- Claude's questions (GIANO-28) -------------------------------------------------------

    const ONE_QUESTION: &str = r#"{"questions":[{"question":"Qual banco?","header":"Banco","options":[{"label":"SQLite","description":"local"},{"label":"Turso","description":"remoto"}],"multiSelect":false}]}"#;
    const TWO_QUESTIONS: &str = r#"{"questions":[{"question":"Qual banco?","header":"Banco","options":[{"label":"SQLite","description":"local"},{"label":"Turso","description":"remoto"}],"multiSelect":false},{"question":"Quais telas?","header":"Telas","options":[{"label":"Lista","description":""},{"label":"Chat","description":""},{"label":"Grupo","description":""}],"multiSelect":true}]}"#;

    fn ask(input: &str) -> Vec<Out> {
        events(&[
            &format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"q1","name":"AskUserQuestion","input":{input}}}]}}}}"#),
            &format!(r#"{{"type":"control_request","request_id":"r1","request":{{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{input},"permission_suggestions":[]}}}}"#),
        ])
    }

    #[test]
    fn one_question_is_asked_and_answered() {
        let out = ask(ONE_QUESTION);
        let Out::Event(ChatEvent::Entry { entry: ChatEntry::Question { id, questions, answers, dismissed } }) = &out[0] else { panic!("{:?}", out[0]) };
        assert_eq!((id.as_str(), answers, *dismissed), ("q1", &None, false));
        assert_eq!(questions[0].header, "Banco");
        assert_eq!(questions[0].options[1], QuestionOption { label: "Turso".into(), description: "remoto".into() });
        assert!(!questions[0].multi);
        let Out::Permission(p) = &out[1] else { panic!("{:?}", out[1]) };
        assert_eq!(p.request.questions.as_ref().unwrap().len(), 1);
        assert!(!p.request.can_always);
        let (body, mode) = permission_response(p, Decision::Answers(vec!["Turso".into()]));
        assert_eq!(body["behavior"], "allow");
        assert_eq!(body["updatedInput"]["answers"]["Qual banco?"], "Turso");
        assert_eq!(body["updatedInput"]["questions"][0]["header"], "Banco");
        assert!(mode.is_none());
    }

    #[test]
    fn several_questions_multiple_choice_and_other() {
        let out = ask(TWO_QUESTIONS);
        let Out::Permission(p) = &out[1] else { panic!() };
        let qs = p.request.questions.as_ref().unwrap();
        assert!(!qs[0].multi && qs[1].multi);
        // "Outro": free text instead of an option; several options joined with ", ".
        let (body, _) = permission_response(p, Decision::Answers(vec!["Postgres, por favor".into(), "Lista, Chat, Relatórios".into()]));
        assert_eq!(body["updatedInput"]["answers"]["Qual banco?"], "Postgres, por favor");
        assert_eq!(body["updatedInput"]["answers"]["Quais telas?"], "Lista, Chat, Relatórios");

        // The result comes back with the answers for the conversation.
        let mut parser = Parser::new(&cwd());
        let input = TWO_QUESTIONS;
        parser.line(&format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"q1","name":"AskUserQuestion","input":{input}}}]}}}}"#));
        let text = r#"User has answered your questions: \"Qual banco?\"=\"Postgres, por favor\", \"Quais telas?\"=\"Lista, Chat\". You can now continue with the user's answers in mind."#;
        let out = parser.line(&format!(r#"{{"type":"user","message":{{"role":"user","content":[{{"tool_use_id":"q1","type":"tool_result","content":"{text}"}}]}}}}"#));
        let Out::Event(ChatEvent::ToolResult { answers, .. }) = &out[0] else { panic!("{:?}", out[0]) };
        assert_eq!(answers.as_deref(), Some(&["Postgres, por favor".to_string(), "Lista, Chat".to_string()][..]));
    }

    #[test]
    fn dismissing_the_questions_denies_with_a_message() {
        let out = ask(ONE_QUESTION);
        let Out::Permission(p) = &out[1] else { panic!() };
        let (body, _) = permission_response(p, Decision::Deny);
        assert_eq!(body["behavior"], "deny");
        assert_eq!(body["message"], DISMISSED);

        let mut parser = Parser::new(&cwd());
        let input = ONE_QUESTION;
        parser.line(&format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"q1","name":"AskUserQuestion","input":{input}}}]}}}}"#));
        let out = parser.line(r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"q1","type":"tool_result","content":"O usuário preferiu não responder","is_error":true}]}}"#);
        let Out::Event(ChatEvent::ToolResult { answers, is_error, .. }) = &out[0] else { panic!() };
        assert!(answers.is_none() && *is_error);
    }

    #[test]
    fn transcript_of_questions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        let ask = |id: &str| format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"{id}","name":"AskUserQuestion","input":{TWO_QUESTIONS}}}]}}}}"#);
        let lines = [
            ask("q1"),
            // Claude Code records the answers (`toolUseResult.answers`), with quotes in them.
            r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"q1","type":"tool_result","content":"respondido"}]},"toolUseResult":{"answers":{"Qual banco?":"o \"melhor\"","Quais telas?":"Lista, Grupo"}}}"#.to_string(),
            ask("q2"),
            r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"q2","type":"tool_result","content":"O usuário preferiu não responder","is_error":true}]}}"#.to_string(),
        ];
        fs::write(&path, lines.join("\n")).unwrap();
        let entries = load_transcript(&path, &cwd()).unwrap();
        assert_eq!(entries.len(), 2, "{entries:?}");
        let ChatEntry::Question { answers, dismissed, questions, .. } = &entries[0] else { panic!("{:?}", entries[0]) };
        assert_eq!(questions.len(), 2);
        assert_eq!(answers.as_deref(), Some(&["o \"melhor\"".to_string(), "Lista, Grupo".to_string()][..]));
        assert!(!dismissed);
        let ChatEntry::Question { answers, dismissed, .. } = &entries[1] else { panic!() };
        assert!(answers.is_none() && *dismissed);
    }

    #[test]
    fn transcript() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        let lines = [
            r#"{"type":"queue-operation","content":"oi"}"#,
            r#"{"type":"user","message":{"role":"user","content":"Crie o arquivo"},"isSidechain":false}"#,
            r#"{"type":"user","message":{"role":"user","content":"<command-name>/clear</command-name>"}}"#,
            r#"{"type":"user","message":{"role":"user","content":"lembrete"},"isMeta":true}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Write","input":{"file_path":"C:\\dev\\proj\\a.txt","content":"oi"}}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"sub"}]},"isSidechain":true}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"t1","type":"tool_result","content":"falhou","is_error":true}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Pronto"}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
        ];
        fs::write(&path, lines.join("\n")).unwrap();
        let entries = load_transcript(&path, &cwd()).unwrap();
        assert_eq!(entries.len(), 4, "{entries:?}");
        assert_eq!(entries[0], ChatEntry::User { text: "Crie o arquivo".into(), cited: vec![], groups: vec![], paths: vec![] });
        match &entries[1] {
            ChatEntry::Tool { summary, result, is_error, .. } => {
                assert_eq!(summary, "a.txt");
                assert_eq!(result.as_deref(), Some("falhou"));
                assert!(*is_error);
            }
            e => panic!("{e:?}"),
        }
        assert_eq!(entries[2], ChatEntry::Text { text: "Pronto".into() });
        assert_eq!(entries[3], ChatEntry::Note { text: "Resposta interrompida.".into() });
    }

    const BG_RESULT: &str = "Command running in background with ID: b1. Output is being written to: C:\\\\tmp\\\\tasks\\\\b1.output. You will be notified when it completes.";

    #[test]
    fn background_commands_end_after_the_answer() {
        let result = format!(r#"{{"type":"user","message":{{"role":"user","content":[{{"tool_use_id":"t1","type":"tool_result","content":"{BG_RESULT}"}},{{"tool_use_id":"t2","type":"tool_result","content":"{BG_RESULT}"}}]}},"parent_tool_use_id":null}}"#);
        let out = events(&[
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"npm run build","description":"Build","run_in_background":true}},{"type":"tool_use","id":"t2","name":"Read","input":{"file_path":"C:\\dev\\proj\\log.txt"}}]},"parent_tool_use_id":null}"#,
            r#"{"type":"system","subtype":"task_started","task_id":"b1","tool_use_id":"t1","description":"Build","is_backgrounded":true,"task_type":"local_bash"}"#,
            r#"{"type":"system","subtype":"task_started","task_id":"a1","tool_use_id":"t9","description":"Agente","is_backgrounded":false}"#,
            &result,
            r#"{"type":"result","subtype":"success","is_error":false,"result":"ok","usage":{}}"#,
            r#"{"type":"system","subtype":"task_notification","task_id":"b1","tool_use_id":"t1","status":"failed","output_file":"C:\\tmp\\tasks\\b1.output","summary":"Background command \"Build\" failed (exit code 1)","duration_ms":8149}"#,
        ]);
        let evs: Vec<ChatEvent> = out.into_iter().map(|o| match o { Out::Event(e) => e, other => panic!("{other:?}") }).collect();
        match &evs[0] {
            ChatEvent::Entry { entry: ChatEntry::Tool { description, background, .. } } => {
                assert_eq!((description.as_str(), *background), ("Build", true));
            }
            e => panic!("{e:?}"),
        }
        assert!(matches!(&evs[1], ChatEvent::Entry { entry: ChatEntry::Tool { background: false, .. } }));
        match &evs[2] {
            ChatEvent::Task { tool_id, task } => {
                assert_eq!((tool_id.as_str(), task.id.as_str(), task.summary.as_str()), ("t1", "b1", "Build"));
                assert!(task.running());
            }
            e => panic!("{e:?}"),
        }
        // The task of t1 comes with its result; t2 (a file that happens to say the same) has none.
        match &evs[3] {
            ChatEvent::ToolResult { id, task: Some(t), .. } => {
                assert_eq!(id, "t1");
                assert_eq!(t.output_file.as_deref(), Some(r"C:\tmp\tasks\b1.output"));
            }
            e => panic!("{e:?}"),
        }
        assert!(matches!(&evs[4], ChatEvent::ToolResult { task: None, .. }));
        assert!(matches!(&evs[5], ChatEvent::Result { .. }));
        match &evs[6] {
            ChatEvent::Task { tool_id, task } => {
                assert_eq!((tool_id.as_str(), task.status.as_str(), task.duration_ms), ("t1", "failed", Some(8149)));
                assert_eq!(task.summary, "Background command \"Build\" failed (exit code 1)");
            }
            e => panic!("{e:?}"),
        }
        assert_eq!(evs.len(), 7);
    }

    #[test]
    fn output_of_a_task() {
        let dir = tempfile::tempdir().unwrap();
        let tasks = dir.path().join("tasks");
        fs::create_dir(&tasks).unwrap();
        let file = tasks.join("b1.output");
        assert_eq!(task_output(&file).unwrap(), None);
        fs::write(&file, "linha 1\nlinha 2\n").unwrap();
        assert_eq!(task_output(&file).unwrap().as_deref(), Some("linha 1\nlinha 2\n"));
        let long = format!("{}\nfim\n", "x".repeat(TASK_OUTPUT_BYTES as usize + 10));
        fs::write(&file, long).unwrap();
        assert_eq!(task_output(&file).unwrap().as_deref(), Some("…\nfim\n"));
        fs::write(dir.path().join("b1.output"), "x").unwrap();
        assert!(task_output(&dir.path().join("b1.output")).is_err());
        assert!(task_output(&tasks.join("segredo.txt")).is_err());
    }

    #[test]
    fn transcript_of_background_commands() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        let result = format!(r#"{{"type":"user","timestamp":"2026-12-09T10:00:01.000Z","message":{{"role":"user","content":[{{"tool_use_id":"t1","type":"tool_result","content":"{BG_RESULT}"}}]}}}}"#);
        let lines = [
            r#"{"type":"assistant","timestamp":"2026-12-09T10:00:00.500Z","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep 9","description":"Espera","run_in_background":true}},{"type":"tool_use","id":"t2","name":"PowerShell","input":{"command":"Start-Sleep 99","run_in_background":true}}]}}"#,
            &result,
            r#"{"type":"queue-operation","operation":"enqueue","content":"<task-notification>\n<tool-use-id>t1</tool-use-id>\n</task-notification>"}"#,
            r#"{"type":"user","timestamp":"2026-12-09T10:00:10.500Z","message":{"role":"user","content":"<task-notification>\n<task-id>b1</task-id>\n<tool-use-id>t1</tool-use-id>\n<output-file>C:\\tmp\\tasks\\b1.output</output-file>\n<status>completed</status>\n<summary>Background command \"Espera\" completed (exit code 0)</summary>\n</task-notification>"}}"#,
            r#"{"type":"assistant","timestamp":"2026-12-09T10:00:11.000Z","message":{"content":[{"type":"text","text":"Terminou"}]}}"#,
        ];
        fs::write(&path, lines.join("\n")).unwrap();
        let mut entries = load_transcript(&path, &cwd()).unwrap();
        assert_eq!(entries.len(), 3, "{entries:?}");
        match &entries[0] {
            ChatEntry::Tool { started_at, ended_at, task: Some(t), description, .. } => {
                assert_eq!(description, "Espera");
                assert_eq!(ended_at.zip(*started_at).map(|(e, s)| e - s), Some(500));
                assert_eq!((t.id.as_str(), t.status.as_str(), t.duration_ms), ("b1", "completed", Some(10_000)));
                assert_eq!(t.output_file.as_deref(), Some(r"C:\tmp\tasks\b1.output"));
                assert_eq!(t.summary, "Background command \"Espera\" completed (exit code 0)");
            }
            e => panic!("{e:?}"),
        }
        // t2 never got its result: no task. Nothing else is "running", so nothing changes.
        assert!(matches!(&entries[1], ChatEntry::Tool { task: None, result: None, .. }));
        assert_eq!(entries[2], ChatEntry::Text { text: "Terminou".into() });

        // A task that never sent its notice, read without a process: its end is unknown.
        let unfinished = [lines[0], &result].join("\n");
        fs::write(&path, unfinished).unwrap();
        let mut entries2 = load_transcript(&path, &cwd()).unwrap();
        assert!(matches!(&entries2[0], ChatEntry::Tool { task: Some(t), .. } if t.running()));
        unfinished_tasks_unknown(&mut entries2);
        assert!(matches!(&entries2[0], ChatEntry::Tool { task: Some(t), .. } if t.status == "unknown"));
        unfinished_tasks_unknown(&mut entries);
        assert!(matches!(&entries[0], ChatEntry::Tool { task: Some(t), .. } if t.status == "completed"));
    }

    #[test]
    fn helpers() {
        assert_eq!(project_folder_name(r"C:\Users\x\dev\my_repo.v2"), "C--Users-x-dev-my-repo-v2");
        assert!(runs_giano("PowerShell", "giano item novo -p X"));
        assert!(!runs_giano("Bash", "cat giano.txt"));
        assert!(!runs_giano("Read", "giano"));
        assert_eq!(relative(r"C:\DEV\proj\src\x.rs", &cwd()), "src/x.rs");
        assert_eq!(relative(r"D:\other\x.rs", &cwd()), "D:/other/x.rs");
        assert_eq!(valid_mode("bypassPermissions"), "auto");
        assert_eq!(valid_mode("dontAsk"), "auto");
        assert_eq!(valid_mode(""), "auto");
        for m in MODES {
            assert_eq!(valid_mode(m), m);
        }
    }

    #[test]
    fn cited_items_go_along_and_come_back_as_codes() {
        let items = vec![
            ("MERC-3".to_string(), "# MERC-3 — Login\n\nTexto <b>".to_string()),
            ("MERC-4.1".to_string(), "# MERC-4.1 — Ajuste".to_string()),
        ];
        let msg = with_cited("  Veja estes  ", &items);
        assert!(msg.starts_with("Veja estes\n\n<giano-itens>\n"), "{msg}");
        assert!(msg.contains("<item codigo=\"MERC-4.1\">\n# MERC-4.1 — Ajuste\n</item>"));
        assert_eq!(split_cited(&msg), ("Veja estes".to_string(), vec!["MERC-3".to_string(), "MERC-4.1".to_string()]));
        assert_eq!(with_cited("só texto", &[]), "só texto");
        assert_eq!(split_cited("sem itens"), ("sem itens".to_string(), vec![]));
        let only = with_cited("", &items[..1]);
        assert!(only.starts_with(CITED_OPEN));
        let message = json!({"role": "user", "content": only});
        assert_eq!(split_cited(&user_text(&message).unwrap()), (String::new(), vec!["MERC-3".to_string()]));
    }

    #[test]
    fn cited_groups_go_along_and_come_back() {
        let group = CitedGroup { code: "G2".into(), name: "Checkout <novo> & rápido".into(), items: vec!["MERC-3".into(), "MERC-5".into()] };
        let items = vec![
            ("MERC-3".to_string(), "# MERC-3 — Login".to_string()),
            ("MERC-5".to_string(), "# MERC-5 — Busca".to_string()),
        ];
        let msg = with_cited_groups("Faça o grupo", &[group.clone()], &items);
        assert!(msg.contains("<grupo codigo=\"G2\" itens=\"MERC-3 MERC-5\">Checkout &lt;novo&gt; &amp; rápido</grupo>\n"), "{msg}");
        let (text, cited, groups) = split_cited_groups(&msg);
        assert_eq!(text, "Faça o grupo");
        assert_eq!(cited, ["MERC-3", "MERC-5"]);
        assert_eq!(groups, [group]);
        assert_eq!(split_cited_groups(&with_cited("x", &items)).2, []);
    }

    #[test]
    fn cited_paths_go_along_and_come_back() {
        let paths = vec![
            CitedPath { path: r"C:\Users\x\Meus  docs\spec <v2>.md".into(), folder: false },
            CitedPath { path: r"D:\dados".into(), folder: true },
        ];
        let items = vec![("MERC-3".to_string(), "# MERC-3 — Login".to_string())];
        let msg = with_cited_all("Compare", &[], &items, &paths);
        assert!(msg.contains("<caminho tipo=\"arquivo\">C:\\Users\\x\\Meus  docs\\spec &lt;v2&gt;.md</caminho>\n"), "{msg}");
        assert!(msg.contains("<caminho tipo=\"pasta\">D:\\dados</caminho>\n</giano-itens>"), "{msg}");
        let m = split_cited_all(&msg);
        assert_eq!((m.text.as_str(), m.cited.as_slice(), m.paths.as_slice()), ("Compare", &["MERC-3".to_string()][..], &paths[..]));
        // Only paths, nothing typed: still the user's message.
        let only = with_cited_all("", &[], &[], &paths[1..]);
        assert!(only.starts_with("<giano-itens>\nPastas e arquivos"), "{only}");
        assert!(!only.contains("Itens do Giano"));
        let message = json!({"role": "user", "content": only});
        let m = split_cited_all(&user_text(&message).unwrap());
        assert_eq!((m.text, m.cited, m.paths), (String::new(), vec![], paths[1..].to_vec()));
        // Checked on disk.
        let dir = std::env::temp_dir();
        assert!(CitedPath::of(dir.to_str().unwrap()).unwrap().folder);
        assert!(CitedPath::of(r"Z:\nao\existe\mesmo.txt").is_err());
        assert!(CitedPath::of("  ").is_err());
    }

    #[test]
    fn giano_tools_report_the_revision_of_the_answer() {
        let mut p = Parser::new(&cwd());
        let result = |id: &str, text: &str| {
            json!({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": id, "content": [{"type": "text", "text": text}]}]}}).to_string()
        };
        let call = |id: &str, name: &str, input: Json| {
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": id, "name": name, "input": input}]}}).to_string()
        };
        let end = r#"{"type":"result","subtype":"success","is_error":false,"usage":{}}"#;

        let out = p.line(&call("t1", "mcp__giano__listar_itens", json!({"texto": "login"})));
        match &out[0] {
            Out::Event(ChatEvent::Entry { entry: ChatEntry::Tool { summary, .. } }) => assert_eq!(summary, "“login”"),
            o => panic!("{o:?}"),
        }
        p.line(&result("t1", "MERC-1 · Login"));
        p.line(&call("t2", "mcp__giano__mudar_status", json!({"codigos": ["MERC-1", "MERC-2"], "status": "concluido"})));
        p.line(&result("t2", &json!({"mensagem": "ok", "revisao": 7, "revisao_do_chat": true}).to_string()));
        // A result of another tool with the same text does not count.
        p.line(&call("t3", "Bash", json!({"command": "echo"})));
        p.line(&result("t3", r#"{"revisao": 9, "revisao_do_chat": true}"#));
        match &p.line(end)[0] {
            Out::Event(ChatEvent::Result { used_giano, chat_revision, .. }) => assert_eq!((*used_giano, *chat_revision), (true, Some(7))),
            o => panic!("{o:?}"),
        }

        // Only reading, or the user's own open revision: nothing to close.
        p.line(&call("t4", "mcp__giano__editar_item", json!({"codigo": "MERC-1"})));
        p.line(&result("t4", &json!({"mensagem": "ok", "revisao": 8, "revisao_do_chat": false}).to_string()));
        match &p.line(end)[0] {
            Out::Event(ChatEvent::Result { used_giano, chat_revision, .. }) => assert_eq!((*used_giano, *chat_revision), (true, None)),
            o => panic!("{o:?}"),
        }

        // A group change (GIANO-22): no revision, but the app reloads the project.
        p.line(&call("t5", "mcp__giano__editar_grupo", json!({"grupo": "G1", "nome": "Novo"})));
        p.line(&result("t5", &json!({"mensagem": "ok", "recarregar": true}).to_string()));
        match &p.line(end)[0] {
            Out::Event(ChatEvent::Result { used_giano, chat_revision, .. }) => assert_eq!((*used_giano, *chat_revision), (true, None)),
            o => panic!("{o:?}"),
        }
        p.line(&call("t6", "mcp__giano__ver_grupo", json!({"grupo": "G1"})));
        p.line(&result("t6", "# G1 — Novo"));
        match &p.line(end)[0] {
            Out::Event(ChatEvent::Result { used_giano, .. }) => assert!(!*used_giano),
            o => panic!("{o:?}"),
        }
        assert_eq!(giano_summary(&json!({"codigos": ["MERC-1", "MERC-2"], "status": "concluido"})).unwrap(), "MERC-1, MERC-2 → concluido");
    }

    #[test]
    fn restart_requested_by_the_giano_tool_comes_with_the_end_of_the_answer() {
        let mut p = Parser::new(&cwd());
        let restart = json!({"mensagem": "Build pronto", "reinicio_giano": {
            "versao": "0.2.0", "commit": "abc1234+", "compilado_em": 1_800_000_000i64, "mensagem_ao_voltar": "Confira o chat"}});
        let result = |id: &str, text: &str| {
            json!({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": id, "content": [{"type": "text", "text": text}]}]}}).to_string()
        };
        let call = |id: &str, name: &str| {
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": id, "name": name, "input": {}}]}}).to_string()
        };
        let end = r#"{"type":"result","subtype":"success","is_error":false,"usage":{}}"#;
        // The same text from another tool is ignored.
        p.line(&call("t1", "Bash"));
        p.line(&result("t1", &restart.to_string()));
        match &p.line(end)[0] {
            Out::Event(ChatEvent::Result { restart, .. }) => assert!(restart.is_none()),
            o => panic!("{o:?}"),
        }
        p.line(&call("t2", "mcp__giano__reiniciar_giano"));
        p.line(&result("t2", &serde_json::to_string_pretty(&restart).unwrap()));
        match &p.line(end)[0] {
            Out::Event(ChatEvent::Result { restart: Some(r), .. }) => {
                assert_eq!((r.build.version.as_str(), r.build.commit.as_str(), r.build.built_at), ("0.2.0", "abc1234+", 1_800_000_000));
                assert_eq!(r.message.as_deref(), Some("Confira o chat"));
            }
            o => panic!("{o:?}"),
        }
        // Only once.
        match &p.line(end)[0] {
            Out::Event(ChatEvent::Result { restart, .. }) => assert!(restart.is_none()),
            o => panic!("{o:?}"),
        }
    }
}
