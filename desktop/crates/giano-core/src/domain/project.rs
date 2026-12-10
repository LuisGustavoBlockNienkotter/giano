//! `Project`: a list of items with its own code (`MERC`) and revision history.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Project {
    pub id: i64,
    pub code: String,
    pub name: String,
    pub description: String,
    pub active: bool,
    pub created_at: String,
    /// The git remote of the project's repository (shared, without credentials; "" = none).
    /// The local folder is per computer (`config::repo_path`).
    pub repo_remote: String,
    /// Days an item stays "Concluído" before it is archived automatically (one of
    /// `AUTO_ARCHIVE_OPTIONS`); `None` = off, only manual archiving (GIANO-4).
    pub auto_archive_days: Option<i64>,
}

/// The choices of automatic archiving: days and their label (`None` = off).
pub const AUTO_ARCHIVE_OPTIONS: [(Option<i64>, &str); 6] = [
    (None, "Desativado"),
    (Some(7), "7 dias"),
    (Some(15), "15 dias"),
    (Some(30), "30 dias"),
    (Some(90), "3 meses"),
    (Some(180), "6 meses"),
];

/// The label of an automatic archiving setting (`"Desativado"`, `"3 meses"`...).
pub fn auto_archive_label(days: Option<i64>) -> String {
    AUTO_ARCHIVE_OPTIONS
        .iter()
        .find(|(d, _)| *d == days)
        .map_or_else(|| format!("{} dias", days.unwrap_or(0)), |(_, l)| l.to_string())
}
