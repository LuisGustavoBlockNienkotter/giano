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
        archived_at: r.get("archived_at"),
        model: r.get("model"),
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

/// The chats with these ids (one query; missing ones are left out).
pub fn get_many(db: &Database, ids: &[i64], computer: &str) -> Result<Vec<ProjectChat>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let marks = vec!["?"; ids.len()].join(", ");
    let values: Vec<crate::db::Value> = ids.iter().map(|&id| id.into()).collect();
    Ok(db
        .query(&format!("SELECT * FROM project_chats WHERE id IN ({marks})"), &values)?
        .iter()
        .map(|r| row(r, computer))
        .collect())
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

/// New activity: also unarchives the chat (a message sent in an archived chat, GIANO-21).
pub fn touch(db: &Database, id: i64, now: &str) -> Result<()> {
    db.execute("UPDATE project_chats SET last_activity_at = ?, archived_at = NULL WHERE id = ?", params![now, id])?;
    Ok(())
}

/// Archive (`Some(now)`) or unarchive (`None`) chats: one statement.
pub fn set_archived(db: &Database, ids: &[i64], archived_at: Option<&str>) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let marks = vec!["?"; ids.len()].join(", ");
    let mut values: Vec<crate::db::Value> = vec![archived_at.into()];
    values.extend(ids.iter().map(|&id| id.into()));
    db.execute(&format!("UPDATE project_chats SET archived_at = ? WHERE id IN ({marks})"), &values)?;
    Ok(())
}

/// The chat's model (GIANO-29); None = the default.
pub fn set_model(db: &Database, id: i64, model: Option<&str>) -> Result<()> {
    db.execute("UPDATE project_chats SET model = ? WHERE id = ?", params![model, id])?;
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

/// A session already linked: its chat, the code of its project, archived or not.
#[derive(Debug, Clone)]
pub struct LinkedSession {
    pub chat_id: i64,
    pub code: String,
    pub archived: bool,
}

/// Every linked session: session id → its chat (one query).
pub fn linked_sessions(db: &Database) -> Result<std::collections::HashMap<String, LinkedSession>> {
    Ok(db
        .query(
            "SELECT c.id, c.session_id, c.archived_at, p.code FROM project_chats c JOIN projects p ON p.id = c.project_id",
            params![],
        )?
        .iter()
        .map(|r| {
            let archived: Option<String> = r.get("archived_at");
            (r.get("session_id"), LinkedSession { chat_id: r.get("id"), code: r.get("code"), archived: archived.is_some() })
        })
        .collect())
}
