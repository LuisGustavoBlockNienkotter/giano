//! Giano desktop (Tauri 2). A thin layer: every command calls `giano-core` on a blocking
//! thread and returns plain data; the interface lives in `../src` (Svelte).

mod commands;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use tauri::Manager;

use giano_core::claude_session::Session;
use giano_core::config::{resolve_db_target, DbTarget};
use giano_core::self_update::{self, BuildInfo, Startup};
use giano_core::{system_clock, Giano};

/// Readers kept besides the writer.
const READERS: usize = 3;

/// What the status shows about the open database, readable without any connection's lock.
#[derive(Debug, Clone)]
pub struct DbInfo {
    pub location: String,
    pub remote: bool,
}

/// The open database (GIANO-15.2): one connection for everything that writes (transactions,
/// batches, exports that mark items, the demo, the push to Turso) and a few only for reading,
/// so opening an item, the timeline or a search never waits for a write or a slow export.
/// A `Giano` is used by one thread at a time (rusqlite and the Turso stream keep state), hence
/// one mutex per connection. On a local file the readers see the last commit (WAL); on Turso
/// each request outside a transaction is a stream of its own.
pub struct Db {
    writer: Mutex<Giano>,
    readers: Vec<Mutex<Giano>>,
    next: AtomicUsize,
    pub info: DbInfo,
}

impl Db {
    pub fn new(writer: Giano) -> Db {
        // A reader that cannot be opened (e.g. an in-memory database) only costs parallelism:
        // reads then use the writer.
        let readers = (0..READERS).map_while(|_| writer.open_reader().ok()).map(Mutex::new).collect();
        let info = DbInfo { location: writer.db_location().to_string(), remote: writer.is_remote() };
        Db { writer: Mutex::new(writer), readers, next: AtomicUsize::new(0), info }
    }

    pub fn writer(&self) -> MutexGuard<'_, Giano> {
        self.writer.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A free reader, or (all busy) the next one in turn; the writer when there are none.
    pub fn reader(&self) -> MutexGuard<'_, Giano> {
        if self.readers.is_empty() {
            return self.writer();
        }
        for r in &self.readers {
            if let Ok(guard) = r.try_lock() {
                return guard;
            }
        }
        let i = self.next.fetch_add(1, Ordering::Relaxed) % self.readers.len();
        self.readers[i].lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The open database. `None` when it could not be opened (e.g. Turso without internet): the
/// interface shows `error` and offers to retry or to use the local file.
pub struct AppState {
    /// Replaced only by connect/reconnect/use local; commands clone the `Arc` and run with it,
    /// so a command in progress ends with the database it started with.
    pub db: RwLock<Option<Arc<Db>>>,
    pub error: Mutex<Option<String>>,
    /// Cancel flag of the repository check running (pull + Claude), if any.
    pub repo_check: Mutex<Option<Arc<AtomicBool>>>,
    /// Cancel flag of "Sugerir grupos" (Claude) running, if any.
    pub group_suggest: Mutex<Option<Arc<AtomicBool>>>,
    /// Claude Code processes of the open chats, by chat id.
    pub chats: Mutex<HashMap<i64, Arc<Session>>>,
    /// When the session file of a chat was last seen by the app (read, or written by its own
    /// process): a later change was made outside the Giano.
    pub chat_seen: Mutex<HashMap<i64, u64>>,
    /// How the app was opened (project/chat to show after an update), taken once by the interface.
    pub startup: Mutex<Option<Startup>>,
    /// Cancel flag of the build of the Giano running ("Atualizar o Giano"), if any.
    pub giano_build: Mutex<Option<Arc<AtomicBool>>>,
}

impl AppState {
    /// The open database, if any (a short read lock).
    pub fn db(&self) -> Option<Arc<Db>> {
        self.db.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Switch to another database (`None` = none open).
    pub fn set_db(&self, g: Option<Giano>) {
        let db = g.map(|g| Arc::new(Db::new(g)));
        *self.db.write().unwrap_or_else(|e| e.into_inner()) = db;
    }

    fn open(target: Option<DbTarget>) -> (Option<Giano>, Option<String>) {
        let target = match target.map(Ok).unwrap_or_else(resolve_db_target) {
            Ok(t) => t,
            Err(e) => return (None, Some(e.to_string())),
        };
        match Giano::open(Some(&target), system_clock()) {
            Ok(g) => (Some(g), None),
            Err(e) => (None, Some(format!("Não foi possível abrir {}: {e}", target.location))),
        }
    }

    /// Replace the open database (`None` = the configured one).
    pub fn reopen(&self, target: Option<DbTarget>) {
        let (g, err) = AppState::open(target);
        self.set_db(g);
        *self.error.lock().unwrap_or_else(|e| e.into_inner()) = err;
    }
}

/// This build (`GIANO_COMMIT`/`GIANO_BUILT_AT` come from build.rs).
pub fn build_info() -> BuildInfo {
    BuildInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        commit: env!("GIANO_COMMIT").to_string(),
        built_at: env!("GIANO_BUILT_AT").parse().unwrap_or(0),
    }
}

/// `giano-desktop --versao`: print this build as JSON (read before installing a new build).
pub fn run_version() -> Option<i32> {
    if !std::env::args().any(|a| a == "--versao") {
        return None;
    }
    println!("{}", build_info().to_json());
    Some(0)
}

/// `giano-desktop --mcp --project <id> [--chat <id>]`: serve the Giano tools on stdin/stdout
/// for Claude Code (see `giano_core::mcp`). None = not this mode (open the app).
pub fn run_mcp() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();
    if !args.iter().any(|a| a == "--mcp") {
        return None;
    }
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).and_then(|v| v.parse::<i64>().ok());
    let Some(project_id) = value("--project") else {
        eprintln!("--mcp precisa de --project <id>");
        return Some(2);
    };
    let result = Giano::open(None, system_clock()).and_then(|g| {
        let stdin = std::io::stdin();
        giano_core::mcp::serve(&g, project_id, value("--chat"), Some(build_info()), stdin.lock(), std::io::stdout())
    });
    match result {
        Ok(()) => Some(0),
        Err(e) => {
            eprintln!("{e}");
            Some(1)
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    let startup = Startup::parse(&args);
    // Opened by an update: the old app is still closing (its window, its chats).
    if let Some(pid) = startup.wait_pid {
        self_update::wait_for_exit(pid, std::time::Duration::from_secs(30));
    }
    if let Ok(exe) = std::env::current_exe() {
        std::thread::spawn(move || self_update::delete_leftovers(&exe, "old"));
    }
    let (giano, error) = AppState::open(None);
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(AppState {
            db: RwLock::new(giano.map(|g| Arc::new(Db::new(g)))),
            error: Mutex::new(error),
            repo_check: Mutex::new(None),
            group_suggest: Mutex::new(None),
            chats: Mutex::new(HashMap::new()),
            chat_seen: Mutex::new(HashMap::new()),
            startup: Mutex::new((startup.project_id.is_some() || startup.updated).then_some(startup)),
            giano_build: Mutex::new(None),
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_status,
            commands::reconnect,
            commands::use_local_database,
            commands::meta,
            commands::list_projects,
            commands::create_project,
            commands::update_project,
            commands::set_project_auto_archive,
            commands::load_project,
            commands::get_item,
            commands::item_history,
            commands::item_timeline,
            commands::item_markdown,
            commands::all_tags,
            commands::create_item,
            commands::create_addendum,
            commands::update_item,
            commands::delete_item,
            commands::archive_item,
            commands::unarchive_item,
            commands::set_archived_many,
            commands::set_status_many,
            commands::set_control_date,
            commands::link_pr,
            commands::unlink_pr,
            commands::link_group_pr,
            commands::unlink_group_pr,
            commands::create_group,
            commands::update_group,
            commands::delete_group,
            commands::add_to_group,
            commands::remove_from_group,
            commands::reorder_group,
            commands::set_group_archived,
            commands::check_prs,
            commands::list_revisions,
            commands::open_revision,
            commands::close_revision,
            commands::diff,
            commands::list_notes,
            commands::get_note,
            commands::create_note,
            commands::save_note,
            commands::set_note_status,
            commands::delete_note,
            commands::note_links,
            commands::create_item_from_note,
            commands::search,
            commands::render_markdown,
            commands::highlight_css,
            commands::export_html,
            commands::export_claude,
            commands::get_settings,
            commands::set_export_dir,
            commands::set_claude_prompt,
            commands::turso_connect,
            commands::turso_disconnect,
            commands::turso_push_local,
            commands::create_demo,
            commands::repo_info,
            commands::link_repo,
            commands::unlink_repo,
            commands::list_repo_checks,
            commands::run_repo_check,
            commands::cancel_repo_check,
            commands::suggest_groups,
            commands::cancel_suggest_groups,
            commands::repo_files_exist,
            commands::open_repo_file,
            commands::set_local_setting,
            commands::open_path,
            commands::open_url,
            commands::reveal_path,
            commands::list_chats,
            commands::chat_history,
            commands::chat_send,
            commands::chat_permission,
            commands::chat_interrupt,
            commands::chat_set_mode,
            commands::chat_set_model,
            commands::chat_release,
            commands::chat_task_output,
            commands::rename_chat,
            commands::chat_sessions,
            commands::link_chats,
            commands::unlink_chat,
            commands::archive_chats,
            commands::startup_info,
            commands::giano_update_info,
            commands::release_info,
            commands::release_plan,
            commands::release_pull,
            commands::release_create,
            commands::build_giano,
            commands::cancel_giano_build,
            commands::restart_giano,
        ])
        .build(tauri::generate_context!())
        .expect("erro ao iniciar o Giano")
        .run(|app, event| {
            // A Claude Code process does not end with the app on Windows: end them.
            if let tauri::RunEvent::Exit = event {
                let state = app.state::<AppState>();
                let sessions: Vec<_> = state.chats.lock().unwrap_or_else(|e| e.into_inner()).drain().collect();
                for (_, s) in sessions {
                    s.kill();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    //! The database of the app (GIANO-15.2): reads do not wait for a write.

    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use giano_core::domain::{ItemData, ItemStatus};
    use giano_core::services::items::Archived;

    use super::*;

    fn temp_db(name: &str) -> (std::path::PathBuf, Db) {
        let dir = std::env::temp_dir().join(format!("giano-db-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let g = Giano::open(Some(&DbTarget::local(dir.join("test.db"))), system_clock()).unwrap();
        (dir, Db::new(g))
    }

    fn item(title: &str) -> ItemData {
        ItemData::new(title)
    }

    #[test]
    fn a_read_does_not_wait_for_a_write_in_progress() {
        let (dir, db) = temp_db("hold");
        let db = Arc::new(db);
        assert_eq!(db.readers.len(), READERS);
        let project = db.writer().projects().create("MERC", "Mercurius", "").unwrap();
        let first = db.writer().items().create(project.id, &item("A"), None).unwrap();
        // A write holds the writer: a transaction stopped in the middle (after writing).
        let (started_tx, started) = mpsc::channel();
        let (release, release_rx) = mpsc::channel::<()>();
        let writer_db = db.clone();
        let writer = std::thread::spawn(move || {
            let g = writer_db.writer();
            g.db()
                .transaction(|| {
                    g.items().set_status(first.item_id, ItemStatus::Approved)?;
                    started_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    Ok(())
                })
                .unwrap();
        });
        started.recv().unwrap();
        // Meanwhile a reader answers right away, with the last commit.
        let start = Instant::now();
        let items = db.reader().items().list_items(project.id, None, Archived::Any).unwrap();
        assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
        assert_eq!(items[0].data.status, ItemStatus::Open);
        // The status needs no connection.
        assert!(!db.info.remote);
        release.send(()).unwrap();
        writer.join().unwrap();
        let items = db.reader().items().list_items(project.id, None, Archived::Any).unwrap();
        assert_eq!(items[0].data.status, ItemStatus::Approved);
        // A reader never writes (a command classified wrong fails instead).
        let err = db.reader().items().create(project.id, &item("B"), None).unwrap_err();
        assert!(err.to_string().contains("readonly"), "{err}");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn readers_and_the_writer_in_parallel() {
        let (dir, db) = temp_db("parallel");
        let db = Arc::new(db);
        let project = db.writer().projects().create("MERC", "Mercurius", "").unwrap();
        let ids: Vec<i64> =
            (0..5).map(|i| db.writer().items().create(project.id, &item(&format!("I{i}")), None).unwrap().item_id).collect();
        let mut threads = Vec::new();
        for _ in 0..3 {
            let db = db.clone();
            threads.push(std::thread::spawn(move || {
                for _ in 0..40 {
                    let items = db.reader().items().list_items(project.id, None, Archived::No).unwrap();
                    assert_eq!(items.len(), 5);
                }
            }));
        }
        let writer_db = db.clone();
        threads.push(std::thread::spawn(move || {
            for i in 0..20 {
                let status = if i % 2 == 0 { ItemStatus::Approved } else { ItemStatus::Open };
                writer_db.writer().items().set_status_many(&ids, status, None).unwrap();
            }
        }));
        for t in threads {
            t.join().unwrap();
        }
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }
}
