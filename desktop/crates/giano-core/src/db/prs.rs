//! Repository: item_prs (pull requests linked to items; not versioned).

use std::collections::BTreeMap;

use crate::db::{Database, Row};
use crate::domain::{pr_label, ItemPr};
use crate::error::Result;
use crate::params;

fn row(r: &Row) -> ItemPr {
    let url: String = r.get("url");
    ItemPr { id: r.get("id"), item_id: r.get("item_id"), label: pr_label(&url), url, created_at: r.get("created_at") }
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
