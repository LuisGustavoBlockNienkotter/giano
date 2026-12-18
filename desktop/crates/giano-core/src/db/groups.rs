//! Repository: item_groups and group_items (groups of items; not versioned, GIANO-18).
//!
//! Writes whose result is not read are deferred (`execute_deferred`): on Turso they go with
//! the next statement or the `COMMIT`.

use std::collections::{BTreeMap, HashMap};

use crate::db::{Database, Row, Value};
use crate::domain::{GroupData, GroupMember, ItemGroup, Priority};
use crate::error::{Error, Result};
use crate::params;

/// A group and its members in ONE query (a group without items has one row with NULLs).
const WITH_MEMBERS: &str = "SELECT g.*, m.item_id AS m_item_id, m.position AS m_position, m.added_at AS m_added_at \
     FROM item_groups g LEFT JOIN group_items m ON m.group_id = g.id ";

/// Rows of `WITH_MEMBERS` (ordered by group, then position) → groups, in the order of the rows.
fn groups(rows: &[Row]) -> Vec<ItemGroup> {
    let mut out: Vec<ItemGroup> = Vec::new();
    let mut at: HashMap<i64, usize> = HashMap::new();
    for r in rows {
        let id: i64 = r.get("id");
        let idx = *at.entry(id).or_insert_with(|| {
            let number: i64 = r.get("number");
            out.push(ItemGroup {
                id,
                project_id: r.get("project_id"),
                number,
                code: format!("G{number}"),
                name: r.get("name"),
                color: r.get("color"),
                description: r.get("description"),
                difficulty: r.get("difficulty"),
                priority: r.get::<Option<String>>("priority").and_then(|p| Priority::from_value(&p)),
                archived: r.get("archived"),
                created_at: r.get("created_at"),
                members: Vec::new(),
            });
            out.len() - 1
        });
        if let Some(item_id) = r.get::<Option<i64>>("m_item_id") {
            out[idx].members.push(GroupMember { item_id, position: r.get("m_position"), added_at: r.get("m_added_at") });
        }
    }
    out
}

/// Every group of a project with its members, by number (one query).
pub fn for_project(db: &Database, project_id: i64) -> Result<Vec<ItemGroup>> {
    let sql = format!("{WITH_MEMBERS}WHERE g.project_id = ? ORDER BY g.number, m.position, m.item_id");
    Ok(groups(&db.query(&sql, params![project_id])?))
}

pub fn get(db: &Database, group_id: i64) -> Result<Option<ItemGroup>> {
    let sql = format!("{WITH_MEMBERS}WHERE g.id = ? ORDER BY m.position, m.item_id");
    Ok(groups(&db.query(&sql, params![group_id])?).into_iter().next())
}

/// A new group with the next number of the project (computed in the statement). Returns
/// `(id, number)`.
pub fn insert(db: &Database, project_id: i64, data: &GroupData, now: &str) -> Result<(i64, i64)> {
    let row = db
        .query_one(
            "INSERT INTO item_groups (project_id, number, name, color, description, difficulty, priority, created_at)
             VALUES (?1, (SELECT COALESCE(MAX(number), 0) + 1 FROM item_groups WHERE project_id = ?1), ?2, ?3, ?4, ?5, ?6, ?7)
             RETURNING id, number",
            params![
                project_id,
                data.name.as_str(),
                data.color.as_str(),
                data.description.as_str(),
                data.difficulty,
                data.priority.map(|p| p.value()),
                now
            ],
        )?
        .ok_or_else(|| Error::Database("INSERT sem RETURNING".into()))?;
    Ok((row.get("id"), row.get("number")))
}

pub fn update(db: &Database, group_id: i64, data: &GroupData) -> Result<()> {
    db.execute_deferred(
        "UPDATE item_groups SET name = ?, color = ?, description = ?, difficulty = ?, priority = ? WHERE id = ?",
        params![
            data.name.as_str(),
            data.color.as_str(),
            data.description.as_str(),
            data.difficulty,
            data.priority.map(|p| p.value()),
            group_id
        ],
    )
}

/// The group, its members and its PRs; its chats stay in the project, unlinked.
pub fn delete(db: &Database, group_id: i64) -> Result<()> {
    db.execute_deferred("UPDATE project_chats SET group_id = NULL WHERE group_id = ?", params![group_id])?;
    db.execute_deferred("DELETE FROM group_prs WHERE group_id = ?", params![group_id])?;
    db.execute_deferred("DELETE FROM group_items WHERE group_id = ?", params![group_id])?;
    db.execute_deferred("DELETE FROM item_groups WHERE id = ?", params![group_id])
}

/// The group of each of these items that is in one (`{item_id: group_id}`) and the last
/// position used in `group_id` (-1 = empty), in ONE query.
pub fn memberships(db: &Database, item_ids: &[i64], group_id: i64) -> Result<(BTreeMap<i64, i64>, i64)> {
    let marks = if item_ids.is_empty() { "NULL".to_string() } else { vec!["?"; item_ids.len()].join(", ") };
    let mut values = vec![Value::from(group_id)];
    values.extend(item_ids.iter().map(|&id| Value::from(id)));
    let rows = db.query(
        &format!("SELECT item_id, group_id, position FROM group_items WHERE group_id = ? OR item_id IN ({marks})"),
        &values,
    )?;
    let mut found = BTreeMap::new();
    let mut last = -1;
    for r in &rows {
        let (item, group, position): (i64, i64, i64) = (r.at(0), r.at(1), r.at(2));
        if item_ids.contains(&item) {
            found.insert(item, group);
        }
        if group == group_id {
            last = last.max(position);
        }
    }
    Ok((found, last))
}

/// Put these items in the group from `first_position` on, in this order (one statement,
/// deferred). An item in another group moves (the primary key on `item_id`).
pub fn add(db: &Database, group_id: i64, item_ids: &[i64], first_position: i64, now: &str) -> Result<()> {
    if item_ids.is_empty() {
        return Ok(());
    }
    let marks = vec!["(?, ?, ?, ?)"; item_ids.len()].join(", ");
    let mut values = Vec::with_capacity(item_ids.len() * 4);
    for (i, &id) in item_ids.iter().enumerate() {
        values.extend([Value::from(id), Value::from(group_id), Value::from(first_position + i as i64), Value::from(now)]);
    }
    db.execute_deferred(
        &format!(
            "INSERT INTO group_items (item_id, group_id, position, added_at) VALUES {marks} \
             ON CONFLICT (item_id) DO UPDATE SET group_id = excluded.group_id, \
             position = excluded.position, added_at = excluded.added_at"
        ),
        &values,
    )
}

/// Take these items out of their group (deferred).
pub fn remove(db: &Database, item_ids: &[i64]) -> Result<()> {
    if item_ids.is_empty() {
        return Ok(());
    }
    let marks = vec!["?"; item_ids.len()].join(", ");
    let values: Vec<Value> = item_ids.iter().map(|&id| Value::from(id)).collect();
    db.execute_deferred(&format!("DELETE FROM group_items WHERE item_id IN ({marks})"), &values)
}

/// Positions 0..N-1 in the order of `item_ids` (one statement, deferred).
pub fn reorder(db: &Database, group_id: i64, item_ids: &[i64]) -> Result<()> {
    if item_ids.is_empty() {
        return Ok(());
    }
    let cases = vec!["WHEN ? THEN ?"; item_ids.len()].join(" ");
    let marks = vec!["?"; item_ids.len()].join(", ");
    let mut values = Vec::new();
    for (i, &id) in item_ids.iter().enumerate() {
        values.extend([Value::from(id), Value::from(i)]);
    }
    values.push(Value::from(group_id));
    values.extend(item_ids.iter().map(|&id| Value::from(id)));
    db.execute_deferred(
        &format!("UPDATE group_items SET position = CASE item_id {cases} END WHERE group_id = ? AND item_id IN ({marks})"),
        &values,
    )
}

/// The colors of the project's groups that are not archived.
pub fn used_colors(db: &Database, project_id: i64) -> Result<Vec<String>> {
    Ok(db
        .query("SELECT color FROM item_groups WHERE project_id = ? AND archived = 0", params![project_id])?
        .iter()
        .map(|r| r.at(0))
        .collect())
}

/// When an item joined its group, and which group (for the item's timeline).
pub fn membership_of(db: &Database, item_id: i64) -> Result<Option<(ItemGroup, String)>> {
    let sql = format!(
        "{WITH_MEMBERS}WHERE g.id = (SELECT group_id FROM group_items WHERE item_id = ?) ORDER BY m.position, m.item_id"
    );
    let group = groups(&db.query(&sql, params![item_id])?).into_iter().next();
    Ok(group.and_then(|g| {
        let at = g.members.iter().find(|m| m.item_id == item_id)?.added_at.clone();
        Some((g, at))
    }))
}

pub fn set_archived(db: &Database, group_id: i64, archived: bool) -> Result<()> {
    db.execute_deferred("UPDATE item_groups SET archived = ? WHERE id = ?", params![archived, group_id])
}

/// Automatic archiving of groups (GIANO-18.3): archive the groups of these items (just
/// archived automatically) that are not archived, whose items are all archived now and at
/// least one of them "Concluído". Returns their ids (one statement).
pub fn archive_done(db: &Database, item_ids: &[i64]) -> Result<Vec<i64>> {
    if item_ids.is_empty() {
        return Ok(Vec::new());
    }
    let marks = vec!["?"; item_ids.len()].join(", ");
    let values: Vec<Value> = item_ids.iter().map(|&id| Value::from(id)).collect();
    let rows = db.query(
        &format!(
            "UPDATE item_groups SET archived = 1 WHERE archived = 0              AND id IN (SELECT group_id FROM group_items WHERE item_id IN ({marks}))              AND NOT EXISTS (SELECT 1 FROM group_items m JOIN item_versions v                ON v.item_id = m.item_id AND v.rev_end IS NULL                WHERE m.group_id = item_groups.id AND v.archived = 0)              AND EXISTS (SELECT 1 FROM group_items m JOIN item_versions v                ON v.item_id = m.item_id AND v.rev_end IS NULL                WHERE m.group_id = item_groups.id AND v.status = 'done')              RETURNING id"
        ),
        &values,
    )?;
    Ok(rows.iter().map(|r| r.at(0)).collect())
}

/// The current items of every group that is not archived, with the group's number and name
/// (search by group name, GIANO-18.3: the name is matched by the caller). One query.
pub fn items_by_group_name(db: &Database, project_id: Option<i64>) -> Result<Vec<Row>> {
    let mut sql = String::from(
        "SELECT i.id AS item_id, p.id AS project_id,
                p.code || '-' || i.number
                    || CASE WHEN i.addendum > 0 THEN '.' || i.addendum ELSE '' END AS code,
                v.title, v.status, v.archived, g.number AS group_number, g.name AS group_name
         FROM item_groups g JOIN group_items m ON m.group_id = g.id
         JOIN items i ON i.id = m.item_id
         JOIN item_versions v ON v.item_id = i.id AND v.rev_end IS NULL
         JOIN projects p ON p.id = g.project_id
         WHERE g.archived = 0",
    );
    let mut values: Vec<Value> = Vec::new();
    if let Some(pid) = project_id {
        sql.push_str(" AND g.project_id = ?");
        values.push(pid.into());
    }
    sql.push_str(" ORDER BY p.code, g.number, m.position");
    db.query(&sql, &values)
}
