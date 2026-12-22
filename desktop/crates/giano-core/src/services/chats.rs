//! Chats of a project (desktop app): Claude Code sessions linked to the project.
//!
//! Only the link lives in the database (`project_chats`, shared). The conversation is the
//! Claude Code session file of the computer that ran it, so a chat of another computer is
//! listed but cannot be opened here. A chat started from the Giano runs in the project's
//! repository folder (`config::repo_path`). See `claude_session` for the process.

use std::path::PathBuf;

use serde::Serialize;

use crate::claude_session::{CitedGroup, SessionInfo};
use crate::config;
use crate::db::{chats as repo, groups as groups_repo, projects as projects_repo};
use crate::domain::{Project, ProjectChat};
use crate::error::{Error, Result};
use crate::services::formatting::item_preview;
use crate::services::Giano;

const TITLE_CHARS: usize = 60;

pub struct ChatService<'g> {
    pub(crate) g: &'g Giano,
}

/// What a new chat needs: the project and the folder it runs in.
#[derive(Debug, Clone)]
pub struct NewChatPlan {
    pub project: Project,
    pub cwd: PathBuf,
}

/// A session of this computer offered to be linked to a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionChoice {
    #[serde(flatten)]
    pub session: SessionInfo,
    /// Code of the project the session is already linked to (it can't join another one).
    pub linked_to: Option<String>,
    /// Its chat when it is already linked (GIANO-21: an archived one is offered to unarchive).
    pub chat_id: Option<i64>,
    /// The linked chat is archived.
    pub archived: bool,
}

impl<'g> ChatService<'g> {
    fn project(&self, project_id: i64) -> Result<Project> {
        projects_repo::get(&self.g.db, project_id)?.ok_or_else(|| Error::validation("Projeto não encontrado."))
    }

    pub fn list(&self, project_id: i64) -> Result<Vec<ProjectChat>> {
        repo::list(&self.g.db, project_id, &config::computer_name())
    }

    pub fn get(&self, chat_id: i64) -> Result<ProjectChat> {
        repo::get(&self.g.db, chat_id, &config::computer_name())?
            .ok_or_else(|| Error::validation("Chat não encontrado (foi desvinculado?)."))
    }

    /// A new chat runs in the repository of the project on this computer.
    pub fn new_chat_plan(&self, project_id: i64) -> Result<NewChatPlan> {
        let project = self.project(project_id)?;
        if !project.active {
            return Err(Error::validation(format!("O projeto {} está arquivado.", project.code)));
        }
        let cwd = self.g.repo().require_path(&project)?;
        Ok(NewChatPlan { project, cwd })
    }

    /// An existing chat to continue here: it must be of this computer and its folder must
    /// still exist. Returns the chat and its project.
    pub fn resume_plan(&self, chat_id: i64) -> Result<(ProjectChat, Project)> {
        let chat = self.get(chat_id)?;
        if !chat.local {
            return Err(Error::validation(format!(
                "Este chat é do computador {}: a conversa só existe lá.",
                chat.computer
            )));
        }
        if !PathBuf::from(&chat.cwd).is_dir() {
            return Err(Error::validation(format!("A pasta do chat não existe mais: {}", chat.cwd)));
        }
        let project = self.project(chat.project_id)?;
        Ok((chat, project))
    }

    /// Link a new session to the project (its title comes from the first message), and to
    /// `group_id` when it develops a group (GIANO-18.2).
    pub fn create(
        &self,
        project_id: i64,
        session_id: &str,
        first_message: &str,
        cwd: &str,
        group_id: Option<i64>,
    ) -> Result<ProjectChat> {
        self.project(project_id)?;
        if let Some(gid) = group_id {
            let group = self.g.groups().require(gid)?;
            if group.project_id != project_id {
                return Err(Error::validation("O grupo não é deste projeto."));
            }
        }
        let now = self.g.now_iso();
        let id = repo::insert(
            &self.g.db,
            project_id,
            session_id,
            &title_from(first_message),
            &config::computer_name(),
            cwd,
            &now,
            group_id,
        )?;
        self.get(id)
    }

    /// Sessions found on this computer (`claude_session::list_sessions`, read without holding
    /// the database), each with the project it is already linked to.
    pub fn choices(&self, sessions: Vec<SessionInfo>) -> Result<Vec<SessionChoice>> {
        let linked = repo::linked_sessions(&self.g.db)?;
        Ok(sessions
            .into_iter()
            .map(|s| {
                let l = linked.get(&s.session_id);
                SessionChoice {
                    linked_to: l.map(|l| l.code.clone()),
                    chat_id: l.map(|l| l.chat_id),
                    archived: l.is_some_and(|l| l.archived),
                    session: s,
                }
            })
            .collect())
    }

    /// The folder whose sessions are suggested for a project: its repository on this computer.
    pub fn suggestions_folder(&self, project_id: i64) -> Result<PathBuf> {
        let project = self.project(project_id)?;
        self.g.repo().require_path(&project)
    }

    /// Link existing sessions of this computer to the project, all or nothing. A session
    /// belongs to one project only. Their last activity is the session's own.
    pub fn link(&self, project_id: i64, sessions: &[SessionInfo]) -> Result<Vec<ProjectChat>> {
        let project = self.project(project_id)?;
        if !project.active {
            return Err(Error::validation(format!("O projeto {} está arquivado.", project.code)));
        }
        if sessions.is_empty() {
            return Err(Error::validation("Escolha ao menos um chat."));
        }
        self.g.db.transaction(|| {
            let linked = repo::linked_sessions(&self.g.db)?;
            let computer = config::computer_name();
            let now = self.g.now_iso();
            let mut ids = Vec::new();
            for s in sessions {
                if let Some(l) = linked.get(&s.session_id) {
                    let code = &l.code;
                    return Err(Error::validation(if *code == project.code && l.archived {
                        format!("O chat “{}” já está neste projeto (arquivado): desarquive-o.", s.title)
                    } else if *code == project.code {
                        format!("O chat “{}” já está neste projeto.", s.title)
                    } else {
                        format!("O chat “{}” já está no projeto {code}.", s.title)
                    }));
                }
                let id = repo::insert(&self.g.db, project_id, &s.session_id, &s.title, &computer, &s.cwd, &now, None)?;
                repo::touch(&self.g.db, id, &s.last_activity_at)?;
                ids.push(id);
            }
            ids.iter().map(|&id| self.get(id)).collect()
        })
    }

    /// The items cited in a message, `(code, Markdown)` with their current content (same text
    /// as "Copiar"), in the order given. Only items of the project.
    pub fn cited(&self, project_id: i64, item_ids: &[i64]) -> Result<Vec<(String, String)>> {
        Ok(self.cited_with_groups(project_id, item_ids, &[])?.1)
    }

    /// `cited` plus the groups cited with `@G1` (GIANO-18.4): each group brings its items not
    /// archived, in the group's order, after the items cited one by one (an item cited twice
    /// goes once). Returns the groups (with the codes of the items that went) and the items.
    pub fn cited_with_groups(
        &self,
        project_id: i64,
        item_ids: &[i64],
        group_ids: &[i64],
    ) -> Result<(Vec<CitedGroup>, Vec<(String, String)>)> {
        let items = self.g.items();
        let mut seen = std::collections::HashMap::<i64, String>::new();
        let mut out = Vec::new();
        let mut add = |id: i64, from_group: bool| -> Result<Option<String>> {
            if let Some(code) = seen.get(&id) {
                return Ok(Some(code.clone()));
            }
            let v = items.get(id, None)?.filter(|v| v.project_id == project_id);
            let Some(v) = v else {
                if from_group {
                    return Ok(None);
                }
                return Err(Error::validation("Um item citado não existe mais neste projeto."));
            };
            if from_group && v.data.archived {
                return Ok(None);
            }
            let original = items.parent(&v, None)?;
            let addenda = if v.is_addendum() { Vec::new() } else { items.addenda(&v, None)? };
            let code = v.code();
            out.push((code.clone(), item_preview(&v, None, original.as_ref(), &addenda)));
            seen.insert(id, code.clone());
            Ok(Some(code))
        };
        for &id in item_ids {
            add(id, false)?;
        }
        let mut groups = Vec::new();
        for &gid in group_ids {
            let group = groups_repo::get(&self.g.db, gid)?
                .filter(|g| g.project_id == project_id)
                .ok_or_else(|| Error::validation("Um grupo citado não existe mais neste projeto."))?;
            if groups.iter().any(|g: &CitedGroup| g.code == group.code) {
                continue;
            }
            let mut codes = Vec::new();
            for id in group.item_ids() {
                if let Some(code) = add(id, true)? {
                    codes.push(code);
                }
            }
            groups.push(CitedGroup { code: group.code, name: group.name, items: codes });
        }
        Ok((groups, out))
    }

    /// Archive (`archived`) or unarchive chats of a project (GIANO-21), all in one `UPDATE`.
    /// Only the Giano's list: the Claude Code session is not touched. Returns them updated.
    pub fn set_archived(&self, chat_ids: &[i64], archived: bool) -> Result<Vec<ProjectChat>> {
        if chat_ids.is_empty() {
            return Err(Error::validation("Escolha ao menos um chat."));
        }
        let mut ids = chat_ids.to_vec();
        ids.sort_unstable();
        ids.dedup();
        let mut chats = repo::get_many(&self.g.db, &ids, &config::computer_name())?;
        if chats.len() != ids.len() {
            return Err(Error::validation("Chat não encontrado (foi desvinculado?)."));
        }
        if chats.iter().any(|c| c.project_id != chats[0].project_id) {
            return Err(Error::validation("Os chats não são do mesmo projeto."));
        }
        let now = self.g.now_iso();
        let changed: Vec<i64> =
            chats.iter().filter(|c| c.archived_at.is_some() != archived).map(|c| c.id).collect();
        repo::set_archived(&self.g.db, &changed, archived.then_some(now.as_str()))?;
        for c in &mut chats {
            if changed.contains(&c.id) {
                c.archived_at = archived.then(|| now.clone());
            }
        }
        Ok(chats)
    }

    /// A message was sent: the chat goes to the top of the list (and leaves the archived ones).
    pub fn touch(&self, chat_id: i64) -> Result<()> {
        repo::touch(&self.g.db, chat_id, &self.g.now_iso())
    }

    /// The model of the chat (GIANO-29): a Claude Code model name or alias (`opus`,
    /// `claude-sonnet-...`); `None`, "" or "default" = Claude Code's default.
    pub fn set_model(&self, chat_id: i64, model: Option<&str>) -> Result<ProjectChat> {
        let model = valid_model(model)?;
        self.get(chat_id)?;
        repo::set_model(&self.g.db, chat_id, model.as_deref())?;
        self.get(chat_id)
    }

    pub fn rename(&self, chat_id: i64, title: &str) -> Result<ProjectChat> {
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        if title.is_empty() {
            return Err(Error::validation("Informe o título do chat."));
        }
        self.get(chat_id)?;
        repo::rename(&self.g.db, chat_id, &title)?;
        self.get(chat_id)
    }

    /// Remove the chat from the project. The Claude Code session is not touched.
    pub fn unlink(&self, chat_id: i64) -> Result<()> {
        self.get(chat_id)?;
        repo::delete(&self.g.db, chat_id)
    }
}

/// Title of a new chat: the first line of the first message, shortened.
/// A model value as Claude Code takes it (`--model`, `set_model`): None = the default.
pub fn valid_model(model: Option<&str>) -> Result<Option<String>> {
    let model = model.map(str::trim).filter(|m| !m.is_empty() && *m != "default");
    match model {
        None => Ok(None),
        Some(m) if m.len() <= 100 && m.chars().all(|c| c.is_ascii_alphanumeric() || "-._[]:".contains(c)) => Ok(Some(m.to_string())),
        Some(m) => Err(Error::validation(format!("Modelo inválido: {m}"))),
    }
}

pub fn title_from(message: &str) -> String {
    let line = message.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        return "Chat".to_string();
    }
    if line.chars().count() <= TITLE_CHARS {
        return line;
    }
    let mut t: String = line.chars().take(TITLE_CHARS).collect();
    if let Some(cut) = t.rfind(' ').filter(|&i| i > TITLE_CHARS / 2) {
        t.truncate(cut);
    }
    format!("{}…", t.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        assert_eq!(title_from("\n  Criar o item   de login \nresto"), "Criar o item de login");
        assert_eq!(title_from("   "), "Chat");
        let long = "palavra ".repeat(20);
        let t = title_from(&long);
        assert!(t.ends_with('…') && t.chars().count() <= TITLE_CHARS + 1, "{t}");
    }
}
