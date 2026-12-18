//! Group service (GIANO-18): groups of items of a project.
//!
//! A group has a name, a color of the fixed palette, a description and, optionally, a
//! difficulty/priority set by hand (`None` = automatic, the highest among its items). An item
//! belongs to at most one group; its order there is `position`.
//!
//! Groups and membership are NOT versioned (like PRs and the control date): no revision, the
//! same at every revision. Progress and status are derived from the items
//! (`domain::group_summary`). Same rules as `src/giano/services/groups.py`.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;

use crate::db::groups as repo;
use crate::db::items as items_repo;
use crate::db::projects as projects_repo;
use crate::domain::{
    group_summary, next_group_color, parse_group_number, GroupData, GroupSummary, ItemGroup, ItemView, Priority,
};
use crate::error::{Error, Result};
use crate::services::Giano;

pub struct GroupService<'g> {
    pub(crate) g: &'g Giano,
}

/// What `add` did: items added now (`moved` = codes of those that came from another group,
/// with its code and name), and items already in the group.
#[derive(Debug, Clone, Serialize)]
pub struct GroupAddResult {
    pub group: ItemGroup,
    pub added: Vec<ItemView>,
    pub moved: Vec<MovedItem>,
    pub already: Vec<ItemView>,
    /// The groups the moved items left (their members after the move).
    pub left: Vec<ItemGroup>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MovedItem {
    pub item_id: i64,
    pub code: String,
    pub from_id: i64,
    pub from_code: String,
    pub from_name: String,
}

/// A new group: name required; the rest optional (`color` `None` = the next free one).
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct NewGroup {
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub difficulty: Option<i64>,
    #[serde(default)]
    pub priority: Option<Priority>,
}

fn not_found() -> Error {
    Error::validation("Grupo não encontrado.")
}

impl<'g> GroupService<'g> {
    fn db(&self) -> &crate::db::Database {
        &self.g.db
    }

    fn require_active(&self, project_id: i64) -> Result<()> {
        let project = projects_repo::get(self.db(), project_id)?.ok_or_else(|| Error::validation("Projeto não encontrado."))?;
        if !project.active {
            return Err(Error::validation("Projeto arquivado: somente leitura."));
        }
        Ok(())
    }

    // -- reading --------------------------------------------------------------

    /// The groups of a project with their members, by number (one query).
    pub fn list(&self, project_id: i64) -> Result<Vec<ItemGroup>> {
        repo::for_project(self.db(), project_id)
    }

    pub fn get(&self, group_id: i64) -> Result<Option<ItemGroup>> {
        repo::get(self.db(), group_id)
    }

    pub fn require(&self, group_id: i64) -> Result<ItemGroup> {
        self.get(group_id)?.ok_or_else(not_found)
    }

    /// A group by `G3` / `3` / `MERC-G3` or by its name (case and accents ignored).
    pub fn find(&self, project_id: i64, reference: &str) -> Result<ItemGroup> {
        let number = parse_group_number(reference);
        let key = crate::domain::fold_text(reference);
        self.list(project_id)?
            .into_iter()
            .find(|g| number == Some(g.number) || crate::domain::fold_text(&g.name) == key)
            .ok_or_else(|| Error::validation(format!("Grupo não encontrado: {} (use G1, G2... ou o nome).", reference.trim())))
    }

    /// The group of an item and when it joined (one query).
    pub fn group_of(&self, item_id: i64) -> Result<Option<(ItemGroup, String)>> {
        repo::membership_of(self.db(), item_id)
    }

    /// Progress, status, difficulty and priority of a group from the project's list (`items`:
    /// the current views, archived included; members absent from it are ignored).
    pub fn summary(&self, group: &ItemGroup, items: &[ItemView]) -> GroupSummary {
        let by_id: HashMap<i64, &ItemView> = items.iter().map(|v| (v.item_id, v)).collect();
        let members: Vec<&ItemView> = group.members.iter().filter_map(|m| by_id.get(&m.item_id).copied()).collect();
        group_summary(group, &members)
    }

    // -- changes ----------------------------------------------------------------

    /// Create a group (the next number of the project; without a color, the next one of the
    /// palette no group uses) and, optionally, put items in it (`move_items`: also the ones in
    /// another group).
    pub fn create(&self, project_id: i64, new: &NewGroup, item_ids: &[i64], move_items: bool) -> Result<GroupAddResult> {
        self.db().transaction(|| {
            self.require_active(project_id)?;
            let color = match &new.color {
                Some(c) if !c.trim().is_empty() => c.clone(),
                _ => next_group_color(&repo::used_colors(self.db(), project_id)?),
            };
            let data = GroupData {
                name: new.name.clone(),
                color,
                description: new.description.clone(),
                difficulty: new.difficulty,
                priority: new.priority,
            }
            .normalized()?;
            let now = self.g.now_iso();
            let (id, _) = repo::insert(self.db(), project_id, &data, &now)?;
            if item_ids.is_empty() {
                let group = self.require(id)?;
                return Ok(GroupAddResult { group, added: vec![], moved: vec![], already: vec![], left: vec![] });
            }
            self.add(id, item_ids, move_items)
        })
    }

    pub fn update(&self, group_id: i64, data: &GroupData) -> Result<ItemGroup> {
        let data = data.normalized()?;
        self.db().transaction(|| {
            let mut group = self.require(group_id)?;
            self.require_active(group.project_id)?;
            if data != group.data() {
                repo::update(self.db(), group_id, &data)?;
            }
            group.name = data.name;
            group.color = data.color;
            group.description = data.description;
            group.difficulty = data.difficulty;
            group.priority = data.priority;
            Ok(group)
        })
    }

    /// Delete a group; its items stay in the list, without a group. Returns it as it was.
    pub fn delete(&self, group_id: i64) -> Result<ItemGroup> {
        self.db().transaction(|| {
            let group = self.require(group_id)?;
            self.require_active(group.project_id)?;
            repo::delete(self.db(), group_id)?;
            Ok(group)
        })
    }

    /// Archive a group (it leaves the sidebar, the filter and the grouped list; its items stay
    /// in the list and in the group) or restore it (GIANO-18.3). No revision.
    pub fn set_archived(&self, group_id: i64, archived: bool) -> Result<ItemGroup> {
        self.db().transaction(|| {
            let mut group = self.require(group_id)?;
            self.require_active(group.project_id)?;
            if group.archived != archived {
                repo::set_archived(self.db(), group_id, archived)?;
            }
            group.archived = archived;
            Ok(group)
        })
    }

    /// Put items at the end of a group, in the order given. An item already in another group
    /// is refused unless `move_items` (then it moves: one item, one group). Archived items are
    /// refused. All or nothing.
    pub fn add(&self, group_id: i64, item_ids: &[i64], move_items: bool) -> Result<GroupAddResult> {
        let mut seen = HashSet::new();
        let ids: Vec<i64> = item_ids.iter().copied().filter(|id| seen.insert(*id)).collect();
        if ids.is_empty() {
            return Err(Error::validation("Informe ao menos um item."));
        }
        self.db().transaction(|| {
            let group = self.require(group_id)?;
            self.require_active(group.project_id)?;
            if group.archived {
                return Err(Error::validation(format!(
                    "O grupo {} ({}) está arquivado: restaure-o antes de pôr itens nele.",
                    group.code, group.name
                )));
            }
            let mut found: HashMap<i64, ItemView> =
                items_repo::get_current_many(self.db(), &ids)?.into_iter().map(|v| (v.item_id, v)).collect();
            let items = ids
                .iter()
                .map(|id| found.remove(id).ok_or_else(|| Error::validation("Item não encontrado ou excluído.")))
                .collect::<Result<Vec<_>>>()?;
            for v in &items {
                if v.project_id != group.project_id {
                    return Err(Error::validation(format!("{} não é do projeto do grupo.", v.code())));
                }
                if v.data.archived {
                    return Err(Error::validation(format!("{} está arquivado: restaure-o antes de pô-lo num grupo.", v.code())));
                }
            }
            let (current, last) = repo::memberships(self.db(), &ids, group_id)?;
            let others: BTreeMap<i64, ItemGroup> = if current.values().any(|&g| g != group_id) {
                self.list(group.project_id)?.into_iter().map(|g| (g.id, g)).collect()
            } else {
                BTreeMap::new()
            };
            let (mut added, mut moved, mut already, mut todo) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            for v in items {
                match current.get(&v.item_id) {
                    Some(&g) if g == group_id => {
                        already.push(v);
                        continue;
                    }
                    Some(g) => {
                        let other = &others[g];
                        if !move_items {
                            return Err(Error::validation(format!(
                                "{} já está no grupo {} ({}): confirme para movê-lo para {} ({}).",
                                v.code(),
                                other.code,
                                other.name,
                                group.code,
                                group.name
                            )));
                        }
                        moved.push(MovedItem {
                            item_id: v.item_id,
                            code: v.code(),
                            from_id: other.id,
                            from_code: other.code.clone(),
                            from_name: other.name.clone(),
                        });
                    }
                    None => {}
                }
                todo.push(v.item_id);
                added.push(v);
            }
            let now = self.g.now_iso();
            repo::add(self.db(), group_id, &todo, last + 1, &now)?;
            // The groups after the change, built in memory (no read back).
            let mut group = group;
            for (i, &item_id) in todo.iter().enumerate() {
                group.members.push(crate::domain::GroupMember { item_id, position: last + 1 + i as i64, added_at: now.clone() });
            }
            let mut left: Vec<ItemGroup> = Vec::new();
            for m in &moved {
                if !left.iter().any(|g| g.id == m.from_id) {
                    left.push(others[&m.from_id].clone());
                }
                if let Some(g) = left.iter_mut().find(|g| g.id == m.from_id) {
                    g.members.retain(|x| x.item_id != m.item_id);
                }
            }
            Ok(GroupAddResult { group, added, moved, already, left })
        })
    }

    /// Take items out of their group (they stay in the list). Returns the ids of the groups
    /// they left.
    pub fn remove(&self, item_ids: &[i64]) -> Result<Vec<i64>> {
        if item_ids.is_empty() {
            return Err(Error::validation("Informe ao menos um item."));
        }
        self.db().transaction(|| {
            let views = items_repo::get_current_many(self.db(), item_ids)?;
            let projects: HashSet<i64> = views.iter().map(|v| v.project_id).collect();
            for project_id in projects {
                self.require_active(project_id)?;
            }
            let (current, _) = repo::memberships(self.db(), item_ids, 0)?;
            let ids: Vec<i64> = current.keys().copied().collect();
            repo::remove(self.db(), &ids)?;
            let mut groups: Vec<i64> = current.values().copied().collect();
            groups.sort_unstable();
            groups.dedup();
            Ok(groups)
        })
    }

    /// Set the order of the items of a group: `item_ids` = all of them, in the new order.
    pub fn reorder(&self, group_id: i64, item_ids: &[i64]) -> Result<ItemGroup> {
        self.db().transaction(|| {
            let mut group = self.require(group_id)?;
            self.require_active(group.project_id)?;
            let mut seen = HashSet::new();
            let ids: Vec<i64> = item_ids.iter().copied().filter(|id| seen.insert(*id)).collect();
            let mut a = ids.clone();
            let mut b = group.item_ids();
            a.sort_unstable();
            b.sort_unstable();
            if a != b {
                return Err(Error::validation("A nova ordem deve ter exatamente os itens do grupo."));
            }
            repo::reorder(self.db(), group_id, &ids)?;
            let added: HashMap<i64, String> = group.members.iter().map(|m| (m.item_id, m.added_at.clone())).collect();
            group.members = ids
                .iter()
                .enumerate()
                .map(|(i, &item_id)| crate::domain::GroupMember { item_id, position: i as i64, added_at: added[&item_id].clone() })
                .collect();
            Ok(group)
        })
    }
}
