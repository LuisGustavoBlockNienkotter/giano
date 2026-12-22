//! Repository: items, append-only item versions, tags and revisions.
//!
//! This module only knows SQL. The revision rules (when to create a revision, summaries,
//! diffs) live in `services::items`.
//!
//! Writes whose result is not read use `execute_deferred` (one round trip on Turso for all of
//! them, together with the next statement or the `COMMIT`). Revisions are referred to by
//! `(project_id, number)` (unique), so a revision created in the same transaction does not
//! need its id read back.

use std::collections::{BTreeSet, HashMap};

use crate::db::{Database, Row, Value};
use crate::domain::{ItemData, ItemStatus, ItemType, ItemView, Priority, Revision, RevisionChange};
use crate::error::{Error, Result};
use crate::params;

// ---------------------------------------------------------------------------
// Revisions
// ---------------------------------------------------------------------------

pub fn latest_revision_number(db: &Database, project_id: i64) -> Result<i64> {
    let r = db.query_one("SELECT MAX(number) FROM revisions WHERE project_id = ?", params![project_id])?;
    Ok(r.and_then(|r| r.at::<Option<i64>>(0)).unwrap_or(0))
}

/// The latest revision of a project (an open revision is always the latest; its
/// `created_at` is when it was opened), one query.
#[derive(Debug, Clone)]
pub struct LastRevision {
    pub id: i64,
    pub number: i64,
    pub is_open: bool,
    pub created_at: String,
}

pub fn last_revision(db: &Database, project_id: i64) -> Result<Option<LastRevision>> {
    let r = db.query_one(
        "SELECT id, number, is_open, created_at FROM revisions WHERE project_id = ? ORDER BY number DESC LIMIT 1",
        params![project_id],
    )?;
    Ok(r.map(|r| LastRevision {
        id: r.get("id"),
        number: r.get("number"),
        is_open: r.get("is_open"),
        created_at: r.get("created_at"),
    }))
}

/// Inside an UPDATE of `revisions`: the revision has changes / its last change (the latest
/// item event of the revision, or its opening for one without events).
const HAS_CHANGES: &str = "EXISTS (SELECT 1 FROM revision_changes c WHERE c.revision_id = revisions.id)";
const LAST_CHANGE: &str = "COALESCE((SELECT MAX(e.at) FROM item_events e JOIN items i ON i.id = e.item_id
                   WHERE i.project_id = revisions.project_id AND e.revision = revisions.number),
                  revisions.created_at)";

/// The day turned with the project's revision still open (GIANO-23): with changes it closes,
/// dated at its last change, with the summary "Alterações de DD/MM/AAAA" (unless it already
/// has one); empty, it stays open and its opening moves to `now` (the timer restarts). ONE
/// statement. Returns `true` when it closed.
pub fn roll_open_revision(db: &Database, revision_id: i64, now: &str) -> Result<bool> {
    let day = |col: &str| format!("substr({col}, 9, 2) || '/' || substr({col}, 6, 2) || '/' || substr({col}, 1, 4)");
    let r = db.query_one(
        &format!(
            "UPDATE revisions SET
                 is_open = CASE WHEN {HAS_CHANGES} THEN 0 ELSE 1 END,
                 summary = CASE WHEN {HAS_CHANGES} AND summary = ''
                                THEN 'Alterações de ' || {} ELSE summary END,
                 created_at = CASE WHEN {HAS_CHANGES} THEN {LAST_CHANGE} ELSE ?1 END
             WHERE id = ?2 RETURNING is_open",
            day(LAST_CHANGE)
        ),
        params![now, revision_id],
    )?;
    Ok(r.is_some_and(|r| !r.get::<bool>("is_open")))
}

pub use crate::domain::ItemEvent;

/// Record item events in ONE statement (deferred); an `edited` event is kept once per item and
/// revision (the timeline shows "Editado" once per revision, without a diff).
pub fn insert_events(db: &Database, events: &[ItemEvent]) -> Result<()> {
    for chunk in events.chunks(100) {
        let marks = vec!["(?, ?, ?, ?, ?, ?, ?)"; chunk.len()].join(", ");
        let mut values: Vec<Value> = Vec::with_capacity(chunk.len() * 7);
        for e in chunk {
            values.push(Value::from(e.item_id));
            values.push(Value::from(e.at.as_str()));
            values.push(Value::from(e.kind.as_str()));
            values.push(Value::from(e.from_status.as_deref()));
            values.push(Value::from(e.to_status.as_deref()));
            values.push(Value::from(e.source.as_str()));
            values.push(Value::from(e.revision));
        }
        db.execute_deferred(
            &format!(
                "INSERT INTO item_events (item_id, at, kind, from_status, to_status, source, revision)
                 SELECT x.column1, x.column2, x.column3, x.column4, x.column5, x.column6, x.column7
                 FROM (VALUES {marks}) x
                 WHERE x.column3 <> 'edited' OR NOT EXISTS (
                     SELECT 1 FROM item_events e
                     WHERE e.item_id = x.column1 AND e.revision = x.column7 AND e.kind = 'edited')"
            ),
            &values,
        )?;
    }
    Ok(())
}

/// The events of an item, oldest first.
pub fn item_events(db: &Database, item_id: i64) -> Result<Vec<ItemEvent>> {
    let rows = db.query(
        "SELECT item_id, at, kind, from_status, to_status, source, revision FROM item_events
         WHERE item_id = ? ORDER BY id",
        params![item_id],
    )?;
    Ok(rows
        .iter()
        .map(|r| ItemEvent {
            item_id: r.get("item_id"),
            at: r.get("at"),
            kind: r.get("kind"),
            from_status: r.get("from_status"),
            to_status: r.get("to_status"),
            source: r.get("source"),
            revision: r.get("revision"),
        })
        .collect())
}

/// The revision `(project_id, number)` inside another statement.
const REVISION_ID: &str = "(SELECT id FROM revisions WHERE project_id = ? AND number = ?)";

/// Insert a revision whose id is not needed now (deferred: no round trip of its own).
pub fn insert_revision_deferred(
    db: &Database,
    project_id: i64,
    number: i64,
    now: &str,
    summary: &str,
    is_open: bool,
) -> Result<()> {
    db.execute_deferred(
        "INSERT INTO revisions (project_id, number, created_at, summary, is_open) VALUES (?, ?, ?, ?, ?)",
        params![project_id, number, now, summary, is_open],
    )
}

pub fn insert_revision(
    db: &Database,
    project_id: i64,
    number: i64,
    now: &str,
    summary: &str,
    is_open: bool,
) -> Result<i64> {
    Ok(db
        .execute(
            "INSERT INTO revisions (project_id, number, created_at, summary, is_open) VALUES (?, ?, ?, ?, ?)",
            params![project_id, number, now, summary, is_open],
        )?
        .last_insert_rowid)
}

pub fn update_revision(
    db: &Database,
    revision_id: i64,
    summary: &str,
    is_open: bool,
    created_at: Option<&str>,
) -> Result<()> {
    match created_at {
        None => db.execute(
            "UPDATE revisions SET summary = ?, is_open = ? WHERE id = ?",
            params![summary, is_open, revision_id],
        )?,
        Some(at) => db.execute(
            "UPDATE revisions SET summary = ?, is_open = ?, created_at = ? WHERE id = ?",
            params![summary, is_open, at, revision_id],
        )?,
    };
    Ok(())
}

/// Only for a revision that ended up with no change (no version points to it).
pub fn delete_revision(db: &Database, revision_id: i64) -> Result<()> {
    db.execute("DELETE FROM revision_changes WHERE revision_id = ?", params![revision_id])?;
    db.execute("DELETE FROM revisions WHERE id = ?", params![revision_id])?;
    Ok(())
}

/// Record (or replace) the net change of an item in revision `number` (deferred).
pub fn set_change(db: &Database, project_id: i64, number: i64, item_id: i64, summary: &str) -> Result<()> {
    db.execute_deferred(
        &format!(
            "INSERT INTO revision_changes (revision_id, item_id, summary) VALUES ({REVISION_ID}, ?, ?)
             ON CONFLICT (revision_id, item_id) DO UPDATE SET summary = excluded.summary"
        ),
        params![project_id, number, item_id, summary],
    )
}

/// The item leaves revision `number` (deferred).
pub fn delete_change(db: &Database, project_id: i64, number: i64, item_id: i64) -> Result<()> {
    db.execute_deferred(
        &format!("DELETE FROM revision_changes WHERE revision_id = {REVISION_ID} AND item_id = ?"),
        params![project_id, number, item_id],
    )
}

pub fn change_lines(db: &Database, revision_id: i64) -> Result<Vec<String>> {
    let rows = db.query(
        "SELECT summary FROM revision_changes WHERE revision_id = ? ORDER BY id",
        params![revision_id],
    )?;
    Ok(rows.iter().map(|r| r.at(0)).collect())
}

const REVISION_SELECT: &str = "
SELECT r.project_id, r.number, r.created_at, r.summary, r.is_open,
       c.item_id AS change_item, c.summary AS change_summary
FROM revisions r LEFT JOIN revision_changes c ON c.revision_id = r.id";

/// Group the rows of revisions LEFT JOIN changes (ordered by revision, then change).
fn revisions(rows: &[Row]) -> Vec<Revision> {
    struct Acc {
        project_id: i64,
        number: i64,
        created_at: String,
        summary: String,
        is_open: bool,
        changes: Vec<RevisionChange>,
    }
    let mut out: Vec<Acc> = Vec::new();
    for r in rows {
        let number: i64 = r.get("number");
        if out.last().map_or(true, |a| a.number != number) {
            out.push(Acc {
                project_id: r.get("project_id"),
                number,
                created_at: r.get("created_at"),
                summary: r.get("summary"),
                is_open: r.get("is_open"),
                changes: Vec::new(),
            });
        }
        if let Some(item_id) = r.get::<Option<i64>>("change_item") {
            let acc = out.last_mut().expect("pushed above");
            acc.changes.push(RevisionChange { item_id, summary: r.get("change_summary") });
        }
    }
    out.into_iter()
        .map(|a| Revision::new(a.project_id, a.number, a.created_at, a.summary, a.is_open, a.changes))
        .collect()
}

/// All revisions of a project with their changes, newest first. One query.
pub fn list_revisions(db: &Database, project_id: i64) -> Result<Vec<Revision>> {
    let rows = db.query(
        &format!("{REVISION_SELECT} WHERE r.project_id = ? ORDER BY r.number DESC, c.id"),
        params![project_id],
    )?;
    Ok(revisions(&rows))
}

pub fn get_revision(db: &Database, project_id: i64, number: i64) -> Result<Option<Revision>> {
    let rows = db.query(
        &format!("{REVISION_SELECT} WHERE r.project_id = ? AND r.number = ? ORDER BY c.id"),
        params![project_id, number],
    )?;
    Ok(revisions(&rows).into_iter().next())
}

/// The revisions where a version of the item starts or ends, or where it has an event
/// (GIANO-23), with their changes, oldest first. One query.
pub fn item_revisions(db: &Database, project_id: i64, item_id: i64) -> Result<Vec<Revision>> {
    let rows = db.query(
        &format!(
            "{REVISION_SELECT} WHERE r.project_id = ?1 AND r.number IN (
                 SELECT rev_start FROM item_versions WHERE item_id = ?2
                 UNION SELECT rev_end FROM item_versions WHERE item_id = ?2 AND rev_end IS NOT NULL
                 UNION SELECT revision FROM item_events WHERE item_id = ?2)
             ORDER BY r.number, c.id"
        ),
        params![project_id, item_id],
    )?;
    Ok(revisions(&rows))
}

/// The latest revision of a project with its changes (open or not), in ONE query.
pub fn get_latest_revision(db: &Database, project_id: i64) -> Result<Option<Revision>> {
    let rows = db.query(
        &format!(
            "{REVISION_SELECT} WHERE r.project_id = ?1
               AND r.number = (SELECT MAX(number) FROM revisions WHERE project_id = ?1)
             ORDER BY c.id"
        ),
        params![project_id],
    )?;
    Ok(revisions(&rows).into_iter().next())
}

pub fn get_open_revision(db: &Database, project_id: i64) -> Result<Option<Revision>> {
    match last_revision(db, project_id)? {
        Some(last) if last.is_open => get_revision(db, project_id, last.number),
        _ => Ok(None),
    }
}

// ---------------------------------------------------------------------------
// Items and versions
// ---------------------------------------------------------------------------

/// Insert an item with the next number of the project (or, with `addendum_of`, the next
/// addendum of that number) in ONE statement. Returns `(id, number, addendum)`.
pub fn insert_next_item(
    db: &Database,
    project_id: i64,
    addendum_of: Option<i64>,
    source_note_id: Option<i64>,
    now: &str,
) -> Result<(i64, i64, i64)> {
    let row = match addendum_of {
        None => db.query_one(
            "INSERT INTO items (project_id, number, addendum, source_note_id, created_at)
             VALUES (?1, (SELECT COALESCE(MAX(number), 0) + 1 FROM items WHERE project_id = ?1), 0, ?2, ?3)
             RETURNING id, number, addendum",
            params![project_id, source_note_id, now],
        )?,
        Some(number) => db.query_one(
            "INSERT INTO items (project_id, number, addendum, source_note_id, created_at)
             VALUES (?1, ?2, (SELECT COALESCE(MAX(addendum), 0) + 1 FROM items
                              WHERE project_id = ?1 AND number = ?2), ?3, ?4)
             RETURNING id, number, addendum",
            params![project_id, number, source_note_id, now],
        )?,
    };
    let row = row.ok_or_else(|| Error::Database("INSERT sem RETURNING".into()))?;
    Ok((row.get("id"), row.get("number"), row.get("addendum")))
}

pub fn next_item_number(db: &Database, project_id: i64) -> Result<i64> {
    let r = db.query_one("SELECT MAX(number) FROM items WHERE project_id = ?", params![project_id])?;
    Ok(r.and_then(|r| r.at::<Option<i64>>(0)).unwrap_or(0) + 1)
}

pub fn next_addendum_number(db: &Database, project_id: i64, number: i64) -> Result<i64> {
    let r = db.query_one(
        "SELECT MAX(addendum) FROM items WHERE project_id = ? AND number = ?",
        params![project_id, number],
    )?;
    Ok(r.and_then(|r| r.at::<Option<i64>>(0)).unwrap_or(0) + 1)
}

pub fn insert_item(
    db: &Database,
    project_id: i64,
    number: i64,
    source_note_id: Option<i64>,
    now: &str,
    addendum: i64,
) -> Result<i64> {
    Ok(db
        .execute(
            "INSERT INTO items (project_id, number, addendum, source_note_id, created_at)
             VALUES (?, ?, ?, ?, ?)",
            params![project_id, number, addendum, source_note_id, now],
        )?
        .last_insert_rowid)
}

/// Rows per multi-row INSERT (10 parameters each, far below SQLite's limit).
const CHUNK: usize = 200;

pub fn insert_version(db: &Database, item_id: i64, rev_start: i64, data: &ItemData) -> Result<i64> {
    Ok(insert_versions(db, &[(item_id, rev_start, data)])?[0])
}

/// Insert new versions (at most one per item), returning their ids in the same order: ONE
/// round trip per 200 versions; their tags and search rows are deferred (no round trip).
pub fn insert_versions(db: &Database, versions: &[(i64, i64, &ItemData)]) -> Result<Vec<i64>> {
    let mut ids: HashMap<i64, i64> = HashMap::new();
    for chunk in versions.chunks(CHUNK) {
        let marks = vec!["(?, ?, NULL, ?, ?, ?, ?, ?, ?, ?)"; chunk.len()].join(", ");
        let mut values: Vec<Value> = Vec::with_capacity(chunk.len() * 9);
        for (item_id, rev_start, data) in chunk {
            values.extend([
                Value::from(*item_id),
                Value::from(*rev_start),
                Value::from(data.title.as_str()),
                Value::from(data.kind.value()),
                Value::from(data.priority.value()),
                Value::from(data.difficulty),
                Value::from(data.status.value()),
                Value::from(data.body.as_str()),
                Value::from(data.archived),
            ]);
        }
        let rows = db.query(
            &format!(
                "INSERT INTO item_versions
                     (item_id, rev_start, rev_end, title, type, priority, difficulty, status, body, archived)
                 VALUES {marks} RETURNING id, item_id"
            ),
            &values,
        )?;
        for r in rows {
            ids.insert(r.get("item_id"), r.get("id"));
        }
    }
    let ids: Vec<i64> = versions
        .iter()
        .map(|(item_id, _, _)| ids.get(item_id).copied().ok_or_else(|| Error::Database("versão sem id".into())))
        .collect::<Result<_>>()?;
    let pairs: Vec<(i64, &ItemData)> = ids.iter().copied().zip(versions.iter().map(|v| v.2)).collect();
    insert_tags(db, &pairs)?;
    for chunk in pairs.chunks(CHUNK) {
        let marks = vec!["(?, ?, ?, ?)"; chunk.len()].join(", ");
        let mut values: Vec<Value> = Vec::with_capacity(chunk.len() * 4);
        for (version_id, data) in chunk {
            values.extend([
                Value::from(*version_id),
                Value::from(data.title.as_str()),
                Value::from(data.body.as_str()),
                Value::from(data.tags.join(" ")),
            ]);
        }
        db.execute_deferred(&format!("INSERT INTO item_fts (rowid, title, body, tags) VALUES {marks}"), &values)?;
    }
    Ok(ids)
}

/// The tags of new versions, without reading the tag ids (deferred): create the missing names,
/// then link by name (`tags.name` is unique, case-insensitive).
fn insert_tags(db: &Database, versions: &[(i64, &ItemData)]) -> Result<()> {
    let names: BTreeSet<&str> = versions.iter().flat_map(|(_, d)| d.tags.iter().map(String::as_str)).collect();
    if names.is_empty() {
        return Ok(());
    }
    let names: Vec<&str> = names.into_iter().collect();
    for chunk in names.chunks(CHUNK) {
        let marks = vec!["(?)"; chunk.len()].join(", ");
        let values: Vec<Value> = chunk.iter().map(|n| Value::from(*n)).collect();
        db.execute_deferred(&format!("INSERT OR IGNORE INTO tags (name) VALUES {marks}"), &values)?;
    }
    let links: Vec<(i64, &str)> =
        versions.iter().flat_map(|(id, d)| d.tags.iter().map(move |t| (*id, t.as_str()))).collect();
    for chunk in links.chunks(CHUNK) {
        let marks = vec!["(?, ?)"; chunk.len()].join(", ");
        let mut values: Vec<Value> = Vec::with_capacity(chunk.len() * 2);
        for (id, name) in chunk {
            values.extend([Value::from(*id), Value::from(*name)]);
        }
        db.execute_deferred(
            &format!(
                "INSERT INTO item_version_tags (version_id, tag_id)
                 SELECT x.column1, t.id FROM (VALUES {marks}) x JOIN tags t ON t.name = x.column2"
            ),
            &values,
        )?;
    }
    Ok(())
}

/// Set (or clear, `None`) the control date of these items. Not versioned. One statement for all
/// of them (each statement is a round trip on Turso).
pub fn set_control_date(db: &Database, item_ids: &[i64], day: Option<&str>) -> Result<()> {
    if item_ids.is_empty() {
        return Ok(());
    }
    let marks = vec!["?"; item_ids.len()].join(", ");
    let mut values: Vec<Value> = vec![Value::from(day)];
    values.extend(item_ids.iter().map(|&id| Value::from(id)));
    db.execute(&format!("UPDATE items SET control_date = ? WHERE id IN ({marks})"), &values)?;
    Ok(())
}

/// Close the current version (deferred). The caller read it as current in the same
/// transaction (`BEGIN IMMEDIATE`), so it still is.
pub fn close_version(db: &Database, version_id: i64, rev_end: i64) -> Result<()> {
    db.execute_deferred(
        "UPDATE item_versions SET rev_end = ? WHERE id = ? AND rev_end IS NULL",
        params![rev_end, version_id],
    )
}

/// Make a closed version current again (its successor, created in a revision that is still
/// collecting changes, was undone). Deferred.
pub fn reopen_version(db: &Database, version_id: i64) -> Result<()> {
    db.execute_deferred("UPDATE item_versions SET rev_end = NULL WHERE id = ?", params![version_id])
}

/// Remove a version created by a revision that is still collecting changes (an open revision
/// or a batch), when the same item changes again in that revision. Versions of finished
/// revisions are never deleted. Deferred.
pub fn delete_version(db: &Database, version_id: i64) -> Result<()> {
    db.execute_deferred("DELETE FROM item_version_tags WHERE version_id = ?", params![version_id])?;
    db.execute_deferred("DELETE FROM item_fts WHERE rowid = ?", params![version_id])?;
    db.execute_deferred("DELETE FROM item_versions WHERE id = ?", params![version_id])
}

const COLUMNS: &str = "
SELECT i.id AS item_id, i.project_id, p.code AS project_code, i.number, i.addendum,
       i.source_note_id, i.created_at, i.control_date,
       v.id AS version_id, v.rev_start, v.rev_end, v.title, v.type, v.priority,
       v.difficulty, v.status, v.body, v.archived,
       (SELECT group_concat(name, char(31)) FROM (
            SELECT t.name FROM item_version_tags vt JOIN tags t ON t.id = vt.tag_id
            WHERE vt.version_id = v.id ORDER BY t.name)) AS tags";

const FROM: &str = "
FROM items i
JOIN projects p ON p.id = i.project_id
JOIN item_versions v ON v.item_id = i.id
";

/// `?1` = the revision.
const AT_REVISION: &str = "v.rev_start <= ?1 AND (v.rev_end IS NULL OR v.rev_end > ?1)";

fn view(r: &Row) -> ItemView {
    let tags: Option<String> = r.get("tags");
    let mut tags: Vec<String> = match tags {
        Some(t) if !t.is_empty() => t.split('\u{1f}').map(str::to_string).collect(),
        _ => Vec::new(),
    };
    tags.sort();
    let kind: String = r.get("type");
    let priority: String = r.get("priority");
    let status: String = r.get("status");
    ItemView {
        item_id: r.get("item_id"),
        project_id: r.get("project_id"),
        project_code: r.get("project_code"),
        number: r.get("number"),
        version_id: r.get("version_id"),
        rev_start: r.get("rev_start"),
        rev_end: r.get("rev_end"),
        source_note_id: r.get("source_note_id"),
        addendum: r.get("addendum"),
        created_at: r.get("created_at"),
        control_date: r.get("control_date"),
        data: ItemData {
            title: r.get("title"),
            kind: ItemType::from_value(&kind).unwrap_or(ItemType::Improvement),
            priority: Priority::from_value(&priority).unwrap_or(Priority::Medium),
            difficulty: r.get("difficulty"),
            status: ItemStatus::from_value(&status).unwrap_or(ItemStatus::Open),
            tags,
            body: r.get("body"),
            archived: r.get("archived"),
        },
    }
}

fn views(rows: Vec<Row>) -> Vec<ItemView> {
    rows.iter().map(view).collect()
}

pub fn list_at_revision(db: &Database, project_id: i64, rev: i64) -> Result<Vec<ItemView>> {
    let sql = format!("{COLUMNS}{FROM} WHERE i.project_id = ?2 AND {AT_REVISION} ORDER BY i.number, i.addendum");
    Ok(views(db.query(&sql, params![rev, project_id])?))
}

pub fn get_current(db: &Database, item_id: i64) -> Result<Option<ItemView>> {
    let sql = format!("{COLUMNS}{FROM} WHERE i.id = ? AND v.rev_end IS NULL");
    Ok(db.query_one(&sql, params![item_id])?.as_ref().map(view))
}

/// An item about to change, read in ONE query with what the change needs: whether its
/// project is active and the project's latest revision.
pub struct Current {
    pub view: ItemView,
    pub project_active: bool,
    pub last: Option<LastRevision>,
}

pub fn get_current_for_change(db: &Database, item_id: i64) -> Result<Option<Current>> {
    let sql = format!(
        "{COLUMNS}, p.active AS project_active,
                lr.id AS last_id, lr.number AS last_number, lr.is_open AS last_open,
                lr.created_at AS last_at
         {FROM}
         LEFT JOIN revisions lr ON lr.project_id = i.project_id
              AND lr.number = (SELECT MAX(number) FROM revisions WHERE project_id = i.project_id)
         WHERE i.id = ? AND v.rev_end IS NULL"
    );
    Ok(db.query_one(&sql, params![item_id])?.map(|r| Current {
        view: view(&r),
        project_active: r.get("project_active"),
        last: r.get::<Option<i64>>("last_id").map(|id| LastRevision {
            id,
            number: r.get("last_number"),
            is_open: r.get("last_open"),
            created_at: r.get("last_at"),
        }),
    }))
}

/// The current versions of these items, in ONE query (missing or deleted ones are absent).
/// Order: the list's (number, addendum).
pub fn get_current_many(db: &Database, item_ids: &[i64]) -> Result<Vec<ItemView>> {
    many(db, item_ids, "v.rev_end IS NULL", None)
}

/// These items at revision `rev`, in ONE query.
pub fn get_many_at_revision(db: &Database, item_ids: &[i64], rev: i64) -> Result<Vec<ItemView>> {
    many(db, item_ids, AT_REVISION, Some(rev))
}

fn many(db: &Database, item_ids: &[i64], cond: &str, rev: Option<i64>) -> Result<Vec<ItemView>> {
    let mut out = Vec::new();
    let first = if rev.is_some() { 2 } else { 1 }; // `?1` is the revision, when there is one
    for chunk in item_ids.chunks(500) {
        let mut values: Vec<Value> = rev.map(Value::from).into_iter().collect();
        values.extend(chunk.iter().map(|&id| Value::from(id)));
        let marks: Vec<String> = (0..chunk.len()).map(|i| format!("?{}", i + first)).collect();
        let sql = format!(
            "{COLUMNS}{FROM} WHERE i.id IN ({}) AND {cond} ORDER BY i.number, i.addendum",
            marks.join(", ")
        );
        out.extend(views(db.query(&sql, &values)?));
    }
    Ok(out)
}

pub fn get_at_revision(db: &Database, item_id: i64, rev: i64) -> Result<Option<ItemView>> {
    let sql = format!("{COLUMNS}{FROM} WHERE i.id = ?2 AND {AT_REVISION}");
    Ok(db.query_one(&sql, params![rev, item_id])?.as_ref().map(view))
}

pub fn get_current_by_number(
    db: &Database,
    project_id: i64,
    number: i64,
    addendum: i64,
) -> Result<Option<ItemView>> {
    let sql = format!(
        "{COLUMNS}{FROM} WHERE i.project_id = ? AND i.number = ? AND i.addendum = ? AND v.rev_end IS NULL"
    );
    Ok(db.query_one(&sql, params![project_id, number, addendum])?.as_ref().map(view))
}

pub fn get_by_number_at_revision(
    db: &Database,
    project_id: i64,
    number: i64,
    addendum: i64,
    rev: i64,
) -> Result<Option<ItemView>> {
    let sql = format!(
        "{COLUMNS}{FROM} WHERE i.project_id = ?2 AND i.number = ?3 AND i.addendum = ?4 AND {AT_REVISION}"
    );
    Ok(db.query_one(&sql, params![rev, project_id, number, addendum])?.as_ref().map(view))
}

/// The addenda of item `number` (`number.1`, `number.2`…) at revision `rev`.
pub fn addenda_at_revision(db: &Database, project_id: i64, number: i64, rev: i64) -> Result<Vec<ItemView>> {
    let sql = format!(
        "{COLUMNS}{FROM} WHERE i.project_id = ?2 AND i.number = ?3 AND i.addendum > 0 AND {AT_REVISION}
         ORDER BY i.addendum"
    );
    Ok(views(db.query(&sql, params![rev, project_id, number])?))
}

pub fn item_history(db: &Database, item_id: i64) -> Result<Vec<ItemView>> {
    let sql = format!("{COLUMNS}{FROM} WHERE i.id = ? ORDER BY v.rev_start");
    Ok(views(db.query(&sql, params![item_id])?))
}

/// Tags used by at least one current version (for autocomplete).
pub fn all_tags(db: &Database) -> Result<Vec<String>> {
    let rows = db.query(
        "SELECT DISTINCT t.name FROM tags t
         JOIN item_version_tags vt ON vt.tag_id = t.id
         JOIN item_versions v ON v.id = vt.version_id
         WHERE v.rev_end IS NULL
         ORDER BY t.name",
        params![],
    )?;
    Ok(rows.iter().map(|r| r.at(0)).collect())
}

/// Current items of a project that have been "Concluído" (and in the list) since a revision
/// created before `cutoff` (ISO date-time), in ONE query. The start is the revision where the
/// current run of versions with status `done` and not archived began: the `rev_end` of the
/// latest version that was not done or was archived (restoring a done item restarts the
/// count), or the item's first version; or, if later, the latest event (GIANO-23) that made it
/// done or restored it: inside the open revision the version is rewritten, so a bounce (done →
/// in progress → done) only shows in the events.
pub fn done_before(db: &Database, project_id: i64, cutoff: &str) -> Result<Vec<ItemView>> {
    let sql = format!(
        "{COLUMNS}{FROM}
         JOIN revisions r ON r.project_id = i.project_id AND r.number = COALESCE(
             (SELECT MAX(p.rev_end) FROM item_versions p
              WHERE p.item_id = i.id AND p.rev_end IS NOT NULL
                AND (p.status <> 'done' OR p.archived = 1)),
             (SELECT MIN(f.rev_start) FROM item_versions f WHERE f.item_id = i.id))
         WHERE i.project_id = ?1 AND v.rev_end IS NULL AND v.status = 'done' AND v.archived = 0
           AND MAX(r.created_at, COALESCE((SELECT MAX(e.at) FROM item_events e
                 WHERE e.item_id = i.id
                   AND ((e.kind = 'status' AND e.to_status = 'done') OR e.kind = 'restored')),
               '')) < ?2
         ORDER BY i.number, i.addendum"
    );
    Ok(views(db.query(&sql, params![project_id, cutoff])?))
}
