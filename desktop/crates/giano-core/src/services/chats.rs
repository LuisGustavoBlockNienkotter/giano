//! Chats of a project (desktop app): Claude Code sessions linked to the project.
//!
//! Only the link lives in the database (`project_chats`, shared). The conversation is the
//! Claude Code session file of the computer that ran it, so a chat of another computer is
//! listed but cannot be opened here. A chat started from the Giano runs in the project's
//! repository folder (`config::repo_path`). See `claude_session` for the process.

use std::path::PathBuf;

use crate::config;
use crate::db::{chats as repo, projects as projects_repo};
use crate::domain::{Project, ProjectChat};
use crate::error::{Error, Result};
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

    /// Link a new session to the project (its title comes from the first message).
    pub fn create(&self, project_id: i64, session_id: &str, first_message: &str, cwd: &str) -> Result<ProjectChat> {
        self.project(project_id)?;
        let now = self.g.now_iso();
        let id = repo::insert(
            &self.g.db,
            project_id,
            session_id,
            &title_from(first_message),
            &config::computer_name(),
            cwd,
            &now,
        )?;
        self.get(id)
    }

    /// A message was sent: the chat goes to the top of the list.
    pub fn touch(&self, chat_id: i64) -> Result<()> {
        repo::touch(&self.g.db, chat_id, &self.g.now_iso())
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
