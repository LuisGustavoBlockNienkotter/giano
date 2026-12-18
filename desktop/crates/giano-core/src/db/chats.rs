//! Repository: project_chats (Claude Code sessions linked to a project).

use crate::db::{Database, Row};
use crate::domain::ProjectChat;
use crate::error::Result;
use crate::params;

fn row(r: &Row, computer: &str) -> ProjectChat {
    let chat_computer: String = r.get("computer");
    ProjectChat {
        id: r.get("id"),
        project_id: r.get("project_id"),
        session_id: r.get("session_id"),
        title: r.get("title"),
        local: chat_computer.eq_ignore_ascii_case(computer),
        computer: chat_computer,
        cwd: r.get("cwd"),
        created_at: r.get("created_at"),
        last_activity_at: r.get("last_activity_at"),
        group_id: r.get("group_id"),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn insert(
    db: &Database,
    project_id: i64,
    session_id: &str,
    title: &str,
    computer: &str,
    cwd: &str,
    now: &str,
    group_id: Option<i64>,
) -> Result<i64> {
    Ok(db
        .execute(
            "INSERT INTO project_chats (project_id, session_id, title, computer, cwd, created_at, last_activity_at, group_id) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            params![project_id, session_id, title, computer, cwd, now, now, group_id],
        )?
        .last_insert_rowid)
}

pub fn get(db: &Database, id: i64, computer: &str) -> Result<Option<ProjectChat>> {
    Ok(db.query_one("SELECT * FROM project_chats WHERE id = ?", params![id])?.map(|r| row(&r, computer)))
}

/// Most recent activity first.
pub fn list(db: &Database, project_id: i64, computer: &str) -> Result<Vec<ProjectChat>> {
    Ok(db
        .query(
            "SELECT * FROM project_chats WHERE project_id = ? ORDER BY last_activity_at DESC, id DESC",
            params![project_id],
        )?
        .iter()
        .map(|r| row(r, computer))
        .collect())
}

pub fn touch(db: &Database, id: i64, now: &str) -> Result<()> {
    db.execute("UPDATE project_chats SET last_activity_at = ? WHERE id = ?", params![now, id])?;
    Ok(())
}

pub fn rename(db: &Database, id: i64, title: &str) -> Result<()> {
    db.execute("UPDATE project_chats SET title = ? WHERE id = ?", params![title, id])?;
    Ok(())
}

pub fn delete(db: &Database, id: i64) -> Result<()> {
    db.execute("DELETE FROM project_chats WHERE id = ?", params![id])?;
    Ok(())
}

/// Every linked session: session id → code of its project (one query).
pub fn linked_sessions(db: &Database) -> Result<std::collections::HashMap<String, String>> {
    Ok(db
        .query("SELECT c.session_id, p.code FROM project_chats c JOIN projects p ON p.id = c.project_id", params![])?
        .iter()
        .map(|r| (r.get("session_id"), r.get("code")))
        .collect())
}
