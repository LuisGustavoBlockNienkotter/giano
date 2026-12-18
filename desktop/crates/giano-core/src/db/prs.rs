//! Repository: item_prs and group_prs (pull requests linked to items and to groups of items;
//! not versioned).
//!
//! An item shows its own PRs plus the PRs of its group (GIANO-18.2), read through
//! `group_items` in the same query: `ItemPr.group_id` tells them apart.

use std::collections::BTreeMap;

use crate::db::{Database, Row, Value};
use crate::domain::{pr_label, ItemPr, PrState};
use crate::error::Result;
use crate::params;

/// Own PRs and the PRs of the item's group, as the same columns. `{own}` / `{grp}` are the
/// conditions of each half. The group half is a LEFT JOIN: a PR of a group without items has
/// one row with `item_id` NULL (only `for_project_and_groups` reads it).
fn both(own: &str, grp: &str) -> String {
    format!(
        "SELECT p.id, p.item_id, p.url, p.created_at, p.state, p.merged_at, p.checked_at, \
         NULL AS group_id, NULL AS group_number \
         FROM item_prs p JOIN items i ON i.id = p.item_id WHERE {own} \
         UNION ALL \
         SELECT gp.id, m.item_id, gp.url, gp.created_at, gp.state, gp.merged_at, gp.checked_at, \
         gp.group_id, g.number \
         FROM group_prs gp JOIN item_groups g ON g.id = gp.group_id \
         LEFT JOIN group_items m ON m.group_id = gp.group_id WHERE {grp} \
         ORDER BY 4, 1"
    )
}

fn row(r: &Row) -> ItemPr {
    let url: String = r.get("url");
    let state = r.get::<Option<String>>("state").and_then(|s| PrState::from_value(&s));
    ItemPr {
        id: r.get("id"),
        item_id: r.get::<Option<i64>>("item_id").unwrap_or_default(),
        label: pr_label(&url),
        url,
        created_at: r.get("created_at"),
        state,
        state_label: state.map(|s| s.label().to_string()),
        merged_at: r.get("merged_at"),
        checked_at: r.get("checked_at"),
        group_id: r.get("group_id"),
        group_code: r.get::<Option<i64>>("group_number").map(|n| format!("G{n}")),
    }
}

/// Rows of `both` by item; a group PR also linked to the item itself shows once (own).
fn by_item(rows: &[Row]) -> BTreeMap<i64, Vec<ItemPr>> {
    let mut out: BTreeMap<i64, Vec<ItemPr>> = BTreeMap::new();
    for r in rows.iter().filter(|r| r.get::<Option<i64>>("item_id").is_some()) {
        let pr = row(r);
        out.entry(pr.item_id).or_default().push(pr);
    }
    for prs in out.values_mut() {
        let own: Vec<String> = prs.iter().filter(|p| p.group_id.is_none()).map(|p| p.url.clone()).collect();
        prs.retain(|p| p.group_id.is_none() || !own.contains(&p.url));
    }
    out
}

/// Store the status read from GitHub on every link of this URL (a PR may be linked to many
/// items and groups). Not versioned: no revision. Deferred: inside a transaction they go with
/// the next statement.
pub fn set_state(db: &Database, url: &str, state: PrState, merged_at: Option<&str>, checked_at: &str) -> Result<()> {
    for table in ["item_prs", "group_prs"] {
        db.execute_deferred(
            &format!("UPDATE {table} SET state = ?, merged_at = ?, checked_at = ? WHERE url = ?"),
            params![state.value(), merged_at, checked_at, url],
        )?;
    }
    Ok(())
}

pub fn insert(db: &Database, item_id: i64, url: &str, now: &str) -> Result<()> {
    db.execute("INSERT INTO item_prs (item_id, url, created_at) VALUES (?, ?, ?)", params![item_id, url, now])?;
    Ok(())
}

pub fn delete(db: &Database, item_id: i64, url: &str) -> Result<u64> {
    Ok(db.execute("DELETE FROM item_prs WHERE item_id = ? AND url = ?", params![item_id, url])?.rows_affected)
}

/// The item's own PRs and its group's.
pub fn for_item(db: &Database, item_id: i64) -> Result<Vec<ItemPr>> {
    let rows = db.query(&both("p.item_id = ?1", "m.item_id = ?1"), params![item_id])?;
    Ok(by_item(&rows).remove(&item_id).unwrap_or_default())
}

/// The PRs of every item of a project (their own and their group's), by item id (one query).
pub fn for_project(db: &Database, project_id: i64) -> Result<BTreeMap<i64, Vec<ItemPr>>> {
    let rows = db.query(&both("i.project_id = ?1", "g.project_id = ?1"), params![project_id])?;
    Ok(by_item(&rows))
}

/// What `for_project` gives plus the PRs of every group, by group id (`item_id` 0), from the
/// same ONE query (a group without items included).
pub fn for_project_and_groups(
    db: &Database,
    project_id: i64,
) -> Result<(BTreeMap<i64, Vec<ItemPr>>, BTreeMap<i64, Vec<ItemPr>>)> {
    let rows = db.query(&both("i.project_id = ?1", "g.project_id = ?1"), params![project_id])?;
    let mut groups: BTreeMap<i64, Vec<ItemPr>> = BTreeMap::new();
    for r in &rows {
        let Some(group_id) = r.get::<Option<i64>>("group_id") else { continue };
        let list = groups.entry(group_id).or_default();
        let id: i64 = r.get("id");
        if !list.iter().any(|p| p.id == id) {
            list.push(ItemPr { item_id: 0, ..row(r) });
        }
    }
    Ok((by_item(&rows), groups))
}

/// The PRs of these items (their own and their group's), by item id (one query; items
/// without PRs are absent).
pub fn for_items(db: &Database, item_ids: &[i64]) -> Result<BTreeMap<i64, Vec<ItemPr>>> {
    if item_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let marks = (1..=item_ids.len()).map(|i| format!("?{i}")).collect::<Vec<_>>().join(", ");
    let values: Vec<Value> = item_ids.iter().map(|&id| Value::from(id)).collect();
    let sql = both(&format!("p.item_id IN ({marks})"), &format!("m.item_id IN ({marks})"));
    Ok(by_item(&db.query(&sql, &values)?))
}

/// Which of these items already have `url` linked (one query).
pub fn items_with(db: &Database, item_ids: &[i64], url: &str) -> Result<Vec<i64>> {
    if item_ids.is_empty() {
        return Ok(Vec::new());
    }
    let marks: Vec<String> = (0..item_ids.len()).map(|i| format!("?{}", i + 2)).collect();
    let mut values = vec![Value::from(url)];
    values.extend(item_ids.iter().map(|&id| Value::from(id)));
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
        values.extend([Value::from(id), Value::from(url), Value::from(now)]);
    }
    db.execute_deferred(&format!("INSERT INTO item_prs (item_id, url, created_at) VALUES {marks}"), &values)
}

// -- group_prs ------------------------------------------------------------------

const GROUP_PRS: &str = "SELECT gp.id, 0 AS item_id, gp.url, gp.created_at, gp.state, gp.merged_at, gp.checked_at, \
     gp.group_id, g.number AS group_number FROM group_prs gp JOIN item_groups g ON g.id = gp.group_id ";

/// The PRs linked to a group (`item_id` 0).
pub fn for_group(db: &Database, group_id: i64) -> Result<Vec<ItemPr>> {
    let sql = format!("{GROUP_PRS}WHERE gp.group_id = ? ORDER BY gp.created_at, gp.id");
    Ok(db.query(&sql, params![group_id])?.iter().map(row).collect())
}

/// The PRs of every group of a project, by group id (one query).
pub fn for_project_groups(db: &Database, project_id: i64) -> Result<BTreeMap<i64, Vec<ItemPr>>> {
    let sql = format!("{GROUP_PRS}WHERE g.project_id = ? ORDER BY gp.created_at, gp.id");
    let mut out: BTreeMap<i64, Vec<ItemPr>> = BTreeMap::new();
    for r in db.query(&sql, params![project_id])? {
        let pr = row(&r);
        out.entry(pr.group_id.unwrap_or_default()).or_default().push(pr);
    }
    Ok(out)
}

pub fn group_has(db: &Database, group_id: i64, url: &str) -> Result<bool> {
    Ok(db.query_one("SELECT 1 FROM group_prs WHERE group_id = ? AND url = ?", params![group_id, url])?.is_some())
}

/// Link `url` to a group (deferred: no round trip of its own).
pub fn insert_group(db: &Database, group_id: i64, url: &str, now: &str) -> Result<()> {
    db.execute_deferred(
        "INSERT INTO group_prs (group_id, url, created_at) VALUES (?, ?, ?)",
        params![group_id, url, now],
    )
}

pub fn delete_group(db: &Database, group_id: i64, url: &str) -> Result<u64> {
    Ok(db.execute("DELETE FROM group_prs WHERE group_id = ? AND url = ?", params![group_id, url])?.rows_affected)
}

/// Every PR URL of a project (of its items and of its groups) with its last status, each
/// link once (one query).
pub fn states_of_project(db: &Database, project_id: i64) -> Result<Vec<(String, Option<PrState>)>> {
    let rows = db.query(
        "SELECT p.url, p.state FROM item_prs p JOIN items i ON i.id = p.item_id WHERE i.project_id = ?1 \
         UNION ALL \
         SELECT gp.url, gp.state FROM group_prs gp JOIN item_groups g ON g.id = gp.group_id WHERE g.project_id = ?1",
        params![project_id],
    )?;
    Ok(rows
        .iter()
        .map(|r| (r.get("url"), r.get::<Option<String>>("state").and_then(|s| PrState::from_value(&s))))
        .collect())
}
