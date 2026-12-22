//! Tauri commands. Arguments arrive in camelCase from JavaScript (`projectId`) and are
//! snake_case here. Errors reach the interface as `{ kind, message }`.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_opener::OpenerExt;

use giano_core::config::{self, DbTarget, DEFAULT_CLAUDE_PROMPT};
use giano_core::db::notes::NoteFilter;
use giano_core::domain::{
    Choice, GroupData, GroupStatus, ItemData, ItemGroup, ItemStatus, ItemType, ItemView, Note, NoteStatus, Priority,
    Project, Revision, RevisionDiff, TimelineEntry, GROUP_COLORS,
};
use giano_core::services::group_suggest::{self, GroupSuggestions};
use giano_core::services::groups::{GroupAddResult, NewGroup};
use giano_core::claude_cli;
use giano_core::claude_session::{self, ChatEntry, ChatEvent, Decision, PermissionRequest, Session, StartOptions};
use giano_core::domain::{ProjectChat, RepoCheck};
use giano_core::services::exports::{ClaudeOptions, HtmlOptions};
use giano_core::services::repo::{self as repo_service, Analysis, RepoInfo};
use giano_core::services::formatting::{diff_markdown, item_preview};
use giano_core::services::items::{Archived, GroupPrLinkResult, PrLinkResult};
use giano_core::services::markdown;
use giano_core::services::notes::NoteInput;
use giano_core::services::search::SearchHit;
use giano_core::release;
use giano_core::self_update::{self, BuildInfo, Startup};
use giano_core::{system_clock, Giano};

use crate::AppState;

// ---------------------------------------------------------------------------
// Errors and the blocking runner
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct CmdError {
    /// `validation` (refused, message for the user), `unavailable` (Turso offline),
    /// `conflict` (changed elsewhere), `closed` (no database), `internal`.
    kind: &'static str,
    message: String,
}

impl CmdError {
    fn new(kind: &'static str, message: impl Into<String>) -> Self {
        CmdError { kind, message: message.into() }
    }
}

impl From<giano_core::Error> for CmdError {
    fn from(e: giano_core::Error) -> Self {
        let kind = match &e {
            giano_core::Error::Validation(_) => "validation",
            giano_core::Error::Unavailable(_) => "unavailable",
            _ => "internal",
        };
        CmdError::new(kind, e.to_string())
    }
}

type CmdResult<T> = Result<T, CmdError>;

/// Run `f` with the WRITER of the open database on a blocking thread (SQLite and Turso calls
/// block): everything that may write. Writes run one at a time; reads (`read`) do not wait.
async fn run<T, F>(app: &AppHandle, f: F) -> CmdResult<T>
where
    T: Send + 'static,
    F: FnOnce(&Giano) -> CmdResult<T> + Send + 'static,
{
    let db = open_db(app)?;
    tauri::async_runtime::spawn_blocking(move || f(&db.writer()))
        .await
        .map_err(|e| CmdError::new("internal", e.to_string()))?
}

/// Like `run`, with a READER: only for commands that never write (a reader of a local file is
/// `query_only`, so a write by mistake fails). It sees the last commit.
async fn read<T, F>(app: &AppHandle, f: F) -> CmdResult<T>
where
    T: Send + 'static,
    F: FnOnce(&Giano) -> CmdResult<T> + Send + 'static,
{
    let db = open_db(app)?;
    tauri::async_runtime::spawn_blocking(move || f(&db.reader()))
        .await
        .map_err(|e| CmdError::new("internal", e.to_string()))?
}

fn open_db(app: &AppHandle) -> CmdResult<Arc<crate::Db>> {
    app.state::<AppState>().db().ok_or_else(|| CmdError::new("closed", "Nenhum banco de dados aberto."))
}

/// Like `run`, for the commands that change which database is open.
async fn blocking<T, F>(f: F) -> CmdResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> CmdResult<T> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| CmdError::new("internal", e.to_string()))?
}

#[derive(Clone, Serialize)]
struct ProgressEvent {
    task: String,
    done: usize,
    total: usize,
}

fn emit_progress(app: &AppHandle, task: &str, done: usize, total: usize) {
    let _ = app.emit("progress", ProgressEvent { task: task.into(), done, total });
}

// ---------------------------------------------------------------------------
// Database / app status
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct AppStatus {
    open: bool,
    error: Option<String>,
    location: Option<String>,
    remote: bool,
    /// Turso configured on this computer (even if it could not be reached).
    turso_configured: bool,
    turso_url: Option<String>,
    turso_source: String,
    local_path: String,
    config_path: String,
    version: &'static str,
    /// This build (commit and when it was compiled).
    build: BuildInfo,
}

/// Never waits for a connection: what it shows of the database was kept when it was opened.
fn status(state: &AppState) -> AppStatus {
    let info = state.db().map(|db| db.info.clone());
    let turso = config::turso_target().ok().flatten();
    AppStatus {
        open: info.is_some(),
        error: state.error.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        location: info.as_ref().map(|i| i.location.clone()),
        remote: info.as_ref().is_some_and(|i| i.remote),
        turso_configured: turso.is_some(),
        turso_url: turso.map(|t| t.location),
        turso_source: config::turso_source(),
        local_path: config::default_db_path().display().to_string(),
        config_path: config::config_path().display().to_string(),
        version: env!("CARGO_PKG_VERSION"),
        build: crate::build_info(),
    }
}

#[tauri::command]
pub async fn app_status(app: AppHandle) -> CmdResult<AppStatus> {
    blocking(move || Ok(status(&app.state::<AppState>()))).await
}

/// Open the configured database again (after a network failure, for instance).
#[tauri::command]
pub async fn reconnect(app: AppHandle) -> CmdResult<AppStatus> {
    blocking(move || {
        let state = app.state::<AppState>();
        state.reopen(None);
        Ok(status(&state))
    })
    .await
}

/// Use the local file of this computer for this session (Turso stays configured).
#[tauri::command]
pub async fn use_local_database(app: AppHandle) -> CmdResult<AppStatus> {
    blocking(move || {
        let state = app.state::<AppState>();
        state.reopen(Some(DbTarget::local(config::default_db_path())));
        Ok(status(&state))
    })
    .await
}

#[derive(Serialize)]
pub struct ChoiceMeta {
    value: &'static str,
    label: &'static str,
    plural: Option<&'static str>,
}

#[derive(Serialize)]
pub struct Meta {
    item_types: Vec<ChoiceMeta>,
    priorities: Vec<ChoiceMeta>,
    statuses: Vec<ChoiceMeta>,
    note_statuses: Vec<ChoiceMeta>,
    /// Automatic archiving deadlines of a project (GIANO-4): days (`None` = off) and label.
    auto_archive: Vec<AutoArchiveMeta>,
    /// The fixed palette of the groups (GIANO-18): key and label, in order.
    group_colors: Vec<ChoiceMeta>,
    /// The derived status of a group.
    group_statuses: Vec<ChoiceMeta>,
}

#[derive(Serialize)]
pub struct AutoArchiveMeta {
    days: Option<i64>,
    label: &'static str,
}

fn choices<T: Choice>() -> Vec<ChoiceMeta> {
    T::ALL.iter().map(|c| ChoiceMeta { value: c.value(), label: c.label(), plural: None }).collect()
}

/// Enum values and their Portuguese labels (one source of truth: the core).
#[tauri::command]
pub fn meta() -> Meta {
    Meta {
        item_types: ItemType::ALL
            .iter()
            .map(|t| ChoiceMeta { value: t.value(), label: t.label(), plural: Some(t.plural()) })
            .collect(),
        priorities: choices::<Priority>(),
        statuses: choices::<ItemStatus>(),
        note_statuses: choices::<NoteStatus>(),
        auto_archive: giano_core::domain::AUTO_ARCHIVE_OPTIONS
            .iter()
            .map(|(days, label)| AutoArchiveMeta { days: *days, label })
            .collect(),
        group_colors: GROUP_COLORS.iter().map(|(value, label)| ChoiceMeta { value, label, plural: None }).collect(),
        group_statuses: choices::<GroupStatus>(),
    }
}

// ---------------------------------------------------------------------------
// Projects
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_projects(app: AppHandle) -> CmdResult<Vec<Project>> {
    read(&app, |g| Ok(g.projects().list(true)?)).await
}

#[tauri::command]
pub async fn create_project(app: AppHandle, code: String, name: String, description: String) -> CmdResult<Project> {
    run(&app, move |g| Ok(g.projects().create(&code, &name, &description)?)).await
}

#[tauri::command]
pub async fn update_project(
    app: AppHandle,
    id: i64,
    code: String,
    name: String,
    description: String,
    active: bool,
) -> CmdResult<Project> {
    run(&app, move |g| {
        let before = g.projects().get(id)?;
        let project = g.projects().update(id, &code, &name, &description, active)?;
        // The repository folder on this computer is kept by code (config.json): it follows.
        if let Some(before) = before {
            config::rename_repo_path(&before.code, &project.code)?;
        }
        Ok(project)
    })
    .await
}

/// Set how long a done item stays in the list before it is archived automatically
/// (`None` = off). The next `load_project` applies it.
#[tauri::command]
pub async fn set_project_auto_archive(app: AppHandle, id: i64, days: Option<i64>) -> CmdResult<Project> {
    run(&app, move |g| Ok(g.projects().set_auto_archive_days(id, days)?)).await
}

#[derive(Serialize)]
pub struct ProjectView {
    project: Project,
    latest_rev: i64,
    rev: i64,
    revision: Option<Revision>,
    /// Every item at `rev`, archived ones included (the interface splits list/archive and
    /// finds originals/addenda here, without more round trips).
    items: Vec<ItemView>,
    /// Pull requests linked to the items, by item id (not versioned: the same at every revision).
    prs: std::collections::BTreeMap<i64, Vec<giano_core::domain::ItemPr>>,
    /// Their summary per item (the list's indicator and the "PR mergeado" filter).
    pr_summary: std::collections::BTreeMap<i64, giano_core::domain::PrSummary>,
    /// Codes of the items archived automatically by this load (GIANO-4): a toast.
    auto_archived: Vec<String>,
    /// The groups archived with them (GIANO-18.3), `G1 · nome`.
    auto_archived_groups: Vec<String>,
    /// The groups of the project with their members (GIANO-18; not versioned: the same at
    /// every revision). One query.
    groups: Vec<ItemGroup>,
    /// The PRs linked to each group (GIANO-18.2), by group id; their items show them in `prs`
    /// too. Read by the same query as `prs`.
    group_prs: std::collections::BTreeMap<i64, Vec<giano_core::domain::ItemPr>>,
}

#[tauri::command]
pub async fn load_project(app: AppHandle, project_id: i64, rev: Option<i64>) -> CmdResult<ProjectView> {
    let project = read(&app, move |g| {
        g.projects().get(project_id)?.ok_or_else(|| CmdError::new("validation", "Projeto não encontrado."))
    })
    .await?;
    // Automatic archiving (GIANO-4) runs when the current list is shown (open, F5): a reader
    // finds the due items (one query when the project has a deadline, none otherwise) and the
    // writer is only taken when there are some.
    // The turn of the day (GIANO-23): an open revision of an earlier day closes (or restarts,
    // empty). A reader checks it (one query); the writer only when it is due.
    if rev.is_none() && read(&app, move |g| Ok(g.items().day_turned(project_id)?)).await? {
        run(&app, move |g| Ok(g.items().roll_day(project_id)?)).await?;
    }
    let (auto_archived, auto_archived_groups) = if rev.is_none() {
        let p = project.clone();
        let due = read(&app, move |g| Ok(!g.items().auto_archive_due(&p)?.is_empty())).await?;
        if due {
            let p = project.clone();
            run(&app, move |g| {
                let r = g.items().auto_archive_all(&p)?;
                Ok((
                    r.items.iter().map(|v| v.code()).collect::<Vec<_>>(),
                    r.groups.iter().map(|x| format!("{} · {}", x.code, x.name)).collect::<Vec<_>>(),
                ))
            })
            .await?
        } else {
            (Vec::new(), Vec::new())
        }
    } else {
        (Vec::new(), Vec::new())
    };
    read(&app, move |g| {
        let items = g.items();
        let latest_rev = items.latest_revision(project_id)?;
        let rev = rev.filter(|r| (0..=latest_rev).contains(r)).unwrap_or(latest_rev);
        let (prs, group_prs) = items.prs_with_groups(project_id)?;
        Ok(ProjectView {
            group_prs,
            groups: g.groups().list(project_id)?,
            items: items.list_items(project_id, Some(rev), Archived::Any)?,
            pr_summary: prs.iter().filter_map(|(id, p)| Some((*id, giano_core::domain::pr_summary(p)?))).collect(),
            prs,
            auto_archived,
            auto_archived_groups,
            revision: items.revision(project_id, rev)?,
            project,
            latest_rev,
            rev,
        })
    })
    .await
}

/// What a write changed in a project's current list (GIANO-15.3): the interface applies it
/// in place (`store.applyPatch`) instead of reloading the project. Built from what the write
/// already has in memory, plus ONE query for the latest revision (the list shows it) and,
/// for pull requests, one for their links.
#[derive(Serialize, Default)]
pub struct ProjectPatch {
    project_id: i64,
    /// New views of the items changed or created (current list, archived included).
    items: Vec<ItemView>,
    /// Items deleted (they leave the current list).
    removed: Vec<i64>,
    latest_rev: i64,
    /// The latest revision (open or not), as in `ProjectView.revision`.
    revision: Option<Revision>,
    /// Only after linking/unlinking a PR: the PRs of the items touched (empty = none left)
    /// and their summary (`None` = no PR left).
    prs: Option<std::collections::BTreeMap<i64, Vec<giano_core::domain::ItemPr>>>,
    pr_summary: Option<std::collections::BTreeMap<i64, Option<giano_core::domain::PrSummary>>>,
    /// Only after a change of groups (GIANO-18): the groups changed or created (with their
    /// members), and the ones deleted.
    groups: Option<Vec<ItemGroup>>,
    removed_groups: Vec<i64>,
    /// Only after linking/unlinking a group's PR: the PRs of these groups (empty = none left).
    group_prs: Option<std::collections::BTreeMap<i64, Vec<giano_core::domain::ItemPr>>>,
}

/// A write's result and what it changed in the list (`None` when nothing changed).
#[derive(Serialize)]
pub struct Patched<T> {
    value: T,
    patch: Option<ProjectPatch>,
}

fn project_patch(g: &Giano, project_id: i64, items: Vec<ItemView>, removed: Vec<i64>) -> giano_core::Result<ProjectPatch> {
    let revision = g.items().latest_revision_full(project_id)?;
    Ok(ProjectPatch {
        project_id,
        items,
        removed,
        latest_rev: revision.as_ref().map_or(0, |r| r.number),
        revision,
        prs: None,
        pr_summary: None,
        groups: None,
        removed_groups: Vec::new(),
        group_prs: None,
    })
}

/// The patch of a change of groups: no item changes (groups are not versioned).
fn groups_patch(g: &Giano, project_id: i64, groups: Vec<ItemGroup>, removed: Vec<i64>) -> giano_core::Result<ProjectPatch> {
    let mut patch = project_patch(g, project_id, Vec::new(), Vec::new())?;
    patch.groups = Some(groups);
    patch.removed_groups = removed;
    Ok(patch)
}

fn add_patch(g: &Giano, r: &GroupAddResult) -> giano_core::Result<ProjectPatch> {
    let mut groups = vec![r.group.clone()];
    groups.extend(r.left.iter().cloned());
    let patch = groups_patch(g, r.group.project_id, groups, Vec::new())?;
    // The items that joined show the PRs of their new group (and no longer the old one's).
    let ids: Vec<i64> = r.added.iter().map(|v| v.item_id).collect();
    if ids.is_empty() { Ok(patch) } else { with_prs(g, patch, &ids) }
}

/// The patch of items changed together (one project); `None` when none changed.
fn items_patch(g: &Giano, items: &[ItemView]) -> giano_core::Result<Option<ProjectPatch>> {
    match items.first() {
        Some(first) => Ok(Some(project_patch(g, first.project_id, items.to_vec(), Vec::new())?)),
        None => Ok(None),
    }
}

/// Add the PRs of `item_ids` (one query) to a patch.
fn with_prs(g: &Giano, mut patch: ProjectPatch, item_ids: &[i64]) -> giano_core::Result<ProjectPatch> {
    let mut found = g.items().prs_of(item_ids)?;
    let mut prs = std::collections::BTreeMap::new();
    let mut summary = std::collections::BTreeMap::new();
    for &id in item_ids {
        let list = found.remove(&id).unwrap_or_default();
        summary.insert(id, giano_core::domain::pr_summary(&list));
        prs.insert(id, list);
    }
    patch.prs = Some(prs);
    patch.pr_summary = Some(summary);
    Ok(patch)
}

// ---------------------------------------------------------------------------
// Items
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_item(app: AppHandle, item_id: i64, rev: Option<i64>) -> CmdResult<Option<ItemView>> {
    read(&app, move |g| Ok(g.items().get(item_id, rev)?)).await
}

#[tauri::command]
pub async fn item_timeline(app: AppHandle, item_id: i64) -> CmdResult<Vec<TimelineEntry>> {
    read(&app, move |g| Ok(g.items().timeline(item_id)?)).await
}

#[tauri::command]
pub async fn item_history(app: AppHandle, item_id: i64) -> CmdResult<Vec<ItemView>> {
    read(&app, move |g| Ok(g.items().history(item_id)?)).await
}

/// The item as Markdown (to copy), with its original/addenda and source note.
#[tauri::command]
pub async fn item_markdown(app: AppHandle, item_id: i64, rev: Option<i64>) -> CmdResult<String> {
    read(&app, move |g| {
        let items = g.items();
        let v = items.get(item_id, rev)?.ok_or_else(|| CmdError::new("validation", "Item não encontrado."))?;
        let note = match v.source_note_id {
            Some(id) => g.notes().get(id)?,
            None => None,
        };
        let original = items.parent(&v, rev)?;
        let addenda = if v.is_addendum() { vec![] } else { items.addenda(&v, rev)? };
        Ok(item_preview(&v, note.as_ref(), original.as_ref(), &addenda))
    })
    .await
}

#[tauri::command]
pub async fn all_tags(app: AppHandle) -> CmdResult<Vec<String>> {
    read(&app, |g| Ok(g.items().all_tags()?)).await
}

#[tauri::command]
pub async fn create_item(
    app: AppHandle,
    project_id: i64,
    data: ItemData,
    source_note_id: Option<i64>,
) -> CmdResult<Patched<ItemView>> {
    run(&app, move |g| {
        let v = g.items().create(project_id, &data, source_note_id)?;
        Ok(Patched { patch: items_patch(g, std::slice::from_ref(&v))?, value: v })
    })
    .await
}

#[tauri::command]
pub async fn create_addendum(app: AppHandle, item_id: i64, data: ItemData) -> CmdResult<Patched<ItemView>> {
    run(&app, move |g| {
        let v = g.items().create_addendum(item_id, &data, None)?;
        Ok(Patched { patch: items_patch(g, std::slice::from_ref(&v))?, value: v })
    })
    .await
}

#[derive(Serialize)]
pub struct UpdateResult {
    /// `None`: nothing changed, no revision was created.
    item: Option<ItemView>,
    /// What happened, ready to show: `Rev. N — MERC-3: status Aberto → Aprovado`.
    summary: Option<String>,
}

/// `Rev. N — <the change of this item in revision N>` (N may be the open revision).
/// `latest`: the project's latest revision, already read for the patch (no query when the
/// change is in it, which is the normal case).
fn change_message(g: &Giano, view: &ItemView, latest: Option<&Revision>) -> giano_core::Result<String> {
    if let Some(open) = latest.filter(|r| r.is_open) {
        if view.rev_start != open.number {
            // Changed back to what it was before the open revision: it left the revision.
            return Ok(format!("{}: voltou ao que era; fora da Rev. {} (em aberto).", view.code(), open.number));
        }
    }
    let rev = match latest.filter(|r| r.number == view.rev_start) {
        Some(r) => Some(r.clone()),
        None => g.items().revision(view.project_id, view.rev_start)?,
    };
    Ok(match rev {
        Some(rev) => {
            let line = rev.changes.iter().find(|c| c.item_id == view.item_id).map_or(rev.title.as_str(), |c| c.summary.as_str());
            let state = if rev.is_open { " (em aberto)" } else { "" };
            format!("Rev. {}{state} — {line}", rev.number)
        }
        None => format!("Rev. {}", view.rev_start),
    })
}

/// Save an item. `expected_version_id` is the version the editor opened: if the item changed
/// elsewhere since then (the TUI, another computer), the save is refused with `conflict`
/// unless `force` is set.
#[tauri::command]
pub async fn update_item(
    app: AppHandle,
    item_id: i64,
    data: ItemData,
    expected_version_id: Option<i64>,
    force: bool,
) -> CmdResult<Patched<UpdateResult>> {
    run(&app, move |g| {
        let items = g.items();
        if let (Some(expected), false) = (expected_version_id, force) {
            let current = items.get(item_id, None)?.ok_or_else(|| {
                CmdError::new("validation", "Item não encontrado ou excluído em outro lugar.")
            })?;
            if current.version_id != expected {
                return Err(CmdError::new(
                    "conflict",
                    format!(
                        "{} foi alterado em outro lugar (Rev. {}) depois que você abriu o editor.",
                        current.code(),
                        current.rev_start
                    ),
                ));
            }
        }
        let item = items.update(item_id, &data)?;
        let Some(v) = &item else {
            return Ok(Patched { value: UpdateResult { item: None, summary: None }, patch: None });
        };
        let patch = project_patch(g, v.project_id, vec![v.clone()], Vec::new())?;
        let summary = Some(change_message(g, v, patch.revision.as_ref())?);
        Ok(Patched { value: UpdateResult { item, summary }, patch: Some(patch) })
    })
    .await
}

#[tauri::command]
pub async fn delete_item(app: AppHandle, item_id: i64) -> CmdResult<Patched<i64>> {
    run(&app, move |g| {
        let (rev, deleted) = g.items().delete_view(item_id)?;
        Ok(Patched { value: rev, patch: Some(project_patch(g, deleted.project_id, Vec::new(), vec![item_id])?) })
    })
    .await
}

#[tauri::command]
pub async fn archive_item(app: AppHandle, item_id: i64) -> CmdResult<Patched<ItemView>> {
    run(&app, move |g| {
        let v = g.items().archive(item_id)?;
        Ok(Patched { patch: items_patch(g, std::slice::from_ref(&v))?, value: v })
    })
    .await
}

#[tauri::command]
pub async fn unarchive_item(app: AppHandle, item_id: i64) -> CmdResult<Patched<ItemView>> {
    run(&app, move |g| {
        let v = g.items().unarchive(item_id)?;
        Ok(Patched { patch: items_patch(g, std::slice::from_ref(&v))?, value: v })
    })
    .await
}

/// Archive or restore several items: one revision, all or nothing. Emits `progress` events.
#[tauri::command]
pub async fn set_archived_many(app: AppHandle, item_ids: Vec<i64>, archived: bool) -> CmdResult<Patched<Vec<ItemView>>> {
    let events = app.clone();
    run(&app, move |g| {
        let mut progress = |done: usize, total: usize| emit_progress(&events, "archive", done, total);
        let changed = g.items().set_archived_many(&item_ids, archived, Some(&mut progress))?;
        Ok(Patched { patch: items_patch(g, &changed)?, value: changed })
    })
    .await
}

/// Set (`YYYY-MM-DD`) or clear (`None`) the control date of items. Not versioned: no revision.
#[tauri::command]
pub async fn set_control_date(app: AppHandle, item_ids: Vec<i64>, day: Option<String>) -> CmdResult<Vec<ItemView>> {
    run(&app, move |g| Ok(g.items().set_control_date(&item_ids, day.as_deref())?)).await
}

/// Link a pull request to items; the ones not done yet move to "Desenvolvido" (one revision).
#[tauri::command]
pub async fn link_pr(app: AppHandle, item_ids: Vec<i64>, url: String, set_developed: bool) -> CmdResult<Patched<PrLinkResult>> {
    run(&app, move |g| {
        let r = g.items().link_pr(&item_ids, &url, set_developed)?;
        let project_id = r.linked.iter().chain(&r.already).next().map(|v| v.project_id);
        let patch = match project_id {
            Some(pid) => Some(with_prs(g, project_patch(g, pid, r.changed.clone(), Vec::new())?, &item_ids)?),
            None => None,
        };
        Ok(Patched { value: r, patch })
    })
    .await
}

/// Remove a pull request from an item (the status does not change; no revision).
#[tauri::command]
pub async fn unlink_pr(app: AppHandle, item_id: i64, url: String) -> CmdResult<Patched<()>> {
    run(&app, move |g| {
        g.items().unlink_pr(item_id, &url)?;
        let project_id = g.items().get(item_id, None)?.map(|v| v.project_id);
        let patch = match project_id {
            Some(pid) => Some(with_prs(g, project_patch(g, pid, Vec::new(), Vec::new())?, &[item_id])?),
            None => None,
        };
        Ok(Patched { value: (), patch })
    })
    .await
}

/// Link a pull request to a group (GIANO-18.2): its items show it; the ones not done yet move
/// to "Desenvolvido" (one revision).
#[tauri::command]
pub async fn link_group_pr(app: AppHandle, group_id: i64, url: String, set_developed: bool) -> CmdResult<Patched<GroupPrLinkResult>> {
    run(&app, move |g| {
        let r = g.items().link_group_pr(group_id, &url, set_developed)?;
        let patch = group_prs_patch(g, &r.group, r.changed.clone())?;
        Ok(Patched { value: r, patch: Some(patch) })
    })
    .await
}

/// Remove a pull request from a group (the items' status does not change; no revision).
#[tauri::command]
pub async fn unlink_group_pr(app: AppHandle, group_id: i64, url: String) -> CmdResult<Patched<()>> {
    run(&app, move |g| {
        let group = g.items().unlink_group_pr(group_id, &url)?;
        Ok(Patched { value: (), patch: Some(group_prs_patch(g, &group, Vec::new())?) })
    })
    .await
}

/// The patch after a group's PRs changed: the PRs of the group and of its items.
fn group_prs_patch(g: &Giano, group: &ItemGroup, changed: Vec<ItemView>) -> giano_core::Result<ProjectPatch> {
    let mut patch = with_prs(g, project_patch(g, group.project_id, changed, Vec::new())?, &group.item_ids())?;
    patch.group_prs = Some([(group.id, g.items().group_prs(group.id)?)].into_iter().collect());
    Ok(patch)
}

// ---------------------------------------------------------------------------
// Groups of items (GIANO-18; not versioned: no revision)
// ---------------------------------------------------------------------------

/// Create a group and, optionally, put items in it (`move_items`: also those in another group).
#[tauri::command]
pub async fn create_group(
    app: AppHandle,
    project_id: i64,
    group: NewGroup,
    item_ids: Vec<i64>,
    move_items: bool,
) -> CmdResult<Patched<GroupAddResult>> {
    run(&app, move |g| {
        let r = g.groups().create(project_id, &group, &item_ids, move_items)?;
        Ok(Patched { patch: Some(add_patch(g, &r)?), value: r })
    })
    .await
}

#[tauri::command]
pub async fn update_group(app: AppHandle, group_id: i64, data: GroupData) -> CmdResult<Patched<ItemGroup>> {
    run(&app, move |g| {
        let group = g.groups().update(group_id, &data)?;
        Ok(Patched { patch: Some(groups_patch(g, group.project_id, vec![group.clone()], Vec::new())?), value: group })
    })
    .await
}

/// Delete a group; its items stay in the list, without a group.
#[tauri::command]
pub async fn delete_group(app: AppHandle, group_id: i64) -> CmdResult<Patched<ItemGroup>> {
    run(&app, move |g| {
        let group = g.groups().delete(group_id)?;
        // Its items no longer show its PRs.
        let patch = with_prs(g, groups_patch(g, group.project_id, Vec::new(), vec![group_id])?, &group.item_ids())?;
        Ok(Patched { patch: Some(patch), value: group })
    })
    .await
}

/// Put items at the end of a group. One already in another group is refused unless `move_items`.
#[tauri::command]
pub async fn add_to_group(app: AppHandle, group_id: i64, item_ids: Vec<i64>, move_items: bool) -> CmdResult<Patched<GroupAddResult>> {
    run(&app, move |g| {
        let r = g.groups().add(group_id, &item_ids, move_items)?;
        Ok(Patched { patch: Some(add_patch(g, &r)?), value: r })
    })
    .await
}

/// Take items out of their group (they stay in the list).
#[tauri::command]
pub async fn remove_from_group(app: AppHandle, project_id: i64, item_ids: Vec<i64>) -> CmdResult<Patched<()>> {
    run(&app, move |g| {
        let left = g.groups().remove(&item_ids)?;
        let groups = if left.is_empty() {
            Vec::new()
        } else {
            g.groups().list(project_id)?.into_iter().filter(|x| left.contains(&x.id)).collect()
        };
        let patch = with_prs(g, groups_patch(g, project_id, groups, Vec::new())?, &item_ids)?;
        Ok(Patched { patch: Some(patch), value: () })
    })
    .await
}

/// Archive a group (it leaves the sidebar, the filter and the grouped list; its items stay) or
/// restore it (GIANO-18.3). No revision.
#[tauri::command]
pub async fn set_group_archived(app: AppHandle, group_id: i64, archived: bool) -> CmdResult<Patched<ItemGroup>> {
    run(&app, move |g| {
        let group = g.groups().set_archived(group_id, archived)?;
        Ok(Patched { patch: Some(groups_patch(g, group.project_id, vec![group.clone()], Vec::new())?), value: group })
    })
    .await
}

/// The new order of a group's items (all of them).
#[tauri::command]
pub async fn reorder_group(app: AppHandle, group_id: i64, item_ids: Vec<i64>) -> CmdResult<Patched<ItemGroup>> {
    run(&app, move |g| {
        let group = g.groups().reorder(group_id, &item_ids)?;
        Ok(Patched { patch: Some(groups_patch(g, group.project_id, vec![group.clone()], Vec::new())?), value: group })
    })
    .await
}

#[derive(Serialize, Default)]
pub struct PrCheckOutcome {
    /// PRs read from GitHub now.
    checked: usize,
    /// PRs whose status changed (the list reloads).
    changed: usize,
    /// Why some or all were not read (no `gh`, not logged in, offline): shown discreetly.
    warning: Option<String>,
}

/// Only one check of PR statuses at a time (project open, F5 and the timer may overlap).
static PR_CHECK_RUNNING: AtomicBool = AtomicBool::new(false);

/// Read from GitHub (`gh`) the status of the project's PRs still open or never read, and
/// store it (not versioned; items never change status here). `gh` runs WITHOUT holding the
/// database. Failures never break the list: the last known status stays.
#[tauri::command]
pub async fn check_prs(app: AppHandle, project_id: i64) -> CmdResult<PrCheckOutcome> {
    if PR_CHECK_RUNNING.swap(true, Ordering::SeqCst) {
        return Ok(PrCheckOutcome::default());
    }
    let result = async {
        let urls = read(&app, move |g| Ok(g.items().prs_to_check(project_id)?)).await?;
        if urls.is_empty() {
            return Ok(PrCheckOutcome::default());
        }
        let (statuses, warning) = blocking(move || Ok(giano_core::github::read_statuses(&urls))).await?;
        let checked = statuses.len();
        let changed = run(&app, move |g| Ok(g.items().store_pr_statuses(project_id, &statuses)?)).await?;
        Ok(PrCheckOutcome { checked, changed, warning })
    }
    .await;
    PR_CHECK_RUNNING.store(false, Ordering::SeqCst);
    result
}

/// One revision for all the items that really change, all or nothing. Emits `progress` events.
#[tauri::command]
pub async fn set_status_many(
    app: AppHandle,
    item_ids: Vec<i64>,
    status: ItemStatus,
    repo_check: Option<bool>,
) -> CmdResult<Patched<Vec<ItemView>>> {
    let events = app.clone();
    run(&app, move |g| {
        let mut progress = |done: usize, total: usize| emit_progress(&events, "status", done, total);
        // `repo_check`: changed from the result of "Atualizar e verificar" (item_events.source).
        let source = if repo_check == Some(true) { "repo_check" } else { "manual" };
        let changed = g.acting(source, || g.items().set_status_many(&item_ids, status, Some(&mut progress)))?;
        Ok(Patched { patch: items_patch(g, &changed)?, value: changed })
    })
    .await
}

// ---------------------------------------------------------------------------
// Revisions
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_revisions(app: AppHandle, project_id: i64) -> CmdResult<Vec<Revision>> {
    read(&app, move |g| Ok(g.items().revisions(project_id)?)).await
}

/// Open a revision: every change to the project goes into it until `close_revision`.
#[tauri::command]
pub async fn open_revision(app: AppHandle, project_id: i64, summary: String) -> CmdResult<Patched<Revision>> {
    run(&app, move |g| {
        let rev = g.items().open_revision(project_id, &summary)?;
        let patch = ProjectPatch { project_id, latest_rev: rev.number, revision: Some(rev.clone()), ..Default::default() };
        Ok(Patched { value: rev, patch: Some(patch) })
    })
    .await
}

/// Close the open revision; `None` = it had no change and was discarded.
#[tauri::command]
pub async fn close_revision(app: AppHandle, project_id: i64, summary: Option<String>) -> CmdResult<Patched<Option<Revision>>> {
    run(&app, move |g| {
        let rev = g.items().close_revision(project_id, summary.as_deref())?;
        // Discarded (no change): the latest is the one before it.
        let patch = match &rev {
            Some(r) => ProjectPatch { project_id, latest_rev: r.number, revision: Some(r.clone()), ..Default::default() },
            None => project_patch(g, project_id, Vec::new(), Vec::new())?,
        };
        Ok(Patched { value: rev, patch: Some(patch) })
    })
    .await
}

#[derive(Serialize)]
pub struct DiffView {
    diff: RevisionDiff,
    markdown: String,
}

#[tauri::command]
pub async fn diff(app: AppHandle, project_id: i64, rev_from: i64, rev_to: i64) -> CmdResult<DiffView> {
    read(&app, move |g| {
        let diff = g.items().diff(project_id, rev_from, rev_to, true)?;
        let markdown = diff_markdown(&diff);
        Ok(DiffView { diff, markdown })
    })
    .await
}

// ---------------------------------------------------------------------------
// Notes
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_notes(
    app: AppHandle,
    project_id: Option<i64>,
    statuses: Vec<NoteStatus>,
    include_unassigned: bool,
) -> CmdResult<Vec<Note>> {
    read(&app, move |g| {
        Ok(g.notes().list(&NoteFilter { project_id, statuses, include_unassigned, ..Default::default() })?)
    })
    .await
}

#[tauri::command]
pub async fn get_note(app: AppHandle, note_id: i64) -> CmdResult<Option<Note>> {
    read(&app, move |g| Ok(g.notes().get(note_id)?)).await
}

#[tauri::command]
pub async fn create_note(
    app: AppHandle,
    name: String,
    project_id: Option<i64>,
    body: String,
    note_date: Option<String>,
) -> CmdResult<Note> {
    run(&app, move |g| Ok(g.notes().create(&name, project_id, &body, note_date.as_deref())?)).await
}

/// Autosave.
#[tauri::command]
pub async fn save_note(app: AppHandle, note_id: i64, input: NoteInput) -> CmdResult<Note> {
    run(&app, move |g| Ok(g.notes().save(note_id, &input)?)).await
}

#[tauri::command]
pub async fn set_note_status(app: AppHandle, note_id: i64, status: NoteStatus) -> CmdResult<()> {
    run(&app, move |g| Ok(g.notes().set_status(note_id, status)?)).await
}

#[tauri::command]
pub async fn delete_note(app: AppHandle, note_id: i64) -> CmdResult<()> {
    run(&app, move |g| Ok(g.notes().delete(note_id)?)).await
}

#[tauri::command]
pub async fn note_links(app: AppHandle, note_id: i64) -> CmdResult<Vec<String>> {
    read(&app, move |g| Ok(g.notes().linked_items(note_id)?)).await
}

#[tauri::command]
pub async fn create_item_from_note(app: AppHandle, note_id: i64, project_id: i64, data: ItemData) -> CmdResult<ItemView> {
    run(&app, move |g| Ok(g.notes().create_item(note_id, project_id, &data)?)).await
}

// ---------------------------------------------------------------------------
// Search and Markdown
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn search(app: AppHandle, text: String, project_id: Option<i64>) -> CmdResult<Vec<SearchHit>> {
    read(&app, move |g| Ok(g.search().search(&text, project_id, 50)?)).await
}

/// Same renderer as the HTML export (raw HTML in the text is escaped).
#[tauri::command]
pub fn render_markdown(text: String) -> String {
    markdown::to_html(&text)
}

#[derive(Serialize)]
pub struct HighlightCss {
    light: String,
    dark: String,
}

#[tauri::command]
pub fn highlight_css() -> HighlightCss {
    HighlightCss { light: markdown::highlight_css(), dark: markdown::highlight_css_dark() }
}

// ---------------------------------------------------------------------------
// Exports
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct ExportOutcome {
    path: PathBuf,
    summary: String,
    marked: Vec<String>,
    /// Items whose control date the export set to today (HTML export only).
    control_dated: usize,
    /// The Markdown (Claude export only), to copy to the clipboard.
    content: Option<String>,
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_html(
    app: AppHandle,
    project_code: String,
    rev: Option<i64>,
    changes: bool,
    compare_to: Option<i64>,
    keys: Option<Vec<(i64, i64)>>,
    mark_in_progress: bool,
    control_date: bool,
) -> CmdResult<Patched<ExportOutcome>> {
    let events = app.clone();
    run(&app, move |g| {
        let opts = HtmlOptions {
            rev,
            changes,
            compare_to,
            keys: keys.map(|k| k.into_iter().collect::<BTreeSet<_>>()),
            out_dir: None,
            mark_in_progress,
            control_date,
        };
        let mut progress = |done: usize, total: usize| emit_progress(&events, "export", done, total);
        let r = g.exports().export_html(&project_code, &opts, Some(&mut progress))?;
        // Items marked "Em desenvolvimento" and the revision the export closed (GIANO-23): the
        // list is patched (the control date of the others is patched by the interface, not
        // versioned).
        let project_id = g.projects().require(&project_code)?.id;
        let patch = Some(project_patch(g, project_id, r.marked_views.clone(), Vec::new())?);
        let value = ExportOutcome {
            path: r.path,
            summary: r.summary,
            marked: r.marked,
            control_dated: r.control_dated,
            content: None,
        };
        Ok(Patched { value, patch })
    })
    .await
}

#[tauri::command]
pub async fn export_claude(
    app: AppHandle,
    project_code: String,
    since: Option<String>,
    all_notes: bool,
    include_unassigned: bool,
    note_ids: Option<Vec<i64>>,
    group_id: Option<i64>,
) -> CmdResult<Patched<ExportOutcome>> {
    // A writer: the export closes the open revision (a milestone, GIANO-23).
    run(&app, move |g| {
        let opts = ClaudeOptions { since, all_notes, include_unassigned, note_ids, output: None, group_id };
        let r = g.exports().export_claude(&project_code, &opts)?;
        let project_id = g.projects().require(&project_code)?.id;
        let value = ExportOutcome {
            path: r.path,
            summary: r.summary,
            marked: vec![],
            control_dated: 0,
            content: Some(r.content),
        };
        Ok(Patched { value, patch: Some(project_patch(g, project_id, Vec::new(), Vec::new())?) })
    })
    .await
}

// ---------------------------------------------------------------------------
// Settings and Turso
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct SettingsView {
    export_dir: String,
    claude_prompt: String,
    default_claude_prompt: &'static str,
    /// Per computer (config.json): program that opens files of a repository ("" = automatic).
    editor: String,
    /// Per computer: full path of Claude Code ("" = found automatically).
    claude_path: String,
    /// The Claude Code executable found (None = not installed / not found).
    claude_found: Option<String>,
}

#[tauri::command]
pub async fn get_settings(app: AppHandle) -> CmdResult<SettingsView> {
    read(&app, |g| {
        let s = g.settings();
        Ok(SettingsView {
            export_dir: s.export_dir()?.display().to_string(),
            claude_prompt: s.claude_prompt()?,
            default_claude_prompt: DEFAULT_CLAUDE_PROMPT,
            editor: config::config_value(config::EDITOR)?.unwrap_or_default(),
            claude_path: config::config_value(config::CLAUDE_PATH)?.unwrap_or_default(),
            claude_found: claude_cli::find().map(|p| p.display().to_string()),
        })
    })
    .await
}

#[tauri::command]
pub async fn set_export_dir(app: AppHandle, value: Option<String>) -> CmdResult<()> {
    run(&app, move |g| Ok(g.settings().set_export_dir(value.as_deref())?)).await
}

#[tauri::command]
pub async fn set_claude_prompt(app: AppHandle, value: Option<String>) -> CmdResult<()> {
    run(&app, move |g| Ok(g.settings().set_claude_prompt(value.as_deref())?)).await
}

#[derive(Serialize)]
pub struct TursoConnected {
    status: AppStatus,
    projects: usize,
    /// The Turso database is empty and this computer has a local file with data.
    can_push_local: bool,
}

/// Test the connection, save the URL and token in `config.json` and switch to Turso.
#[tauri::command]
pub async fn turso_connect(app: AppHandle, url: String, token: String) -> CmdResult<TursoConnected> {
    blocking(move || {
        let target = DbTarget::remote(&url, &token);
        if !target.is_remote() {
            return Err(CmdError::new("validation", "A URL deve começar com libsql:// (ou https://)."));
        }
        let g = Giano::open(Some(&target), system_clock())?;
        let projects = g.projects().list(true)?.len();
        let auth = target.auth_token.clone().unwrap_or_default();
        config::save_config(&[
            (config::TURSO_URL, Some(target.location.as_str())),
            (config::TURSO_TOKEN, Some(auth.as_str())),
        ])?;
        let local = config::default_db_path();
        let can_push_local = projects == 0 && local.exists();
        let state = app.state::<AppState>();
        state.set_db(Some(g));
        *state.error.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(TursoConnected { status: status(&state), projects, can_push_local })
    })
    .await
}

/// Remove the URL and token from this computer and go back to the local file.
#[tauri::command]
pub async fn turso_disconnect(app: AppHandle) -> CmdResult<AppStatus> {
    blocking(move || {
        config::save_config(&[(config::TURSO_URL, None), (config::TURSO_TOKEN, None)])?;
        let state = app.state::<AppState>();
        state.reopen(None);
        Ok(status(&state))
    })
    .await
}

/// Copy the local file of this computer into the open Turso database (which must be empty).
#[tauri::command]
pub async fn turso_push_local(app: AppHandle) -> CmdResult<String> {
    run(&app, |g| {
        if !g.is_remote() {
            return Err(CmdError::new("validation", "O banco aberto não é o Turso."));
        }
        let source = config::default_db_path();
        if !source.exists() {
            return Err(CmdError::new("validation", format!("Arquivo não encontrado: {}", source.display())));
        }
        let local = Giano::open(Some(&DbTarget::local(&source)), system_clock())?;
        let counts = local.copy_to(g)?;
        let n = |t: &str| counts.get(t).copied().unwrap_or(0);
        Ok(format!(
            "Enviado para o Turso: {} projeto(s), {} item(ns), {} revisão(ões), {} anotação(ões).",
            n("projects"),
            n("items"),
            n("revisions"),
            n("notes")
        ))
    })
    .await
}

#[tauri::command]
pub async fn create_demo(app: AppHandle) -> CmdResult<Vec<String>> {
    run(&app, |g| Ok(giano_core::services::demo::create_demo(g)?)).await
}

/// Per-computer settings kept in config.json (`editor`, `claude_path`); "" or None removes.
#[tauri::command]
pub async fn set_local_setting(key: String, value: Option<String>) -> CmdResult<()> {
    blocking(move || {
        let key = match key.as_str() {
            "editor" => config::EDITOR,
            "claude_path" => config::CLAUDE_PATH,
            _ => return Err(CmdError::new("validation", "Configuração desconhecida.")),
        };
        let value = value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        config::save_config(&[(key, value.as_deref())])?;
        Ok(())
    })
    .await
}

// ---------------------------------------------------------------------------
// Repository of a project ("Atualizar e verificar")
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn repo_info(app: AppHandle, project_id: i64) -> CmdResult<RepoInfo> {
    read(&app, move |g| Ok(g.repo().info(project_id)?)).await
}

#[tauri::command]
pub async fn link_repo(app: AppHandle, project_id: i64, path: String) -> CmdResult<RepoInfo> {
    run(&app, move |g| Ok(g.repo().link(project_id, &path)?)).await
}

#[tauri::command]
pub async fn unlink_repo(app: AppHandle, project_id: i64) -> CmdResult<()> {
    run(&app, move |g| Ok(g.repo().unlink(project_id)?)).await
}

#[tauri::command]
pub async fn list_repo_checks(app: AppHandle, project_id: i64) -> CmdResult<Vec<RepoCheck>> {
    read(&app, move |g| Ok(g.repo().checks(project_id, 50)?)).await
}

#[derive(Serialize)]
pub struct CheckOutcome {
    /// The new check; None = no commit since the last one.
    check: Option<RepoCheck>,
    /// Output of the pull (when there was one and nothing new came).
    pull: Option<String>,
    /// When the last check was made (nothing new).
    since: Option<String>,
}

#[derive(Clone, Serialize)]
struct RepoCheckEvent {
    project_id: i64,
    message: String,
}

/// Pull (optional) + Claude. The database is only held to read the plan and to store the
/// result: the analysis (minutes) runs without it. Emits `repo_check` events with each step.
#[tauri::command]
pub async fn run_repo_check(app: AppHandle, project_id: i64, pull: bool) -> CmdResult<CheckOutcome> {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let state = app.state::<AppState>();
        let mut slot = state.repo_check.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            return Err(CmdError::new("validation", "Já há uma verificação em andamento."));
        }
        *slot = Some(cancel.clone());
    }
    let result = check_steps(&app, project_id, pull, cancel).await;
    *app.state::<AppState>().repo_check.lock().unwrap_or_else(|e| e.into_inner()) = None;
    result
}

async fn check_steps(app: &AppHandle, project_id: i64, pull: bool, cancel: Arc<AtomicBool>) -> CmdResult<CheckOutcome> {
    let plan = run(app, move |g| Ok(g.repo().prepare(project_id)?)).await?;
    let events = app.clone();
    let analysis = blocking(move || {
        let mut progress = |m: &str| {
            let _ = events.emit("repo_check", RepoCheckEvent { project_id, message: m.to_string() });
        };
        Ok(repo_service::analyze(&plan, pull, Some(&cancel), &mut progress)?)
    })
    .await?;
    match analysis {
        Analysis::NothingNew { pull, since } => Ok(CheckOutcome { check: None, pull, since }),
        Analysis::Done { from, to, branch, summary, result } => {
            let check = run(app, move |g| {
                Ok(g.repo().save(project_id, from.as_deref(), &to, &branch, &summary, &result)?)
            })
            .await?;
            Ok(CheckOutcome { check: Some(check), pull: None, since: None })
        }
    }
}

#[tauri::command]
pub fn cancel_repo_check(app: AppHandle) {
    if let Some(flag) = app.state::<AppState>().repo_check.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        flag.store(true, Ordering::SeqCst);
    }
}

/// "Sugerir grupos" (GIANO-18.4): Claude proposes groups of the open items outside groups.
/// The database is only read for the plan; Claude runs without it. Nothing is created: the
/// interface creates each group the user accepts (`create_group`).
#[tauri::command]
pub async fn suggest_groups(app: AppHandle, project_id: i64) -> CmdResult<GroupSuggestions> {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let state = app.state::<AppState>();
        let mut slot = state.group_suggest.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            return Err(CmdError::new("validation", "Já há uma sugestão de grupos em andamento."));
        }
        *slot = Some(cancel.clone());
    }
    let result = async {
        let plan = read(&app, move |g| Ok(g.groups().suggest_plan(project_id)?)).await?;
        blocking(move || Ok(group_suggest::suggest(&plan, Some(&cancel))?)).await
    }
    .await;
    *app.state::<AppState>().group_suggest.lock().unwrap_or_else(|e| e.into_inner()) = None;
    result
}

#[tauri::command]
pub fn cancel_suggest_groups(app: AppHandle) {
    if let Some(flag) = app.state::<AppState>().group_suggest.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        flag.store(true, Ordering::SeqCst);
    }
}

/// The paths (relative to the repository) that exist: the interface links only those.
#[tauri::command]
pub async fn repo_files_exist(app: AppHandle, project_id: i64, paths: Vec<String>) -> CmdResult<Vec<String>> {
    read(&app, move |g| Ok(g.repo().existing_files(project_id, &paths)?)).await
}

/// Open a file of the repository in the editor (or with the default program).
#[tauri::command]
pub async fn open_repo_file(app: AppHandle, project_id: i64, path: String, line: Option<u32>) -> CmdResult<()> {
    let file = read(&app, move |g| Ok(g.repo().resolve_file(project_id, &path)?)).await?;
    let target = file.clone();
    let opened = blocking(move || Ok(repo_service::open_in_editor(&target, line)?)).await?;
    if !opened {
        app.opener()
            .open_path(file.display().to_string(), None::<&str>)
            .map_err(|e| CmdError::new("validation", e.to_string()))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Chats of a project (Claude Code in streaming mode)
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct ChatHistory {
    chat: ProjectChat,
    entries: Vec<ChatEntry>,
    /// A Claude Code process is open for the chat.
    live: bool,
    /// It is answering.
    busy: bool,
    /// Permission requests waiting for an answer.
    pending: Vec<PermissionRequest>,
}

#[derive(Clone, Serialize)]
struct ChatEventPayload {
    chat_id: i64,
    event: ChatEvent,
}

#[derive(Clone, Serialize)]
struct ChatExitPayload {
    chat_id: i64,
    code: Option<i32>,
    error: Option<String>,
}

fn live_session(app: &AppHandle, chat_id: i64) -> Option<Arc<Session>> {
    app.state::<AppState>().chats.lock().unwrap_or_else(|e| e.into_inner()).get(&chat_id).cloned()
}

fn transcript_mtime_of(chat: &ProjectChat) -> Option<u64> {
    claude_session::transcript_path(&chat.session_id, &chat.cwd).and_then(|p| claude_session::transcript_mtime(&p))
}

fn remember_seen(app: &AppHandle, chat_id: i64, mtime: Option<u64>) {
    let state = app.state::<AppState>();
    let mut seen = state.chat_seen.lock().unwrap_or_else(|e| e.into_inner());
    match mtime {
        Some(m) => seen.insert(chat_id, m),
        None => seen.remove(&chat_id),
    };
}

#[tauri::command]
pub async fn list_chats(app: AppHandle, project_id: i64) -> CmdResult<Vec<ProjectChat>> {
    read(&app, move |g| Ok(g.chats().list(project_id)?)).await
}

/// The conversation of a chat (its session file) and the state of its process.
#[tauri::command]
pub async fn chat_history(app: AppHandle, chat_id: i64) -> CmdResult<ChatHistory> {
    let chat = read(&app, move |g| Ok(g.chats().get(chat_id)?)).await?;
    let session = live_session(&app, chat_id);
    let events = app.clone();
    blocking(move || {
        let mut entries = Vec::new();
        if chat.local {
            if let Some(path) = claude_session::transcript_path(&chat.session_id, &chat.cwd) {
                entries = claude_session::load_transcript(&path, std::path::Path::new(&chat.cwd))?;
                if session.is_none() {
                    claude_session::unfinished_tasks_unknown(&mut entries);
                    remember_seen(&events, chat_id, claude_session::transcript_mtime(&path));
                }
            }
        }
        Ok(ChatHistory {
            live: session.is_some(),
            busy: session.as_ref().is_some_and(|s| s.is_busy()),
            pending: session.as_ref().map(|s| s.pending()).unwrap_or_default(),
            chat,
            entries,
        })
    })
    .await
}

/// Start the Claude Code process of a chat and the thread that reads it (`chat` events).
/// The Giano MCP server of a chat (this executable with `--mcp`): its configuration file for
/// `--mcp-config`, and the environment that makes it (and `giano`) open the database the app
/// has open.
async fn giano_tools(app: &AppHandle, project_id: i64, chat_id: i64) -> CmdResult<(PathBuf, Vec<(String, Option<String>)>)> {
    let target = run(app, |g| Ok(g.target().cloned())).await?;
    let internal = |e: std::io::Error| CmdError::new("internal", format!("Ferramentas do Giano para o chat: {e}"));
    let exe = std::env::current_exe().map_err(internal)?;
    let dir = std::env::temp_dir().join("giano-mcp");
    std::fs::create_dir_all(&dir).map_err(internal)?;
    let path = dir.join(format!("chat-{chat_id}.json"));
    let config = serde_json::json!({"mcpServers": {"giano": {
        "type": "stdio",
        "command": exe.to_string_lossy(),
        "args": ["--mcp", "--project", project_id.to_string(), "--chat", chat_id.to_string()],
    }}});
    std::fs::write(&path, config.to_string()).map_err(internal)?;
    let mut env = Vec::new();
    match target {
        Some(t) if t.auth_token.is_some() => {
            env.push(("GIANO_DB".to_string(), None));
            env.push(("GIANO_TURSO_URL".to_string(), Some(t.location.clone())));
            env.push(("GIANO_TURSO_TOKEN".to_string(), t.auth_token.clone()));
        }
        Some(t) => env.push(("GIANO_DB".to_string(), Some(t.location.clone()))),
        None => {}
    }
    Ok((path, env))
}

fn start_session(app: &AppHandle, _project_id: i64, chat_id: i64, opts: StartOptions<'_>) -> CmdResult<Arc<Session>> {
    let (session, streams) = Session::start(opts)?;
    app.state::<AppState>().chats.lock().unwrap_or_else(|e| e.into_inner()).insert(chat_id, session.clone());
    let events = app.clone();
    let reader = session.clone();
    // GIANO-23: the changes of the Giano tools go into the project's open revision of the day
    // (no revision of the chat to close when the answer ends).
    std::thread::spawn(move || {
        let exit = reader.read(streams, &mut |event| {
            let _ = events.emit("chat", ChatEventPayload { chat_id, event });
        });
        let state = events.state::<AppState>();
        {
            let mut chats = state.chats.lock().unwrap_or_else(|e| e.into_inner());
            if chats.get(&chat_id).is_some_and(|s| Arc::ptr_eq(s, &reader)) {
                chats.remove(&chat_id);
            }
        }
        // What the process wrote is not an outside change.
        let seen = tauri::async_runtime::block_on(run(&events, move |g| Ok(g.chats().get(chat_id)?)))
            .ok()
            .and_then(|c| transcript_mtime_of(&c));
        remember_seen(&events, chat_id, seen);
        let _ = events.emit("chat_exit", ChatExitPayload { chat_id, code: exit.code, error: exit.error });
    });
    Ok(session)
}

fn claude_exe() -> CmdResult<PathBuf> {
    claude_cli::find().ok_or_else(|| CmdError::new("validation", claude_cli::not_found_message()))
}

/// Send a message. Without `chat_id` a new chat is created in the repository of the project;
/// a chat without a process is resumed (`--resume`), unless its session changed outside the
/// Giano since it was read (error `conflict`: the interface reloads it).
#[tauri::command]
pub async fn chat_send(
    app: AppHandle,
    project_id: i64,
    chat_id: Option<i64>,
    text: String,
    cited: Vec<i64>,
    mode: String,
    title: Option<String>,
    group_id: Option<i64>,
    cited_groups: Option<Vec<i64>>,
    model: Option<String>,
) -> CmdResult<ProjectChat> {
    let typed = text.trim().to_string();
    let cited_groups = cited_groups.unwrap_or_default();
    if typed.is_empty() && cited.is_empty() && cited_groups.is_empty() {
        return Err(CmdError::new("validation", "Escreva a mensagem."));
    }
    // The current content of the cited items (and of the items of the cited groups) goes
    // along with the message.
    let (groups, items) =
        read(&app, move |g| Ok(g.chats().cited_with_groups(project_id, &cited, &cited_groups)?)).await?;
    let text = claude_session::with_cited_groups(&typed, &groups, &items);
    let title_source = match items.first() {
        // A chat started for an item ("Desenvolver em novo chat") is named after it.
        _ if title.as_deref().is_some_and(|t| !t.trim().is_empty()) => title.unwrap_or_default(),
        _ if typed.is_empty() && !groups.is_empty() => groups[0].name.clone(),
        Some((code, md)) if typed.is_empty() => {
            let title = md.lines().next().unwrap_or("").trim_start_matches("# ").to_string();
            if title.is_empty() { code.clone() } else { title }
        }
        _ => typed.clone(),
    };
    let Some(chat_id) = chat_id else {
        let plan = read(&app, move |g| Ok(g.chats().new_chat_plan(project_id)?)).await?;
        let exe = claude_exe()?;
        let session_id = claude_session::new_session_id();
        let cwd = plan.cwd.to_string_lossy().into_owned();
        // Linked first: the chat must exist when the first events arrive.
        let (sid, first, dir) = (session_id.clone(), title_source, cwd.clone());
        // The model chosen before the first message (GIANO-29) is kept with the chat.
        let model = giano_core::services::chats::valid_model(model.as_deref())?;
        let chosen = model.clone();
        let chat = run(&app, move |g| {
            let chat = g.chats().create(project_id, &sid, &first, &dir, group_id)?;
            Ok(match chosen {
                Some(m) => g.chats().set_model(chat.id, Some(&m))?,
                None => chat,
            })
        })
        .await?;
        let tools = giano_tools(&app, project_id, chat.id).await;
        let started = (|| -> CmdResult<()> {
            let (config, env) = tools?;
            let prompt = claude_session::system_prompt(&plan.project);
            let session = start_session(
                &app,
                project_id,
                chat.id,
                StartOptions {
                    exe: &exe,
                    cwd: &plan.cwd,
                    session_id: &session_id,
                    resume: false,
                    mode: &mode,
                    model: model.as_deref(),
                    system_prompt: &prompt,
                    mcp_config: Some(&config),
                    env,
                },
            )?;
            session.send(&text)?;
            Ok(())
        })();
        if let Err(e) = started {
            let id = chat.id;
            let _ = run(&app, move |g| Ok(g.chats().unlink(id)?)).await;
            return Err(e);
        }
        return Ok(chat);
    };

    let session = match live_session(&app, chat_id) {
        Some(s) => s,
        None => {
            let (chat, project) = read(&app, move |g| Ok(g.chats().resume_plan(chat_id)?)).await?;
            let seen = app.state::<AppState>().chat_seen.lock().unwrap_or_else(|e| e.into_inner()).get(&chat_id).copied();
            let now = transcript_mtime_of(&chat);
            if seen.is_some() && now != seen {
                return Err(CmdError::new(
                    "conflict",
                    "A conversa mudou fora do Giano (no app do Claude ou no terminal?). Recarreguei o chat: confira e envie de novo.",
                ));
            }
            let exe = claude_exe()?;
            let prompt = claude_session::system_prompt(&project);
            let cwd = PathBuf::from(&chat.cwd);
            let (config, env) = giano_tools(&app, chat.project_id, chat_id).await?;
            start_session(
                &app,
                chat.project_id,
                chat_id,
                StartOptions {
                    exe: &exe,
                    cwd: &cwd,
                    session_id: &chat.session_id,
                    resume: true,
                    mode: &mode,
                    model: chat.model.as_deref(),
                    system_prompt: &prompt,
                    mcp_config: Some(&config),
                    env,
                },
            )?
        }
    };
    if session.is_busy() {
        return Err(CmdError::new("validation", "O Claude ainda está respondendo: espere ou pare a resposta."));
    }
    session.send(&text)?;
    run(&app, move |g| {
        g.chats().touch(chat_id)?;
        Ok(g.chats().get(chat_id)?)
    })
    .await
}

/// Answer a permission request: `allow`, `always` (this chat) or `deny`. Returns the new
/// permission mode when the answer changed it.
#[tauri::command]
pub fn chat_permission(
    app: AppHandle,
    chat_id: i64,
    request_id: String,
    decision: String,
    answers: Option<Vec<String>>,
) -> CmdResult<Option<String>> {
    let session = live_session(&app, chat_id)
        .ok_or_else(|| CmdError::new("validation", "O Claude Code deste chat já foi encerrado."))?;
    let decision = match (decision.as_str(), answers) {
        // Claude's questions (GIANO-28): "Responder" sends the answers, "Dispensar" denies.
        ("answers", Some(answers)) => Decision::Answers(answers),
        ("always", _) => Decision::Always,
        ("deny", _) => Decision::Deny,
        _ => Decision::Allow,
    };
    Ok(session.answer(&request_id, decision)?)
}

#[tauri::command]
pub fn chat_interrupt(app: AppHandle, chat_id: i64) -> CmdResult<()> {
    if let Some(s) = live_session(&app, chat_id) {
        s.interrupt()?;
    }
    Ok(())
}

/// The model of a chat (GIANO-29): kept with the chat (`--model` when its process starts)
/// and, when the process is running and not answering, changed at once (`set_model`).
#[tauri::command]
pub async fn chat_set_model(app: AppHandle, chat_id: i64, model: Option<String>) -> CmdResult<ProjectChat> {
    if let Some(s) = live_session(&app, chat_id) {
        if s.is_busy() {
            return Err(CmdError::new("validation", "Espere a resposta terminar para trocar o modelo."));
        }
    }
    let chat = run(&app, move |g| Ok(g.chats().set_model(chat_id, model.as_deref())?)).await?;
    if let Some(s) = live_session(&app, chat_id) {
        s.set_model(chat.model.as_deref())?;
    }
    Ok(chat)
}

/// Permission mode of an open chat (a chat without a process gets it when it starts).
#[tauri::command]
pub fn chat_set_mode(app: AppHandle, chat_id: i64, mode: String) -> CmdResult<()> {
    if let Some(s) = live_session(&app, chat_id) {
        s.set_mode(&mode)?;
    }
    Ok(())
}

/// The end of the output of a background task of a chat (its `.output` file), while it runs
/// and after. None: the file is gone (Claude Code cleans its temporary folder).
#[tauri::command]
pub async fn chat_task_output(path: String) -> CmdResult<Option<String>> {
    blocking(move || Ok(claude_session::task_output(std::path::Path::new(&path))?)).await
}

/// The chat is no longer shown: its process ends (at the end of the answer, if busy).
#[tauri::command]
pub fn chat_release(app: AppHandle, chat_id: i64) {
    if let Some(s) = live_session(&app, chat_id) {
        s.release();
    }
}

#[tauri::command]
pub async fn rename_chat(app: AppHandle, chat_id: i64, title: String) -> CmdResult<ProjectChat> {
    run(&app, move |g| Ok(g.chats().rename(chat_id, &title)?)).await
}

/// Sessions of the most recent files read when choosing chats to link.
const SESSION_LIMIT: usize = 300;

/// Claude Code sessions of this computer to link to the project: of its repository (and the
/// folders inside it), or of every folder (`all_folders`). The files are read without
/// holding the database.
#[tauri::command]
pub async fn chat_sessions(
    app: AppHandle,
    project_id: i64,
    all_folders: bool,
) -> CmdResult<Vec<giano_core::services::chats::SessionChoice>> {
    let folder = if all_folders {
        None
    } else {
        Some(read(&app, move |g| Ok(g.chats().suggestions_folder(project_id)?)).await?)
    };
    let sessions = blocking(move || Ok(claude_session::list_sessions(folder.as_deref(), SESSION_LIMIT))).await?;
    read(&app, move |g| Ok(g.chats().choices(sessions)?)).await
}

/// Link existing sessions of this computer to the project (all or nothing).
#[tauri::command]
pub async fn link_chats(app: AppHandle, project_id: i64, session_ids: Vec<String>) -> CmdResult<Vec<ProjectChat>> {
    let sessions = blocking(move || {
        session_ids
            .iter()
            .map(|id| {
                claude_session::find_session(id)
                    .ok_or_else(|| CmdError::new("validation", "Sessão do Claude Code não encontrada neste computador."))
            })
            .collect::<CmdResult<Vec<_>>>()
    })
    .await?;
    run(&app, move |g| Ok(g.chats().link(project_id, &sessions)?)).await
}

/// Archive or unarchive chats (GIANO-21): only the Giano's sidebar, the Claude Code session
/// and its process are not touched.
#[tauri::command]
pub async fn archive_chats(app: AppHandle, chat_ids: Vec<i64>, archived: bool) -> CmdResult<Vec<ProjectChat>> {
    run(&app, move |g| Ok(g.chats().set_archived(&chat_ids, archived)?)).await
}

/// Remove the chat from the project (the Claude Code session is kept).
#[tauri::command]
pub async fn unlink_chat(app: AppHandle, chat_id: i64) -> CmdResult<()> {
    if let Some(s) = live_session(&app, chat_id) {
        s.kill();
    }
    run(&app, move |g| Ok(g.chats().unlink(chat_id)?)).await
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn open_path(app: AppHandle, path: String) -> CmdResult<()> {
    app.opener().open_path(path, None::<&str>).map_err(|e| CmdError::new("validation", e.to_string()))
}

/// Open an http(s) address (a linked pull request) in the default browser.
#[tauri::command]
pub fn open_url(app: AppHandle, url: String) -> CmdResult<()> {
    let lower = url.to_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return Err(CmdError::new("validation", "Endereço inválido."));
    }
    app.opener().open_url(url, None::<&str>).map_err(|e| CmdError::new("validation", e.to_string()))
}

#[tauri::command]
pub fn reveal_path(app: AppHandle, path: String) -> CmdResult<()> {
    app.opener().reveal_item_in_dir(path).map_err(|e| CmdError::new("validation", e.to_string()))
}

// ---------------------------------------------------------------------------
// Updating the Giano from its own code (GIANO-6)
// ---------------------------------------------------------------------------

/// How the app was opened (after an update: the project and chat to show). Given once.
#[tauri::command]
pub fn startup_info(app: AppHandle) -> Option<Startup> {
    app.state::<AppState>().startup.lock().unwrap_or_else(|e| e.into_inner()).take()
}

#[derive(Serialize)]
pub struct GianoUpdateInfo {
    /// The repository of the project (on this computer) is the Giano's code.
    available: bool,
    running: BuildInfo,
    /// The build in the repository, when it is newer than the running app.
    built: Option<BuildInfo>,
    /// Where the new build is installed.
    install_path: String,
    /// The app runs from the build folder: the update installs it in `install_path`.
    from_build_dir: bool,
    /// A build is running.
    building: bool,
}

/// The repository of the project when it is the Giano's code.
async fn giano_repo(app: &AppHandle, project_id: i64) -> CmdResult<Option<PathBuf>> {
    let path = read(app, move |g| {
        let project = g.projects().get(project_id)?.ok_or_else(|| CmdError::new("validation", "Projeto não encontrado."))?;
        Ok(config::repo_path(&project.code)?)
    })
    .await?;
    Ok(path.filter(|p| self_update::is_giano_source(p)))
}

async fn require_giano_repo(app: &AppHandle, project_id: i64) -> CmdResult<PathBuf> {
    giano_repo(app, project_id)
        .await?
        .ok_or_else(|| CmdError::new("validation", "O repositório deste projeto (neste computador) não é o código do Giano."))
}

fn current_exe() -> CmdResult<PathBuf> {
    std::env::current_exe().map_err(|e| CmdError::new("internal", format!("Executável do Giano: {e}")))
}

#[tauri::command]
pub async fn giano_update_info(app: AppHandle, project_id: i64) -> CmdResult<GianoUpdateInfo> {
    let repo = giano_repo(&app, project_id).await?;
    let exe = current_exe()?;
    let running = crate::build_info();
    let built = match repo.clone() {
        Some(r) => {
            let current = running.clone();
            blocking(move || Ok(self_update::new_build(&r, &current).ok().flatten())).await?
        }
        None => None,
    };
    Ok(GianoUpdateInfo {
        available: repo.is_some(),
        running,
        built,
        install_path: self_update::install_path(&exe).display().to_string(),
        from_build_dir: self_update::in_build_dir(&exe),
        building: app.state::<AppState>().giano_build.lock().unwrap_or_else(|e| e.into_inner()).is_some(),
    })
}

#[derive(Clone, Serialize)]
struct GianoBuildEvent {
    line: String,
}

/// Build the Giano from the project's repository (`npm run tauri build -- --no-bundle`, minutes).
/// Each output line is a `giano_build` event. Returns the new build (not installed yet).
#[tauri::command]
pub async fn build_giano(app: AppHandle, project_id: i64) -> CmdResult<BuildInfo> {
    let repo = require_giano_repo(&app, project_id).await?;
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let state = app.state::<AppState>();
        let mut slot = state.giano_build.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            return Err(CmdError::new("validation", "O Giano já está sendo compilado."));
        }
        *slot = Some(cancel.clone());
    }
    let events = app.clone();
    let result = blocking(move || {
        Ok(self_update::build(&repo, Some(&cancel), &mut |line| {
            let _ = events.emit("giano_build", GianoBuildEvent { line: line.to_string() });
        })?)
    })
    .await;
    *app.state::<AppState>().giano_build.lock().unwrap_or_else(|e| e.into_inner()) = None;
    result
}

#[tauri::command]
pub fn cancel_giano_build(app: AppHandle) {
    if let Some(flag) = app.state::<AppState>().giano_build.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        flag.store(true, Ordering::SeqCst);
    }
}

/// Install the build of the project's repository and restart into it: the new app waits for
/// this one to close and opens the project (and the chat, with its permission mode; `message`
/// is sent to it). The interface asked the user first.
#[tauri::command]
pub async fn restart_giano(
    app: AppHandle,
    project_id: i64,
    chat_id: Option<i64>,
    mode: Option<String>,
    message: Option<String>,
) -> CmdResult<()> {
    // The chat's project (the screen may show another one by now).
    let project_id = match chat_id {
        Some(id) => read(&app, move |g| Ok(g.chats().get(id)?.project_id)).await?,
        None => project_id,
    };
    let repo = require_giano_repo(&app, project_id).await?;
    {
        let state = app.state::<AppState>();
        let busy = state.chats.lock().unwrap_or_else(|e| e.into_inner()).values().filter(|s| s.is_busy()).count();
        if busy > 0 {
            return Err(CmdError::new(
                "validation",
                "Há chat respondendo: espere a resposta terminar (ou pare-a) antes de reiniciar o Giano.",
            ));
        }
        if state.repo_check.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            return Err(CmdError::new("validation", "Há uma verificação do repositório em andamento: espere terminar."));
        }
        if state.giano_build.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            return Err(CmdError::new("validation", "O Giano ainda está sendo compilado."));
        }
    }
    let current = current_exe()?;
    let running = crate::build_info();
    let (dest, old, cli) = blocking(move || {
        let new_exe = self_update::built_exe(&repo);
        let built = self_update::read_build(&new_exe)?;
        if built == running {
            return Err(CmdError::new("validation", "O build da pasta é o mesmo que está aberto: compile antes."));
        }
        let dest = self_update::install_path(&current);
        let old = self_update::install(&new_exe, &dest)?;
        // The `giano` CLI from the same code (GIANO-27), never blocking the update. A debug
        // build (`npm run tauri dev`) reinstalls nothing.
        let cli = if cfg!(debug_assertions) { self_update::CliUpdate::NotInstalled } else { self_update::install_cli(&repo) };
        Ok((dest, old, cli))
    })
    .await?;
    let startup = Startup {
        wait_pid: Some(std::process::id()),
        project_id: Some(project_id),
        chat_id,
        mode,
        message,
        updated: true,
        cli_updated: cli == self_update::CliUpdate::Updated,
        cli_error: match cli {
            self_update::CliUpdate::Failed(why) => Some(why),
            _ => None,
        },
    };
    if let Err(e) = self_update::launch_detached(&dest, &startup.to_args()) {
        self_update::undo_install(&dest, old.as_deref());
        return Err(e.into());
    }
    // RunEvent::Exit ends the Claude Code processes of the chats.
    app.exit(0);
    Ok(())
}

// ---------------------------------------------------------------------------
// New version of the Giano (GIANO-19): Configurações → Versão
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct ReleaseInfo {
    /// The Giano's repository on this computer (the folder of a project that is its code).
    repo: Option<String>,
    /// That project's code.
    project: Option<String>,
}

/// The first project whose repository (on this computer) is the Giano's code.
async fn giano_release_repo(app: &AppHandle) -> CmdResult<Option<(String, PathBuf)>> {
    let codes = read(app, |g| Ok(g.projects().list(true)?.into_iter().map(|p| p.code).collect::<Vec<_>>())).await?;
    blocking(move || {
        for code in codes {
            if let Some(path) = config::repo_path(&code)? {
                if self_update::is_giano_source(&path) {
                    return Ok(Some((code, path)));
                }
            }
        }
        Ok(None)
    })
    .await
}

async fn require_release_repo(app: &AppHandle) -> CmdResult<PathBuf> {
    giano_release_repo(app).await?.map(|(_, p)| p).ok_or_else(|| {
        CmdError::new(
            "validation",
            "Nenhum projeto tem o repositório do Giano configurado neste computador (Repositório do projeto).",
        )
    })
}

#[tauri::command]
pub async fn release_info(app: AppHandle) -> CmdResult<ReleaseInfo> {
    let found = giano_release_repo(&app).await?;
    Ok(ReleaseInfo {
        repo: found.as_ref().map(|(_, p)| p.display().to_string()),
        project: found.map(|(c, _)| c),
    })
}

/// Versions, the last `vX.Y.Z` tag, the commits since it and what blocks a new version
/// (`git fetch` first; no database held).
#[tauri::command]
pub async fn release_plan(app: AppHandle) -> CmdResult<release::ReleasePlan> {
    let repo = require_release_repo(&app).await?;
    blocking(move || Ok(release::plan(&repo, true)?)).await
}

/// `git pull --ff-only` when `main` is behind `origin/main`.
#[tauri::command]
pub async fn release_pull(app: AppHandle) -> CmdResult<release::ReleasePlan> {
    let repo = require_release_repo(&app).await?;
    blocking(move || {
        release::pull(&repo)?;
        Ok(release::plan(&repo, false)?)
    })
    .await
}

/// Version files + commit "Versão X.Y.Z" + tag + `git push --atomic origin main vX.Y.Z`: the
/// release workflow publishes it. Undone locally when the push fails.
#[tauri::command]
pub async fn release_create(app: AppHandle, version: String) -> CmdResult<release::ReleaseResult> {
    let (code, repo) = giano_release_repo(&app).await?.ok_or_else(|| {
        CmdError::new(
            "validation",
            "Nenhum projeto tem o repositório do Giano configurado neste computador (Repositório do projeto).",
        )
    })?;
    let events = app.clone();
    let done = blocking(move || {
        let mut step = 0;
        Ok(release::release(&repo, &version, &mut |msg| {
            step += 1;
            emit_progress(&events, msg, step, 3);
        })?)
    })
    .await?;
    // A new version is a milestone (GIANO-23): the open revision of the released project
    // closes as "Versão X.Y.Z". The version is out already: a failure here is not an error.
    let summary = format!("Versão {}", done.version);
    let _ = run(&app, move |g| {
        if let Some(p) = g.projects().get_by_code(&code)? {
            if p.active {
                g.items().close_for(p.id, &summary)?;
            }
        }
        Ok(())
    })
    .await;
    Ok(done)
}
