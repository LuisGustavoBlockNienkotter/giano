//! Repository: item_prs (pull requests linked to items; not versioned).

use std::collections::BTreeMap;

use crate::db::{Database, Row};
use crate::domain::{pr_label, ItemPr, PrState};
use crate::error::Result;
use crate::params;

fn row(r: &Row) -> ItemPr {
    let url: String = r.get("url");
    let state = r.get::<Option<String>>("state").and_then(|s| PrState::from_value(&s));
    ItemPr {
        id: r.get("id"),
        item_id: r.get("item_id"),
        label: pr_label(&url),
        url,
        created_at: r.get("created_at"),
        state,
        state_label: state.map(|s| s.label().to_string()),
        merged_at: r.get("merged_at"),
        checked_at: r.get("checked_at"),
    }
}

/// Store the status read from GitHub on every link of this URL (a PR may be linked to many
/// items). Not versioned: no revision.
pub fn set_state(db: &Database, url: &str, state: PrState, merged_at: Option<&str>, checked_at: &str) -> Result<u64> {
    Ok(db
        .execute(
            "UPDATE item_prs SET state = ?, merged_at = ?, checked_at = ? WHERE url = ?",
            params![state.value(), merged_at, checked_at, url],
        )?
        .rows_affected)
}

pub fn insert(db: &Database, item_id: i64, url: &str, now: &str) -> Result<()> {
    db.execute("INSERT INTO item_prs (item_id, url, created_at) VALUES (?, ?, ?)", params![item_id, url, now])?;
    Ok(())
}

pub fn delete(db: &Database, item_id: i64, url: &str) -> Result<u64> {
    Ok(db.execute("DELETE FROM item_prs WHERE item_id = ? AND url = ?", params![item_id, url])?.rows_affected)
}

pub fn for_item(db: &Database, item_id: i64) -> Result<Vec<ItemPr>> {
    Ok(db.query("SELECT * FROM item_prs WHERE item_id = ? ORDER BY id", params![item_id])?.iter().map(row).collect())
}

/// The PRs of every item of a project, by item id (one query).
pub fn for_project(db: &Database, project_id: i64) -> Result<BTreeMap<i64, Vec<ItemPr>>> {
    let mut out: BTreeMap<i64, Vec<ItemPr>> = BTreeMap::new();
    let rows = db.query(
        "SELECT p.* FROM item_prs p JOIN items i ON i.id = p.item_id WHERE i.project_id = ? ORDER BY p.id",
        params![project_id],
    )?;
    for r in &rows {
        let pr = row(r);
        out.entry(pr.item_id).or_default().push(pr);
    }
    Ok(out)
}

/// The PRs of these items, by item id (one query; items without PRs are absent).
pub fn for_items(db: &Database, item_ids: &[i64]) -> Result<BTreeMap<i64, Vec<ItemPr>>> {
    let mut out: BTreeMap<i64, Vec<ItemPr>> = BTreeMap::new();
    if item_ids.is_empty() {
        return Ok(out);
    }
    let marks = vec!["?"; item_ids.len()].join(", ");
    let values: Vec<crate::db::Value> = item_ids.iter().map(|&id| crate::db::Value::from(id)).collect();
    for r in db.query(&format!("SELECT * FROM item_prs WHERE item_id IN ({marks}) ORDER BY id"), &values)? {
        let pr = row(&r);
        out.entry(pr.item_id).or_default().push(pr);
    }
    Ok(out)
}

/// Which of these items already have `url` linked (one query).
pub fn items_with(db: &Database, item_ids: &[i64], url: &str) -> Result<Vec<i64>> {
    if item_ids.is_empty() {
        return Ok(Vec::new());
    }
    let marks: Vec<String> = (0..item_ids.len()).map(|i| format!("?{}", i + 2)).collect();
    let mut values = vec![crate::db::Value::from(url)];
    values.extend(item_ids.iter().map(|&id| crate::db::Value::from(id)));
    let rows = db.query(
        &format!("SELECT item_id FROM item_prs WHERE url = ?1 AND item_id IN ({})", marks.join(", ")),
        &values,
    )?;
    Ok(rows.iter().map(|r| r.at(0)).collect())
}

/// Link `url` to these items in one statement (deferred: no round trip of its own).
pub fn insert_many(db: &Database, item_ids: &[i64], url: &str, now: &str) -> Result<()> {
    if item_ids.is_empty() {
        return Ok(());
    }
    let marks = vec!["(?, ?, ?)"; item_ids.len()].join(", ");
    let mut values = Vec::with_capacity(item_ids.len() * 3);
    for &id in item_ids {
        values.extend([crate::db::Value::from(id), crate::db::Value::from(url), crate::db::Value::from(now)]);
    }
    db.execute_deferred(&format!("INSERT INTO item_prs (item_id, url, created_at) VALUES {marks}"), &values)
}
