//! `ProjectChat`: a Claude Code session linked to a project (desktop app).
//!
//! Only the link is stored (`project_chats`); the conversation stays in the Claude Code
//! session file of the computer that ran it (`computer`, `cwd`).

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectChat {
    pub id: i64,
    pub project_id: i64,
    /// Claude Code session id (`claude --resume <id>`).
    pub session_id: String,
    pub title: String,
    /// Computer where the session lives (`config::computer_name`).
    pub computer: String,
    /// Folder the session runs in (Claude Code keeps its sessions by folder).
    pub cwd: String,
    pub created_at: String,
    pub last_activity_at: String,
    /// The group this chat develops ("Desenvolver grupo", GIANO-18.2); reopened from the group.
    pub group_id: Option<i64>,
    /// When the chat was archived (GIANO-21: out of the sidebar, only in the Giano); None = active.
    pub archived_at: Option<String>,
    /// The model chosen for this chat (GIANO-29, `--model`); None = Claude Code's default.
    pub model: Option<String>,
    /// The session is on this computer (it can be opened and continued here).
    pub local: bool,
}
