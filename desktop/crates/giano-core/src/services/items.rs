//! Item service: the revision rules of a project's list.
//!
//! Every change to a project's list (create, edit, delete, status/priority/tags) goes into a
//! revision, inside a single transaction, using append-only temporal versions:
//!
//! * the current version is closed with `rev_end = N`;
//! * the new content is inserted with `rev_start = N`;
//! * deleting only closes the current version.
//!
//! A revision is a MILESTONE, not a change (GIANO-23). Every change goes into the project's
//! OPEN revision (opened by the first change after the previous one closed, shared by every
//! screen and computer), and it only closes:
//!
//! * at the turn of the day: the first change (or `roll_day`, on loading the project) on a
//!   later day than its opening closes it, dated at its last change, as "Alterações de
//!   DD/MM/AAAA"; an empty one just restarts its timer (no revision);
//! * on an export (`close_for`: "Exportação HTML"/"Exportação Claude"), so what was sent is
//!   always a closed revision;
//! * by hand (`close_revision`) or on a new version ("Versão X.Y.Z").
//!
//! `item_events` is the light log of what happened (created, status, archived, restored,
//! edited, with the time and the source), written on every change even when the version of
//! the open revision is rewritten or dropped.
//!
//! A revision that collects changes keeps only the NET change of each item: changing an item
//! again rewrites the version created by that revision (the only case where a version is
//! deleted: it was never part of a finished revision), and an item that goes back to what it
//! was leaves the revision. `revision_changes` has one line per item changed.
//!
//! Archiving is a versioned change too: the new version is a copy of the current content with
//! `archived = true` (restoring does the opposite). Archived items keep everything they had,
//! but they are read-only until restored and stay out of the normal list and the exports.
//!
//! Saving without a real change does not create a revision.
//!
//! Addenda: an addendum (`MERC-33.1`) is an item of its own, created from an existing item to
//! record a follow-up without touching the original. It keeps the original's number, has its
//! own content, status, revisions and archive state. The original cannot be deleted while it
//! has addenda.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::MutexGuard;

use serde::Serialize;

use crate::db::items::{self as repo, ItemEvent};
use crate::db::projects as projects_repo;
use crate::db::prs as prs_repo;
use crate::domain::{
    compare_items, is_github_pr, item_timeline, normalize_pr_url, pr_label, FieldChange, ItemChange, ItemData, ItemPr,
    ItemStatus, ItemView, PrState, Priority, Project, Revision, RevisionDiff, TimelineEntry,
};
use crate::error::{Error, Result};
use crate::github::PrStatus;
use crate::services::Giano;

/// Which items of a revision: every item, only the normal list, only the archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Archived {
    Any,
    No,
    Only,
}

impl Archived {
    fn keeps(self, view: &ItemView) -> bool {
        match self {
            Archived::Any => true,
            Archived::No => !view.data.archived,
            Archived::Only => view.data.archived,
        }
    }
}

/// `progress(done, total)`; on Turso every change is several round trips.
pub type Progress<'p> = Option<&'p mut dyn FnMut(usize, usize)>;

pub struct ItemService<'g> {
    pub(crate) g: &'g Giano,
}

/// The revision that receives a change.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Target {
    project_id: i64,
    number: i64,
    /// `false`: the row is written together with the first change. Rows are referred to by
    /// `(project_id, number)`, so a new one never needs its id read back.
    exists: bool,
}

/// State of an `ItemService::batch` in progress (kept in `Giano::batch`).
#[derive(Debug, Default)]
pub(crate) struct BatchState {
    targets: Vec<Target>,
}

/// The summary of a revision: the given text, or its only change, or a count.
fn revision_summary(text: &str, lines: &[String]) -> String {
    if !text.is_empty() {
        text.to_string()
    } else if lines.len() == 1 {
        lines[0].clone()
    } else {
        format!("{} itens alterados", lines.len())
    }
}

fn created_line(view: &ItemView, title: &str) -> String {
    match view.parent_code() {
        Some(parent) => format!("{} criado (adendo de {parent}): {title}", view.code()),
        None => format!("{} criado: {title}", view.code()),
    }
}

fn change_line(view: &ItemView, changes: &[FieldChange]) -> String {
    let described: Vec<String> = changes.iter().map(|c| c.describe()).collect();
    format!("{}: {}", view.code(), described.join("; "))
}

/// The date part of an ISO date-time (`2026-03-10T09:00:00` → `2026-03-10`).
fn day_of(iso: &str) -> &str {
    iso.get(..10).unwrap_or(iso)
}

fn not_found() -> Error {
    Error::validation("Item não encontrado ou excluído.")
}

/// Statuses that linking a pull request moves to "Desenvolvido" (it was not done before).
pub const BEFORE_DEVELOPED: [ItemStatus; 4] =
    [ItemStatus::Open, ItemStatus::Analysis, ItemStatus::Approved, ItemStatus::InProgress];

/// What `link_pr` did: items linked now, items that already had the PR, and the new views of
/// the items whose status changed to "Desenvolvido".
#[derive(Debug, Clone, Default, Serialize)]
pub struct PrLinkResult {
    pub url: String,
    pub label: String,
    pub linked: Vec<ItemView>,
    pub already: Vec<ItemView>,
    pub changed: Vec<ItemView>,
}

/// What `link_group_pr` did: `already` = the group had the PR (nothing changed); `changed` =
/// the new views of its items moved to "Desenvolvido".
#[derive(Debug, Clone, Serialize)]
pub struct GroupPrLinkResult {
    pub url: String,
    pub label: String,
    pub group: crate::domain::ItemGroup,
    pub already: bool,
    pub changed: Vec<ItemView>,
}

/// What `auto_archive_all` did: the items archived and the groups archived with them
/// (GIANO-18.3: every item of the group archived, at least one "Concluído").
#[derive(Debug, Clone, Default, Serialize)]
pub struct AutoArchived {
    pub items: Vec<ItemView>,
    pub groups: Vec<crate::domain::ItemGroup>,
}

fn archived_read_only(view: &ItemView) -> Error {
    Error::validation(format!("{} está arquivado: restaure-o para a lista antes de editar.", view.code()))
}

impl<'g> ItemService<'g> {
    fn db(&self) -> &crate::db::Database {
        &self.g.db
    }

    fn project(&self, project_id: i64) -> Result<Project> {
        projects_repo::get(self.db(), project_id)?.ok_or_else(|| Error::validation("Projeto não encontrado."))
    }

    // -- revisions ----------------------------------------------------------

    pub fn latest_revision(&self, project_id: i64) -> Result<i64> {
        repo::latest_revision_number(self.db(), project_id)
    }

    /// All revisions of a project, newest first.
    pub fn revisions(&self, project_id: i64) -> Result<Vec<Revision>> {
        repo::list_revisions(self.db(), project_id)
    }

    pub fn revision(&self, project_id: i64, number: i64) -> Result<Option<Revision>> {
        repo::get_revision(self.db(), project_id, number)
    }

    /// The latest revision of a project with its changes (open or not), one query: what the
    /// list shows above the items after a change (GIANO-15.3).
    pub fn latest_revision_full(&self, project_id: i64) -> Result<Option<Revision>> {
        repo::get_latest_revision(self.db(), project_id)
    }

    /// The open revision of a project (always its latest), if any.
    pub fn get_open_revision(&self, project_id: i64) -> Result<Option<Revision>> {
        repo::get_open_revision(self.db(), project_id)
    }

    /// The open revision of the project: every change goes into it (GIANO-23: there is always
    /// one, opened by the first change). If none is open, an empty one is opened. `summary` is
    /// set when the open revision has none yet.
    pub fn open_revision(&self, project_id: i64, summary: &str) -> Result<Revision> {
        self.db().transaction(|| {
            if !self.project(project_id)?.active {
                return Err(Error::validation("Projeto arquivado: somente leitura."));
            }
            let target = self.target(project_id, None)?;
            if !target.exists {
                repo::insert_revision(self.db(), project_id, target.number, &self.g.now_iso(), summary.trim(), true)?;
            }
            let rev = repo::get_revision(self.db(), project_id, target.number)?.ok_or_else(not_found)?;
            if !summary.trim().is_empty() && rev.summary.is_empty() {
                let last = repo::last_revision(self.db(), project_id)?.ok_or_else(not_found)?;
                repo::update_revision(self.db(), last.id, summary.trim(), true, None)?;
                return repo::get_revision(self.db(), project_id, target.number)?.ok_or_else(not_found);
            }
            Ok(rev)
        })
    }

    /// Close the open revision (its date becomes the closing time). `summary` replaces the
    /// one given when opening; without any, the summary is the only change or a count. A
    /// revision that ended up with no change is removed (returns `None`).
    pub fn close_revision(&self, project_id: i64, summary: Option<&str>) -> Result<Option<Revision>> {
        self.db().transaction(|| {
            let last = repo::last_revision(self.db(), project_id)?
                .filter(|l| l.is_open)
                .ok_or_else(|| Error::validation("Não há revisão aberta neste projeto."))?;
            let rev = repo::get_revision(self.db(), project_id, last.number)?.ok_or_else(not_found)?;
            let lines: Vec<String> = rev.changes.iter().map(|c| c.summary.clone()).collect();
            if lines.is_empty() {
                repo::delete_revision(self.db(), last.id)?;
                return Ok(None);
            }
            let text = summary.map_or(rev.summary.clone(), |s| s.trim().to_string());
            let now = self.g.now_iso();
            repo::update_revision(self.db(), last.id, &revision_summary(&text, &lines), false, Some(&now))?;
            repo::get_revision(self.db(), project_id, last.number)
        })
    }

    /// A milestone (GIANO-23: an export, a new version): close the open revision with
    /// `summary` if it has changes (an empty one is dropped). Returns the number of the latest
    /// closed revision (0: none), the one the milestone refers to.
    pub fn close_for(&self, project_id: i64, summary: &str) -> Result<i64> {
        self.db().transaction(|| {
            let Some(last) = repo::last_revision(self.db(), project_id)? else { return Ok(0) };
            if last.is_open {
                let rev = repo::get_revision(self.db(), project_id, last.number)?.ok_or_else(not_found)?;
                if rev.changes.is_empty() {
                    repo::delete_revision(self.db(), last.id)?;
                    return Ok(last.number - 1);
                }
                repo::update_revision(self.db(), last.id, summary, false, Some(&self.g.now_iso()))?;
            }
            Ok(last.number)
        })
    }

    /// The turn of the day on loading a project (GIANO-23): an open revision opened on an
    /// earlier day closes (with changes) or restarts its timer (empty). Returns `true` when a
    /// revision closed. One query when there is nothing to do.
    pub fn roll_day(&self, project_id: i64) -> Result<bool> {
        self.db().transaction(|| {
            let Some(last) = repo::last_revision(self.db(), project_id)?.filter(|l| l.is_open) else {
                return Ok(false);
            };
            let now = self.g.now_iso();
            if day_of(&last.created_at) >= day_of(&now) {
                return Ok(false);
            }
            repo::roll_open_revision(self.db(), last.id, &now)
        })
    }

    /// Whether `roll_day` has anything to do (`last` = the project's latest revision), so a
    /// reader can tell whether the writer is needed at all.
    pub fn day_turned(&self, project_id: i64) -> Result<bool> {
        let Some(last) = repo::last_revision(self.db(), project_id)?.filter(|l| l.is_open) else { return Ok(false) };
        Ok(day_of(&last.created_at) < day_of(&self.g.now_iso()))
    }

    /// Make every change inside `f` in ONE transaction (all or nothing), knowing the open
    /// revision once. Nested calls join the outer batch. (`summary` is kept for compatibility:
    /// the changes go into the open revision, which keeps its own summary.)
    pub fn batch<T>(&self, _summary: &str, f: impl FnOnce() -> Result<T>) -> Result<T> {
        if self.batch_state().is_some() {
            return f();
        }
        self.db().transaction(|| {
            *self.batch_state() = Some(BatchState { targets: Vec::new() });
            let result = f();
            self.batch_state().take();
            result
        })
    }

    /// Kept for compatibility (GIANO-23: the open revision keeps its own summary).
    pub fn set_batch_summary(&self, _summary: &str) {}

    fn batch_state(&self) -> MutexGuard<'_, Option<BatchState>> {
        self.g.batch.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The open revision a change of `project_id` goes into (one query, unless the batch
    /// already knows it or `last` brings the project's latest revision, read with the item).
    /// An open revision of an earlier day is closed first (`roll_open_revision`: one more
    /// statement, once a day); without an open revision the next number is opened with the
    /// first change.
    fn target(&self, project_id: i64, last: Option<Option<repo::LastRevision>>) -> Result<Target> {
        let known = self
            .batch_state()
            .as_ref()
            .and_then(|b| b.targets.iter().find(|t| t.project_id == project_id).copied());
        if let Some(t) = known {
            return Ok(t);
        }
        let last = match last {
            Some(last) => last,
            None => repo::last_revision(self.db(), project_id)?,
        };
        let target = match last {
            Some(l) if l.is_open => {
                let now = self.g.now_iso();
                if day_of(&l.created_at) < day_of(&now) && repo::roll_open_revision(self.db(), l.id, &now)? {
                    Target { project_id, number: l.number + 1, exists: false }
                } else {
                    Target { project_id, number: l.number, exists: true }
                }
            }
            _ => Target {
                project_id,
                number: last.map_or(0, |l| l.number) + 1,
                exists: false,
            },
        };
        if let Some(b) = self.batch_state().as_mut() {
            b.targets.push(target);
        }
        Ok(target)
    }

    /// Record the net change of an item in `target` (`None`: no net change). Deferred: no
    /// round trip (the revision row, when new, goes first in the same queue).
    fn record(&self, target: &mut Target, item_id: i64, line: Option<&str>) -> Result<()> {
        if !target.exists {
            let Some(_) = line else { return Ok(()) };
            repo::insert_revision_deferred(self.db(), target.project_id, target.number, &self.g.now_iso(), "", true)?;
            target.exists = true;
            if let Some(b) = self.batch_state().as_mut() {
                if let Some(t) = b.targets.iter_mut().find(|t| t.project_id == target.project_id) {
                    *t = *target;
                }
            }
        }
        match line {
            None => repo::delete_change(self.db(), target.project_id, target.number, item_id),
            Some(line) => repo::set_change(self.db(), target.project_id, target.number, item_id, line),
        }
    }

    /// The events of a change from `before` to `after` (`kind`, `from`, `to`).
    fn events_of(&self, item_id: i64, at: &str, before: &ItemData, after: &ItemData, revision: i64) -> Vec<ItemEvent> {
        let event = |kind: &str, from: Option<String>, to: Option<String>| ItemEvent {
            item_id,
            at: at.to_string(),
            kind: kind.to_string(),
            from_status: from,
            to_status: to,
            source: self.g.event_source().to_string(),
            revision,
        };
        let mut out = Vec::new();
        if before.archived != after.archived {
            out.push(event(if after.archived { "archived" } else { "restored" }, None, None));
        }
        if before.status != after.status {
            out.push(event("status", Some(before.status.value().to_string()), Some(after.status.value().to_string())));
        }
        let same_flags = ItemData { status: after.status, archived: after.archived, ..before.clone() };
        if !compare_items(&same_flags, after).is_empty() {
            out.push(event("edited", None, None));
        }
        out
    }

    fn created_event(&self, item_id: i64, at: &str, data: &ItemData, revision: i64) -> ItemEvent {
        ItemEvent {
            item_id,
            at: at.to_string(),
            kind: "created".into(),
            from_status: None,
            to_status: Some(data.status.value().to_string()),
            source: self.g.event_source().to_string(),
            revision,
        }
    }

    /// The light log of an item (GIANO-23), oldest first.
    pub fn events(&self, item_id: i64) -> Result<Vec<ItemEvent>> {
        repo::item_events(self.db(), item_id)
    }

    // -- queries ------------------------------------------------------------

    /// The list at revision `rev` (default: latest).
    pub fn list_items(&self, project_id: i64, rev: Option<i64>, archived: Archived) -> Result<Vec<ItemView>> {
        let rev = match rev {
            Some(r) => r,
            None => self.latest_revision(project_id)?,
        };
        let mut items = repo::list_at_revision(self.db(), project_id, rev)?;
        items.retain(|v| archived.keeps(v));
        Ok(items)
    }

    pub fn get(&self, item_id: i64, rev: Option<i64>) -> Result<Option<ItemView>> {
        match rev {
            None => repo::get_current(self.db(), item_id),
            Some(rev) => repo::get_at_revision(self.db(), item_id, rev),
        }
    }

    /// Find a current item by its identifier, e.g. `MERC-12` or `MERC-12.1`.
    pub fn get_by_code(&self, code: &str) -> Result<Option<ItemView>> {
        let code = code.trim();
        let Some((prefix, reference)) = code.rsplit_once('-') else { return Ok(None) };
        let (number, addendum) = reference.split_once('.').unwrap_or((reference, ""));
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if prefix.is_empty() || !digits(number) || (!addendum.is_empty() && !digits(addendum)) {
            return Ok(None);
        }
        let (Ok(number), Ok(addendum)) =
            (number.parse::<i64>(), if addendum.is_empty() { Ok(0) } else { addendum.parse::<i64>() })
        else {
            return Ok(None);
        };
        let Some(project) = projects_repo::get_by_code(self.db(), prefix)? else { return Ok(None) };
        repo::get_current_by_number(self.db(), project.id, number, addendum)
    }

    /// The original item of an addendum, at revision `rev` (default: latest).
    pub fn parent(&self, view: &ItemView, rev: Option<i64>) -> Result<Option<ItemView>> {
        if !view.is_addendum() {
            return Ok(None);
        }
        match rev {
            None => repo::get_current_by_number(self.db(), view.project_id, view.number, 0),
            Some(rev) => repo::get_by_number_at_revision(self.db(), view.project_id, view.number, 0, rev),
        }
    }

    /// The addenda of an item (archived ones included), at revision `rev`.
    pub fn addenda(&self, view: &ItemView, rev: Option<i64>) -> Result<Vec<ItemView>> {
        let rev = match rev {
            Some(r) => r,
            None => self.latest_revision(view.project_id)?,
        };
        repo::addenda_at_revision(self.db(), view.project_id, view.number, rev)
    }

    pub fn history(&self, item_id: i64) -> Result<Vec<ItemView>> {
        repo::item_history(self.db(), item_id)
    }

    /// The timeline of an item (GIANO-12): when it changed, revision by revision (by its events
    /// where it has them, GIANO-23), and the PRs linked to it and when it joined its group,
    /// oldest first. Five queries, whatever the size of the history.
    pub fn timeline(&self, item_id: i64) -> Result<Vec<TimelineEntry>> {
        let history = repo::item_history(self.db(), item_id)?;
        let Some(first) = history.first() else {
            return Err(not_found());
        };
        let revisions = repo::item_revisions(self.db(), first.project_id, item_id)?;
        let events = repo::item_events(self.db(), item_id)?;
        let prs = prs_repo::for_item(self.db(), item_id)?;
        let group = crate::db::groups::membership_of(self.db(), item_id)?;
        Ok(item_timeline(&history, &revisions, &events, &prs, group.as_ref().map(|(g, at)| (g, at.as_str()))))
    }

    pub fn all_tags(&self) -> Result<Vec<String>> {
        repo::all_tags(self.db())
    }

    // -- changes ------------------------------------------------------------

    pub fn create(&self, project_id: i64, data: &ItemData, source_note_id: Option<i64>) -> Result<ItemView> {
        let data = data.normalized()?;
        self.db().transaction(|| {
            let project = self.project(project_id)?;
            if !project.active {
                return Err(Error::validation("Projeto arquivado: não é possível criar itens."));
            }
            let mut target = self.target(project_id, None)?;
            let now = self.g.now_iso();
            let (item_id, number, _) = repo::insert_next_item(self.db(), project_id, None, source_note_id, &now)?;
            let version_id = repo::insert_version(self.db(), item_id, target.number, &data)?;
            let line = format!("{}-{number} criado: {}", project.code, data.title);
            self.record(&mut target, item_id, Some(&line))?;
            repo::insert_events(self.db(), &[self.created_event(item_id, &now, &data, target.number)])?;
            Ok(ItemView {
                item_id,
                project_id,
                project_code: project.code.clone(),
                number,
                version_id,
                rev_start: target.number,
                rev_end: None,
                source_note_id,
                addendum: 0,
                created_at: now,
                control_date: None,
                data,
            })
        })
    }

    /// Create an addendum of an item (`MERC-33` → `MERC-33.1`), one new revision. Asking for
    /// an addendum of an addendum attaches it to the same original (`MERC-33.1` → `MERC-33.2`).
    pub fn create_addendum(&self, item_id: i64, data: &ItemData, source_note_id: Option<i64>) -> Result<ItemView> {
        let data = data.normalized()?;
        self.db().transaction(|| {
            let base = repo::get_current_for_change(self.db(), item_id)?.ok_or_else(not_found)?;
            if !base.project_active {
                return Err(Error::validation("Projeto arquivado: não é possível criar adendos."));
            }
            let base_view = &base.view;
            if base_view.is_addendum()
                && repo::get_current_by_number(self.db(), base_view.project_id, base_view.number, 0)?.is_none()
            {
                return Err(Error::validation(format!(
                    "O item original {} foi excluído.",
                    base_view.parent_code().unwrap_or_default()
                )));
            }
            let mut target = self.target(base_view.project_id, Some(base.last))?;
            let now = self.g.now_iso();
            let (new_id, number, addendum) =
                repo::insert_next_item(self.db(), base_view.project_id, Some(base_view.number), source_note_id, &now)?;
            let version_id = repo::insert_version(self.db(), new_id, target.number, &data)?;
            let new = ItemView {
                item_id: new_id,
                project_id: base_view.project_id,
                project_code: base_view.project_code.clone(),
                number,
                version_id,
                rev_start: target.number,
                rev_end: None,
                source_note_id,
                addendum,
                created_at: now.clone(),
                control_date: None,
                data: data.clone(),
            };
            self.record(&mut target, new_id, Some(&created_line(&new, &data.title)))?;
            repo::insert_events(self.db(), &[self.created_event(new_id, &now, &data, target.number)])?;
            Ok(new)
        })
    }

    /// Save new content. Returns the new view, or `None` if nothing changed.
    pub fn update(&self, item_id: i64, data: &ItemData) -> Result<Option<ItemView>> {
        let data = data.normalized()?;
        self.change(item_id, |_| Ok(data))
    }

    /// Change an item from its current content (`edit(current) -> new content`): one query
    /// reads the item and its project's latest revision, and the view returned is built in
    /// memory (nothing is read back). Refuses archived items; never archives or restores.
    fn change(&self, item_id: i64, edit: impl FnOnce(&ItemData) -> Result<ItemData>) -> Result<Option<ItemView>> {
        self.db().transaction(|| {
            let current = repo::get_current_for_change(self.db(), item_id)?.ok_or_else(not_found)?;
            if current.view.data.archived {
                return Err(archived_read_only(&current.view));
            }
            let mut data = edit(&current.view.data)?.normalized()?;
            // Archiving has its own operation; an edit never archives or restores.
            data.archived = false;
            let last = current.last;
            Ok(self.save_many(vec![(current.view, data)], Some(last))?.pop().flatten())
        })
    }

    /// Save new content for several items (at most once each; a caller-held transaction or
    /// batch). Returns, for each, the new view, or `None` if nothing changed.
    ///
    /// A fixed number of round trips whatever the number of items: closing the current
    /// versions, the tags, the search rows and the revision lines are deferred, the new
    /// versions go in one multi-row INSERT, and the views are built in memory. Items already
    /// changed in the target revision (an open revision or a batch that collects) need the
    /// version before it: one more query for all of them.
    ///
    /// `last`: the latest revision of the (single) project, when the caller read it already.
    pub(crate) fn save_many(
        &self,
        todo: Vec<(ItemView, ItemData)>,
        last: Option<Option<repo::LastRevision>>,
    ) -> Result<Vec<Option<ItemView>>> {
        let mut out: Vec<Option<ItemView>> = vec![None; todo.len()];
        let mut targets: HashMap<i64, Target> = HashMap::new();
        // (index, line); line None = the line is computed against the version before.
        let mut inserts: Vec<(usize, Option<String>)> = Vec::new();
        let mut rewrites: Vec<usize> = Vec::new();
        let mut events: Vec<ItemEvent> = Vec::new();
        let mut at: Option<String> = None;
        for (i, (current, data)) in todo.iter().enumerate() {
            let changes = compare_items(&current.data, data);
            if changes.is_empty() {
                continue;
            }
            let target = match targets.get(&current.project_id) {
                Some(t) => *t,
                None => {
                    let t = self.target(current.project_id, last.clone())?;
                    targets.insert(current.project_id, t);
                    t
                }
            };
            let now = at.get_or_insert_with(|| self.g.now_iso()).clone();
            events.extend(self.events_of(current.item_id, &now, &current.data, data, target.number));
            if current.rev_start == target.number {
                rewrites.push(i);
            } else {
                inserts.push((i, Some(change_line(current, &changes))));
            }
        }
        // Already changed in this revision: keep only the net change, rewriting the version
        // this revision created (or dropping it, back to what it was).
        let mut befores: HashMap<i64, ItemView> = HashMap::new();
        let mut by_rev: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
        for &i in &rewrites {
            let current = &todo[i].0;
            by_rev.entry(current.rev_start - 1).or_default().push(current.item_id);
        }
        for (rev, ids) in by_rev {
            for v in repo::get_many_at_revision(self.db(), &ids, rev)? {
                befores.insert(v.item_id, v);
            }
        }
        let mut lines: HashMap<usize, Option<String>> = HashMap::new();
        for &i in &rewrites {
            let (current, data) = &todo[i];
            let target = targets.get_mut(&current.project_id).expect("target of a change");
            repo::delete_version(self.db(), current.version_id)?;
            match befores.get(&current.item_id) {
                Some(before) if compare_items(&before.data, data).is_empty() => {
                    // Back to what it was: the item leaves the revision.
                    repo::reopen_version(self.db(), before.version_id)?;
                    self.record(target, current.item_id, None)?;
                    out[i] = Some(ItemView { rev_end: None, control_date: current.control_date.clone(), ..before.clone() });
                }
                Some(before) => {
                    lines.insert(i, Some(change_line(current, &compare_items(&before.data, data))));
                    inserts.push((i, None));
                }
                // Created in this revision.
                None => {
                    lines.insert(i, Some(created_line(current, &data.title)));
                    inserts.push((i, None));
                }
            }
        }
        for (i, _) in &inserts {
            let current = &todo[*i].0;
            if current.rev_start != targets[&current.project_id].number {
                repo::close_version(self.db(), current.version_id, targets[&current.project_id].number)?;
            }
        }
        let rows: Vec<(i64, i64, &ItemData)> = inserts
            .iter()
            .map(|(i, _)| (todo[*i].0.item_id, targets[&todo[*i].0.project_id].number, &todo[*i].1))
            .collect();
        let version_ids = repo::insert_versions(self.db(), &rows)?;
        for ((i, line), version_id) in inserts.into_iter().zip(version_ids) {
            let (current, data) = &todo[i];
            let line = line.or_else(|| lines.remove(&i).flatten()).expect("line of a change");
            let target = targets.get_mut(&current.project_id).expect("target of a change");
            self.record(target, current.item_id, Some(&line))?;
            out[i] = Some(ItemView {
                version_id,
                rev_start: target.number,
                rev_end: None,
                data: data.clone(),
                ..current.clone()
            });
        }
        // The record of what happened, also when the item went back to what it was.
        if !events.is_empty() {
            repo::insert_events(self.db(), &events)?;
        }
        Ok(out)
    }

    /// Move an item to the archive, keeping all its content (new revision).
    pub fn archive(&self, item_id: i64) -> Result<ItemView> {
        self.set_archived(item_id, true)
    }

    /// Bring an archived item back to the normal list (new revision).
    pub fn unarchive(&self, item_id: i64) -> Result<ItemView> {
        self.set_archived(item_id, false)
    }

    fn set_archived(&self, item_id: i64, archived: bool) -> Result<ItemView> {
        self.db().transaction(|| {
            let current = repo::get_current_for_change(self.db(), item_id)?.ok_or_else(not_found)?;
            if current.view.data.archived == archived {
                let state = if archived { "já está arquivado" } else { "não está arquivado" };
                return Err(Error::validation(format!("{} {state}.", current.view.code())));
            }
            if !current.project_active {
                return Err(Error::validation("Projeto arquivado: somente leitura."));
            }
            let data = ItemData { archived, ..current.view.data.clone() };
            let last = current.last;
            self.save_many(vec![(current.view, data)], Some(last))?.pop().flatten().ok_or_else(not_found)
        })
    }

    /// The current views of these items (each once, in the order given), in ONE query; a
    /// missing or deleted item is refused.
    fn require_many(&self, item_ids: &[i64]) -> Result<Vec<ItemView>> {
        let mut seen = HashSet::new();
        let ids: Vec<i64> = item_ids.iter().copied().filter(|id| seen.insert(*id)).collect();
        let mut found: HashMap<i64, ItemView> =
            repo::get_current_many(self.db(), &ids)?.into_iter().map(|v| (v.item_id, v)).collect();
        ids.iter().map(|id| found.remove(id).ok_or_else(not_found)).collect()
    }

    /// Refuse a change when one of these projects is archived (read-only).
    fn require_active(&self, project_ids: impl IntoIterator<Item = i64>) -> Result<()> {
        let ids: BTreeSet<i64> = project_ids.into_iter().collect();
        for project_id in ids {
            if !self.project(project_id)?.active {
                return Err(Error::validation("Projeto arquivado: somente leitura."));
            }
        }
        Ok(())
    }

    /// Archive (`archived = true`) or restore several items in ONE revision (per project; with
    /// an open revision, into it), skipping items already in that state, all in one
    /// transaction: either every item changes or none does. Returns the new views, in the
    /// order of `item_ids`. `progress(done, total)` as in `set_status_many`.
    pub fn set_archived_many(
        &self,
        item_ids: &[i64],
        archived: bool,
        mut progress: Progress<'_>,
    ) -> Result<Vec<ItemView>> {
        self.batch("", || {
            let todo: Vec<ItemView> =
                self.require_many(item_ids)?.into_iter().filter(|v| v.data.archived != archived).collect();
            self.require_active(todo.iter().map(|v| v.project_id))?;
            let what = if archived { "arquivados" } else { "restaurados do arquivo" };
            self.set_batch_summary(&format!("{} itens {what}", todo.len()));
            let total = todo.len();
            if let Some(p) = progress.as_mut() {
                p(0, total);
            }
            let pairs = todo
                .into_iter()
                .map(|v| {
                    let data = ItemData { archived, ..v.data.clone() };
                    (v, data)
                })
                .collect();
            let changed: Vec<ItemView> = self.save_many(pairs, None)?.into_iter().flatten().collect();
            if let Some(p) = progress.as_mut().filter(|_| total > 0) {
                p(changed.len(), total);
            }
            Ok(changed)
        })
    }

    /// Automatic archiving (GIANO-4): archive the items of the project that have been
    /// "Concluído" for longer than its `auto_archive_days`, all in ONE revision ("Arquivamento
    /// automático"; with an open revision, into it). Off, or an archived (read-only) project:
    /// nothing. One query finds them (`repo::done_before`). Returns the archived items.
    pub fn auto_archive(&self, project: &Project) -> Result<Vec<ItemView>> {
        Ok(self.auto_archive_all(project)?.items)
    }

    /// `auto_archive` plus the groups (GIANO-18.3): a group of an item archived now is archived
    /// too when all its items are archived and at least one is "Concluído" (one statement;
    /// groups are not versioned). A group restored by hand stays restored: only a new automatic
    /// archiving of one of its items archives it again.
    pub fn auto_archive_all(&self, project: &Project) -> Result<AutoArchived> {
        let due = self.auto_archive_due(project)?;
        if due.is_empty() {
            return Ok(AutoArchived::default());
        }
        self.g.acting("auto_archive", || self.batch("", || {
            let pairs = due
                .into_iter()
                .map(|v| {
                    let data = ItemData { archived: true, ..v.data.clone() };
                    (v, data)
                })
                .collect();
            let items: Vec<ItemView> = self.save_many(pairs, None)?.into_iter().flatten().collect();
            self.set_batch_summary(&format!("Arquivamento automático: {} itens", items.len()));
            let ids: Vec<i64> = items.iter().map(|v| v.item_id).collect();
            let group_ids = crate::db::groups::archive_done(self.db(), &ids)?;
            let groups = if group_ids.is_empty() {
                Vec::new()
            } else {
                crate::db::groups::for_project(self.db(), project.id)?.into_iter().filter(|g| group_ids.contains(&g.id)).collect()
            };
            Ok(AutoArchived { items, groups })
        }))
    }

    /// The items `auto_archive` would archive now (one query; nothing when it is off), so a
    /// reader can tell whether the writer is needed at all.
    pub fn auto_archive_due(&self, project: &Project) -> Result<Vec<ItemView>> {
        let Some(days) = project.auto_archive_days.filter(|d| *d > 0) else { return Ok(Vec::new()) };
        if !project.active {
            return Ok(Vec::new());
        }
        let cutoff = crate::services::iso(self.g.now() - chrono::Duration::days(days));
        repo::done_before(self.db(), project.id, &cutoff)
    }

    fn require(&self, item_id: i64) -> Result<ItemView> {
        repo::get_current(self.db(), item_id)?.ok_or_else(not_found)
    }

    // -- control date (not versioned) -----------------------------------------

    /// Set (`YYYY-MM-DD`) or clear (`None`) the control date of these items. It is not part
    /// of the item's content: no revision, the same at every revision. Returns the current
    /// views, in the order of `item_ids`. (The export sets it with the repository directly,
    /// without a query per item.)
    pub fn set_control_date(&self, item_ids: &[i64], day: Option<&str>) -> Result<Vec<ItemView>> {
        let day = match day {
            Some(d) => Some(
                chrono::NaiveDate::parse_from_str(d.trim(), "%Y-%m-%d")
                    .map_err(|_| Error::validation(format!("Data de controle inválida: '{d}'.")))?
                    .format("%Y-%m-%d")
                    .to_string(),
            ),
            None => None,
        };
        self.db().transaction(|| {
            let mut views = item_ids.iter().map(|&id| self.require(id)).collect::<Result<Vec<_>>>()?;
            let projects: HashSet<i64> = views.iter().map(|v| v.project_id).collect();
            for project_id in projects {
                if !self.project(project_id)?.active {
                    return Err(Error::validation("Projeto arquivado: somente leitura."));
                }
            }
            repo::set_control_date(self.db(), item_ids, day.as_deref())?;
            for v in &mut views {
                v.control_date = day.clone();
            }
            Ok(views)
        })
    }

    // -- pull requests (not versioned) -----------------------------------------

    pub fn prs(&self, item_id: i64) -> Result<Vec<ItemPr>> {
        prs_repo::for_item(self.db(), item_id)
    }

    /// The PRs of these items, by item id (one query; items without PRs are absent).
    pub fn prs_of(&self, item_ids: &[i64]) -> Result<BTreeMap<i64, Vec<ItemPr>>> {
        prs_repo::for_items(self.db(), item_ids)
    }

    /// The PRs of every item of a project, by item id (one query).
    pub fn prs_by_item(&self, project_id: i64) -> Result<BTreeMap<i64, Vec<ItemPr>>> {
        prs_repo::for_project(self.db(), project_id)
    }

    /// Link a pull request to these items. The ones still before "Desenvolvido" (open, in
    /// analysis, approved, in progress) move to it, all in ONE revision (or into the open one);
    /// done/discarded items keep their status. The link itself is not versioned. All or nothing.
    pub fn link_pr(&self, item_ids: &[i64], url: &str, set_developed: bool) -> Result<PrLinkResult> {
        let url = normalize_pr_url(url, true)?;
        let mut seen = HashSet::new();
        let ids: Vec<i64> = item_ids.iter().copied().filter(|id| seen.insert(*id)).collect();
        if ids.is_empty() {
            return Err(Error::validation("Informe ao menos um item."));
        }
        let label = pr_label(&url);
        self.g.acting("pr", || self.batch(&format!("PR {label}"), || {
            let mut result = PrLinkResult { url: url.clone(), label: label.clone(), ..Default::default() };
            let views = self.require_many(&ids)?;
            self.require_active(views.iter().map(|v| v.project_id))?;
            if let Some(v) = views.iter().find(|v| v.data.archived) {
                return Err(Error::validation(format!(
                    "{} está arquivado: restaure-o antes de vincular um PR.",
                    v.code()
                )));
            }
            let has: HashSet<i64> =
                prs_repo::items_with(self.db(), &ids, &url)?.into_iter().collect();
            let now = self.g.now_iso();
            let mut to_link = Vec::new();
            let mut todo = Vec::new();
            for current in views {
                if has.contains(&current.item_id) {
                    result.already.push(current);
                    continue;
                }
                to_link.push(current.item_id);
                if set_developed && BEFORE_DEVELOPED.contains(&current.data.status) {
                    let data = ItemData { status: ItemStatus::Developed, ..current.data.clone() }.normalized()?;
                    todo.push((current.clone(), data));
                }
                result.linked.push(current);
            }
            prs_repo::insert_many(self.db(), &to_link, &url, &now)?;
            result.changed = self.save_many(todo, None)?.into_iter().flatten().collect();
            Ok(result)
        }))
    }

    /// The GitHub pull requests of a project still worth reading (never read, or open), each
    /// URL once. Merged and closed PRs are final and not asked again.
    pub fn prs_to_check(&self, project_id: i64) -> Result<Vec<String>> {
        let mut seen = HashSet::new();
        Ok(prs_repo::states_of_project(self.db(), project_id)?
            .into_iter()
            .filter(|(url, state)| matches!(state, None | Some(PrState::Open)) && is_github_pr(url))
            .map(|(url, _)| url)
            .filter(|u| seen.insert(u.clone()))
            .collect())
    }

    /// Store the statuses read from GitHub (`github::read_statuses`). Not versioned: no
    /// revision, the items do not change (only the user moves them to "Concluído"). Returns
    /// how many PRs changed status.
    pub fn store_pr_statuses(&self, project_id: i64, statuses: &[(String, PrStatus)]) -> Result<usize> {
        if statuses.is_empty() {
            return Ok(0);
        }
        let before: HashMap<String, Option<PrState>> =
            prs_repo::states_of_project(self.db(), project_id)?.into_iter().collect();
        let now = self.g.now_iso();
        self.db().transaction(|| {
            let mut changed = 0;
            for (url, s) in statuses {
                prs_repo::set_state(self.db(), url, s.state, s.merged_at.as_deref(), &now)?;
                if before.get(url).is_some_and(|old| *old != Some(s.state)) {
                    changed += 1;
                }
            }
            Ok(changed)
        })
    }

    /// Remove a pull request from an item (the status does not change).
    pub fn unlink_pr(&self, item_id: i64, url: &str) -> Result<()> {
        let current = self.require(item_id)?;
        if !self.project(current.project_id)?.active {
            return Err(Error::validation("Projeto arquivado: somente leitura."));
        }
        let url = normalize_pr_url(url, false)?;
        if prs_repo::delete(self.db(), item_id, &url)? == 0 {
            if let Some(code) = prs_repo::for_item(self.db(), item_id)?.into_iter().find(|p| p.url == url).and_then(|p| p.group_code) {
                return Err(Error::validation(format!("Esse PR é do grupo {code}: desvincule-o do grupo.")));
            }
            return Err(Error::validation(format!("Esse PR não está vinculado a {}.", current.code())));
        }
        Ok(())
    }

    /// Link a pull request to a group (GIANO-18.2: one PR for the whole group). Its items show
    /// it as theirs; the ones still before "Desenvolvido" move to it, in ONE revision (or into
    /// the open one), like `link_pr`. Archived items are left as they are. The link itself is
    /// not versioned.
    pub fn link_group_pr(&self, group_id: i64, url: &str, set_developed: bool) -> Result<GroupPrLinkResult> {
        let url = normalize_pr_url(url, true)?;
        let label = pr_label(&url);
        self.g.acting("pr", || self.batch(&format!("PR {label}"), || {
            let group = crate::db::groups::get(self.db(), group_id)?
                .ok_or_else(|| Error::validation("Grupo não encontrado."))?;
            self.require_active([group.project_id].into_iter())?;
            let mut result =
                GroupPrLinkResult { url: url.clone(), label: label.clone(), group: group.clone(), already: false, changed: vec![] };
            if prs_repo::group_has(self.db(), group_id, &url)? {
                result.already = true;
                return Ok(result);
            }
            prs_repo::insert_group(self.db(), group_id, &url, &self.g.now_iso())?;
            let ids = group.item_ids();
            let views = if ids.is_empty() { Vec::new() } else { repo::get_current_many(self.db(), &ids)? };
            let mut todo = Vec::new();
            for v in views {
                if set_developed && !v.data.archived && BEFORE_DEVELOPED.contains(&v.data.status) {
                    let data = ItemData { status: ItemStatus::Developed, ..v.data.clone() }.normalized()?;
                    todo.push((v, data));
                }
            }
            result.changed = self.save_many(todo, None)?.into_iter().flatten().collect();
            Ok(result)
        }))
    }

    /// Remove a pull request from a group (the items' status does not change).
    pub fn unlink_group_pr(&self, group_id: i64, url: &str) -> Result<crate::domain::ItemGroup> {
        let group =
            crate::db::groups::get(self.db(), group_id)?.ok_or_else(|| Error::validation("Grupo não encontrado."))?;
        if !self.project(group.project_id)?.active {
            return Err(Error::validation("Projeto arquivado: somente leitura."));
        }
        if prs_repo::delete_group(self.db(), group_id, &normalize_pr_url(url, false)?)? == 0 {
            return Err(Error::validation(format!("Esse PR não está vinculado ao grupo {}.", group.code)));
        }
        Ok(group)
    }

    /// The PRs linked to a group.
    pub fn group_prs(&self, group_id: i64) -> Result<Vec<ItemPr>> {
        prs_repo::for_group(self.db(), group_id)
    }

    /// The PRs of every item (their own and their group's) and of every group of a project, in
    /// ONE query: `(by item id, by group id)`.
    pub fn prs_with_groups(&self, project_id: i64) -> Result<(BTreeMap<i64, Vec<ItemPr>>, BTreeMap<i64, Vec<ItemPr>>)> {
        prs_repo::for_project_and_groups(self.db(), project_id)
    }

    /// The PRs of every group of a project, by group id (one query).
    pub fn group_prs_by_group(&self, project_id: i64) -> Result<BTreeMap<i64, Vec<ItemPr>>> {
        prs_repo::for_project_groups(self.db(), project_id)
    }

    pub fn set_status(&self, item_id: i64, status: ItemStatus) -> Result<Option<ItemView>> {
        self.change(item_id, |d| Ok(ItemData { status, ..d.clone() }))
    }

    pub fn set_priority(&self, item_id: i64, priority: Priority) -> Result<Option<ItemView>> {
        self.change(item_id, |d| Ok(ItemData { priority, ..d.clone() }))
    }

    pub fn set_tags<S: AsRef<str>>(&self, item_id: i64, tags: &[S]) -> Result<Option<ItemView>> {
        let tags = tags.iter().map(|t| t.as_ref().to_string()).collect();
        self.change(item_id, |d| Ok(ItemData { tags, ..d.clone() }))
    }

    /// Change the status of several items in ONE revision (per project; with an open revision,
    /// into it), skipping items already in `status`, all in one transaction: either every
    /// item changes or none does. Returns the new views, in the order of `item_ids`.
    ///
    /// `progress(done, total)` is called before the first change and after each one (`total`
    /// = items that change).
    pub fn set_status_many(
        &self,
        item_ids: &[i64],
        status: ItemStatus,
        mut progress: Progress<'_>,
    ) -> Result<Vec<ItemView>> {
        self.batch("", || {
            let views = self.require_many(item_ids)?;
            if let Some(v) = views.iter().find(|v| v.data.archived) {
                return Err(archived_read_only(v));
            }
            let mut todo = Vec::new();
            for current in views.into_iter().filter(|v| v.data.status != status) {
                let data = ItemData { status, ..current.data.clone() }.normalized()?;
                todo.push((current, data));
            }
            self.set_batch_summary(&format!("{} itens → {}", todo.len(), status.label()));
            let total = todo.len();
            if let Some(p) = progress.as_mut() {
                p(0, total);
            }
            let changed: Vec<ItemView> = self.save_many(todo, None)?.into_iter().flatten().collect();
            if let Some(p) = progress.as_mut().filter(|_| total > 0) {
                p(changed.len(), total);
            }
            Ok(changed)
        })
    }

    /// Delete an item (closes its current version). Returns the revision number.
    pub fn delete(&self, item_id: i64) -> Result<i64> {
        Ok(self.delete_view(item_id)?.0)
    }

    /// `delete`, also returning the item as it was (its project, for the caller's list).
    pub fn delete_view(&self, item_id: i64) -> Result<(i64, ItemView)> {
        self.db().transaction(|| {
            let current = repo::get_current(self.db(), item_id)?
                .ok_or_else(|| Error::validation("Item não encontrado ou já excluído."))?;
            if !current.is_addendum() {
                let rev_now = repo::latest_revision_number(self.db(), current.project_id)?;
                let addenda = repo::addenda_at_revision(self.db(), current.project_id, current.number, rev_now)?;
                if !addenda.is_empty() {
                    let codes: Vec<String> = addenda.iter().map(ItemView::code).collect();
                    return Err(Error::validation(format!(
                        "{} tem adendos ({}): exclua-os antes, ou arquive o item em vez de excluir.",
                        current.code(),
                        codes.join(", ")
                    )));
                }
            }
            let mut target = self.target(current.project_id, None)?;
            let line = if current.rev_start == target.number {
                // Changed (or created) in this revision: drop that version; the one it replaced
                // is already closed by this revision.
                let before = repo::get_at_revision(self.db(), item_id, target.number - 1)?;
                repo::delete_version(self.db(), current.version_id)?;
                before.map(|b| format!("{} excluído: {}", current.code(), b.data.title))
            } else {
                repo::close_version(self.db(), current.version_id, target.number)?;
                Some(format!("{} excluído: {}", current.code(), current.data.title))
            };
            self.record(&mut target, item_id, line.as_deref())?;
            Ok((target.number, current))
        })
    }

    // -- diff ---------------------------------------------------------------

    /// Differences going from revision `rev_from` to `rev_to`.
    ///
    /// With `include_archived = false` archived items count as absent: archiving shows up as
    /// a removal and restoring as an addition (used by the HTML export).
    pub fn diff(&self, project_id: i64, rev_from: i64, rev_to: i64, include_archived: bool) -> Result<RevisionDiff> {
        let project = self.project(project_id)?;
        let latest = self.latest_revision(project_id)?;
        for r in [rev_from, rev_to] {
            if !(0..=latest).contains(&r) {
                return Err(Error::validation(format!("Revisão {r} não existe (última: {latest}).")));
            }
        }
        let only = if include_archived { Archived::Any } else { Archived::No };
        let before: BTreeMap<i64, ItemView> = self
            .list_items(project_id, Some(rev_from), only)?
            .into_iter()
            .map(|v| (v.item_id, v))
            .collect();
        let after = self.list_items(project_id, Some(rev_to), only)?;
        let after_ids: HashSet<i64> = after.iter().map(|v| v.item_id).collect();
        let mut result =
            RevisionDiff { project, rev_from, rev_to, added: vec![], removed: vec![], changed: vec![] };
        for view in after {
            match before.get(&view.item_id) {
                None => result.added.push(view),
                Some(old) if old.version_id != view.version_id => {
                    let changes = compare_items(&old.data, &view.data);
                    if !changes.is_empty() {
                        // changed and changed back = no difference
                        result.changed.push(ItemChange { old: old.clone(), new: view, changes });
                    }
                }
                Some(_) => {}
            }
        }
        result.removed = before.into_values().filter(|v| !after_ids.contains(&v.item_id)).collect();
        result.added.sort_by_key(ItemView::key);
        result.removed.sort_by_key(ItemView::key);
        result.changed.sort_by_key(|c| c.new.key());
        Ok(result)
    }
}
