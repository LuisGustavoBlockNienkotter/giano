//! Service layer: business rules (revisions, notes, exports).
//!
//! [`Giano`] bundles the services over one database; the UI only talks to it, never to SQL:
//! `g.items().create(...)`, `g.notes().save(...)`, `g.exports().export_html(...)`.

pub mod chats;
pub mod demo;
pub mod exports;
pub mod formatting;
pub mod group_suggest;
pub mod groups;
pub mod items;
pub mod markdown;
pub mod notes;
pub mod projects;
pub mod repo;
pub mod search;
pub mod settings;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use chrono::NaiveDateTime;

use crate::config::{resolve_db_target, DbTarget};
use crate::db::{transfer, Database};
use crate::error::{Error, Result};

/// Source of "now" (local time). Tests use a fake one that advances one minute per call.
pub type Clock = Arc<dyn Fn() -> NaiveDateTime + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(|| chrono::Local::now().naive_local())
}

/// `2026-03-10T09:00:00` (Python's `isoformat(timespec="seconds")`).
pub fn iso(dt: NaiveDateTime) -> String {
    dt.format("%Y-%m-%dT%H:%M:%S").to_string()
}

pub struct Giano {
    pub(crate) db: Database,
    pub(crate) clock: Clock,
    /// The `ItemService::batch` in progress, if any (changes go into one revision).
    pub(crate) batch: Mutex<Option<items::BatchState>>,
    /// Where the database is (None when built from a `Database`, e.g. in tests).
    target: Option<DbTarget>,
}

impl Giano {
    pub fn new(db: Database, clock: Clock) -> Self {
        Giano { db, clock, batch: Mutex::new(None), target: None }
    }

    /// Open a database (`target`) or the configured one (`GIANO_DB`, Turso, the local
    /// default; see `config`).
    pub fn open(target: Option<&DbTarget>, clock: Clock) -> Result<Giano> {
        let target = match target {
            Some(t) => t.clone(),
            None => resolve_db_target()?,
        };
        let db = Database::open(&target.location, target.auth_token.as_deref())?;
        Ok(Giano { target: Some(target), ..Giano::new(db, clock) })
    }

    /// Another `Giano` over the same database, only for reading (`Database::open_reader`):
    /// the desktop app keeps a few to read while a write holds this one.
    pub fn open_reader(&self) -> Result<Giano> {
        let token = self.target.as_ref().and_then(|t| t.auth_token.as_deref());
        let db = self.db.open_reader(token)?;
        Ok(Giano { target: self.target.clone(), ..Giano::new(db, self.clock.clone()) })
    }

    /// Where the database is (to open the same one in another process: the MCP server).
    pub fn target(&self) -> Option<&DbTarget> {
        self.target.as_ref()
    }

    pub(crate) fn now(&self) -> NaiveDateTime {
        (self.clock)()
    }

    pub(crate) fn now_iso(&self) -> String {
        iso(self.now())
    }

    pub fn db(&self) -> &Database {
        &self.db
    }

    /// File path or Turso URL (never the token).
    pub fn db_location(&self) -> &str {
        self.db.location()
    }

    pub fn is_remote(&self) -> bool {
        self.db.is_remote()
    }

    pub fn projects(&self) -> projects::ProjectService<'_> {
        projects::ProjectService { g: self }
    }

    pub fn repo(&self) -> repo::RepoService<'_> {
        repo::RepoService { g: self }
    }

    pub fn chats(&self) -> chats::ChatService<'_> {
        chats::ChatService { g: self }
    }

    pub fn groups(&self) -> groups::GroupService<'_> {
        groups::GroupService { g: self }
    }

    pub fn items(&self) -> items::ItemService<'_> {
        items::ItemService { g: self }
    }

    pub fn notes(&self) -> notes::NoteService<'_> {
        notes::NoteService { g: self }
    }

    pub fn settings(&self) -> settings::SettingsService<'_> {
        settings::SettingsService { g: self }
    }

    pub fn search(&self) -> search::SearchService<'_> {
        search::SearchService { g: self }
    }

    pub fn exports(&self) -> exports::Exporter<'_> {
        exports::Exporter { g: self }
    }

    /// Copy all data of this database into `other`, which must be empty (e.g. the local file
    /// into a new Turso database). Returns rows per table.
    pub fn copy_to(&self, other: &Giano) -> Result<BTreeMap<String, usize>> {
        if !transfer::is_empty(&other.db)? {
            return Err(Error::validation(format!(
                "O banco de destino ({}) já tem dados; a cópia só é feita para um banco vazio.",
                other.db_location()
            )));
        }
        // The export folder is a setting of each computer, not of the shared database.
        let skip: &[&str] = if other.is_remote() { &[settings::EXPORT_DIR] } else { &[] };
        transfer::copy_all(&self.db, &other.db, skip)
    }
}
