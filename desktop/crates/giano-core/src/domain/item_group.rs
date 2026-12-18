//! Groups of items (GIANO-18): a name, a color of the fixed palette, a description and,
//! optionally, a difficulty/priority set by hand (`None` = automatic: the highest among the
//! group's items). Belonging to a group is NOT versioned (like PRs and the control date).
//! Same rules as `src/giano/domain.py`.

use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::choice::{choice_enum, fold};
use super::text::{collapse_spaces, normalize_body, re};
use super::{ItemStatus, ItemView, Priority, DIFFICULTY_MAX, DIFFICULTY_MIN};
use crate::error::{Error, Result};

/// The fixed palette: key stored in the database and its label. The interface maps each key
/// to a color readable in the light and the dark theme.
pub const GROUP_COLORS: [(&str, &str); 10] = [
    ("blue", "Azul"),
    ("emerald", "Verde"),
    ("orange", "Laranja"),
    ("violet", "Roxo"),
    ("pink", "Rosa"),
    ("cyan", "Ciano"),
    ("amber", "Amarelo"),
    ("red", "Vermelho"),
    ("lime", "Lima"),
    ("indigo", "Anil"),
];

/// A palette key from its key or its label (`Verde`, `emerald`).
pub fn normalize_group_color(color: &str) -> Result<String> {
    let key = fold(color);
    for (value, label) in GROUP_COLORS {
        if key == value || key == fold(label) {
            return Ok(value.to_string());
        }
    }
    let options: Vec<String> = GROUP_COLORS.iter().map(|(_, l)| l.to_lowercase()).collect();
    Err(Error::validation(format!("Cor inválida: '{color}'. Use uma destas: {}.", options.join(", "))))
}

/// The first palette color no group uses; with every one in use, the least used.
pub fn next_group_color<S: AsRef<str>>(used: &[S]) -> String {
    let count = |c: &str| used.iter().filter(|u| u.as_ref() == c).count();
    let least = GROUP_COLORS.iter().map(|(c, _)| count(c)).min().unwrap_or(0);
    GROUP_COLORS.iter().find(|(c, _)| count(c) == least).map(|(c, _)| c.to_string()).unwrap_or_default()
}

/// `G3`, `g3`, `3` or `MERC-G3` → 3; anything else (a name) → `None`.
pub fn parse_group_number(text: &str) -> Option<i64> {
    static RE: OnceLock<Regex> = OnceLock::new();
    re(&RE, r"(?i)^(?:[A-Z][A-Z0-9]{0,9}-)?G?(\d+)$").captures(text.trim()).and_then(|c| c[1].parse().ok())
}

/// Search by group name (GIANO-18.3): `None` when `text` does not find the group, else
/// `Grupo G1 · [Feature] grupos` (the words found between `[ ]`, like the FTS snippets). Every
/// word of `text` must start a word of the name (case and accents ignored), or be the code
/// (`g1`). Same rules as `domain.group_search_snippet` in Python.
pub fn group_search_snippet(number: i64, name: &str, text: &str) -> Option<String> {
    static WORD: OnceLock<Regex> = OnceLock::new();
    let word = re(&WORD, r"\w+");
    let tokens: Vec<String> = word.find_iter(&fold(text)).map(|m| m.as_str().to_string()).collect();
    if tokens.is_empty() {
        return None;
    }
    let words: Vec<&str> = name.split_whitespace().collect();
    let folded: Vec<Vec<String>> =
        words.iter().map(|w| word.find_iter(&fold(w)).map(|m| m.as_str().to_string()).collect()).collect();
    let code = format!("g{number}");
    let mut hit = vec![false; words.len()];
    for t in &tokens {
        let found: Vec<usize> =
            folded.iter().enumerate().filter(|(_, parts)| parts.iter().any(|p| p.starts_with(t.as_str()))).map(|(i, _)| i).collect();
        if found.is_empty() && *t != code {
            return None;
        }
        for i in found {
            hit[i] = true;
        }
    }
    let marked: Vec<String> =
        words.iter().enumerate().map(|(i, w)| if hit[i] { format!("[{w}]") } else { w.to_string() }).collect();
    Some(format!("Grupo G{number} · {}", marked.join(" ")))
}

choice_enum!(
    /// The status of a group, derived from its items (`group_summary`).
    GroupStatus {
        Open = "open", "Aberto";
        InProgress = "in_progress", "Em andamento";
        Developed = "developed", "Desenvolvido";
        Done = "done", "Concluído";
    }
);

/// What the user edits in a group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupData {
    pub name: String,
    pub color: String,
    #[serde(default)]
    pub description: String,
    /// `None` = automatic (the highest among the items).
    #[serde(default)]
    pub difficulty: Option<i64>,
    /// `None` = automatic (the most urgent among the items).
    #[serde(default)]
    pub priority: Option<Priority>,
}

impl GroupData {
    pub fn normalized(&self) -> Result<GroupData> {
        let name = collapse_spaces(&self.name);
        if name.is_empty() {
            return Err(Error::validation("O nome do grupo é obrigatório."));
        }
        if self.difficulty.is_some_and(|d| !(DIFFICULTY_MIN..=DIFFICULTY_MAX).contains(&d)) {
            return Err(Error::validation("Dificuldade deve ser um número de 1 a 5."));
        }
        Ok(GroupData {
            name,
            color: normalize_group_color(&self.color)?,
            description: normalize_body(&self.description),
            difficulty: self.difficulty,
            priority: self.priority,
        })
    }
}

/// An item in a group: its order there and when it joined (not versioned).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GroupMember {
    pub item_id: i64,
    pub position: i64,
    pub added_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ItemGroup {
    pub id: i64,
    pub project_id: i64,
    pub number: i64,
    /// `G3`.
    pub code: String,
    pub name: String,
    pub color: String,
    pub description: String,
    pub difficulty: Option<i64>,
    pub priority: Option<Priority>,
    pub archived: bool,
    pub created_at: String,
    /// The items, in the group's order.
    pub members: Vec<GroupMember>,
}

impl ItemGroup {
    pub fn data(&self) -> GroupData {
        GroupData {
            name: self.name.clone(),
            color: self.color.clone(),
            description: self.description.clone(),
            difficulty: self.difficulty,
            priority: self.priority,
        }
    }

    pub fn item_ids(&self) -> Vec<i64> {
        self.members.iter().map(|m| m.item_id).collect()
    }

    pub fn has(&self, item_id: i64) -> bool {
        self.members.iter().any(|m| m.item_id == item_id)
    }
}

/// A group at a glance, from its items that are not archived: the difficulty and the priority
/// in effect (`*_auto`: computed, not set by hand; `None` without items), progress (`done` of
/// `total`, discarded items left out) and the derived status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GroupSummary {
    pub difficulty: Option<i64>,
    pub difficulty_auto: bool,
    pub priority: Option<Priority>,
    pub priority_auto: bool,
    pub done: usize,
    pub total: usize,
    pub status: GroupStatus,
}

/// The summary of a group; `items` = the views of its members (missing or deleted ones are
/// simply absent). Same rules as `domain.group_summary` in Python.
pub fn group_summary(group: &ItemGroup, items: &[&ItemView]) -> GroupSummary {
    let live: Vec<&ItemView> = items.iter().copied().filter(|v| !v.data.archived).collect();
    let counted: Vec<&ItemView> = live.iter().copied().filter(|v| v.data.status != ItemStatus::Discarded).collect();
    let done = counted.iter().filter(|v| v.data.status == ItemStatus::Done).count();
    let total = counted.len();
    let status = if total > 0 && done == total {
        GroupStatus::Done
    } else if total > 0 && counted.iter().all(|v| matches!(v.data.status, ItemStatus::Developed | ItemStatus::Done)) {
        GroupStatus::Developed
    } else if counted
        .iter()
        .any(|v| matches!(v.data.status, ItemStatus::InProgress | ItemStatus::Developed | ItemStatus::Done))
    {
        GroupStatus::InProgress
    } else {
        GroupStatus::Open
    };
    let auto_difficulty = live.iter().map(|v| v.data.difficulty).max();
    let auto_priority = live.iter().map(|v| v.data.priority).min_by_key(|p| p.rank());
    GroupSummary {
        difficulty: group.difficulty.or(auto_difficulty),
        difficulty_auto: group.difficulty.is_none(),
        priority: group.priority.or(auto_priority),
        priority_auto: group.priority.is_none(),
        done,
        total,
        status,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_and_refs() {
        assert_eq!(normalize_group_color("Verde").unwrap(), "emerald");
        assert!(normalize_group_color("marrom").is_err());
        assert_eq!(next_group_color::<&str>(&[]), "blue");
        assert_eq!(next_group_color(&["blue", "emerald"]), "orange");
        let mut all: Vec<&str> = GROUP_COLORS.iter().map(|(c, _)| *c).collect();
        all.push("blue");
        assert_eq!(next_group_color(&all), "emerald");
        assert_eq!(parse_group_number("G3"), Some(3));
        assert_eq!(parse_group_number("merc-g2"), Some(2));
        assert_eq!(parse_group_number("7"), Some(7));
        assert_eq!(parse_group_number("Checkout"), None);
    }
}
