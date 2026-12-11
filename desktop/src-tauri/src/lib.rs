//! Giano desktop (Tauri 2). A thin layer: every command calls `giano-core` on a blocking
//! thread and returns plain data; the interface lives in `../src` (Svelte).

mod commands;

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use tauri::Manager;

use giano_core::claude_session::Session;
use giano_core::config::{resolve_db_target, DbTarget};
use giano_core::self_update::{self, BuildInfo, Startup};
use giano_core::{system_clock, Giano};

/// The open database. `None` when it could not be opened (e.g. Turso without internet): the
/// interface shows `error` and offers to retry or to use the local file.
pub struct AppState {
    pub giano: Mutex<Option<Giano>>,
    pub error: Mutex<Option<String>>,
    /// Cancel flag of the repository check running (pull + Claude), if any.
    pub repo_check: Mutex<Option<Arc<AtomicBool>>>,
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
        *self.giano.lock().unwrap_or_else(|e| e.into_inner()) = g;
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
            giano: Mutex::new(giano),
            error: Mutex::new(error),
            repo_check: Mutex::new(None),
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
            commands::chat_release,
            commands::chat_task_output,
            commands::rename_chat,
            commands::chat_sessions,
            commands::link_chats,
            commands::unlink_chat,
            commands::startup_info,
            commands::giano_update_info,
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
