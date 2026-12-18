//! `TimelineEntry`: one moment in the life of an item (GIANO-12), built from its versions
//! (each one starts in a revision) and the pull requests linked to it.
//!
//! No diff of the content: only WHEN the item changed and, in short, what (`Criado`,
//! `Status Aberto → Em desenvolvimento`, `Arquivado`...). The control date is not versioned
//! and keeps no change date, so it is not part of the timeline.

use serde::Serialize;

use super::{compare_items, Field, FieldChange, FieldValue, ItemGroup, ItemPr, ItemView, Revision};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TimelineKind {
    Created,
    Changed,
    Archived,
    Restored,
    Deleted,
    /// A pull request linked to the item (not versioned: no revision).
    Pr,
    /// The item joined its group (GIANO-18; not versioned: no revision).
    Group,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TimelineEntry {
    pub kind: TimelineKind,
    /// The revision of the change (`None` for a pull request).
    pub revision: Option<i64>,
    /// The summary of that revision (its title, for an open one).
    pub revision_title: String,
    pub revision_open: bool,
    /// ISO date/time: of the revision, or of the PR link.
    pub at: String,
    /// What happened, in short (`["Status Aberto → Em desenvolvimento", "Tags +ux"]`).
    pub events: Vec<String>,
    /// The item is archived after this change (to open the list at the revision with the
    /// archive shown).
    pub archived: bool,
    /// The PR's URL (`kind == Pr`).
    pub url: Option<String>,
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn describe(change: &FieldChange) -> String {
    match (&change.field, &change.new) {
        (Field::Archived, FieldValue::Bool(true)) => "Arquivado".into(),
        (Field::Archived, _) => "Restaurado".into(),
        _ => capitalize(&change.describe()),
    }
}

/// The timeline of an item, oldest first. `history` = its versions ordered by `rev_start`;
/// `revisions` = at least the revisions they start or end in (others are ignored); `prs` =
/// the PRs linked to it; `group` = its group and when it joined (only the current group is
/// known: membership is not versioned).
pub fn item_timeline(
    history: &[ItemView],
    revisions: &[Revision],
    prs: &[ItemPr],
    group: Option<(&ItemGroup, &str)>,
) -> Vec<TimelineEntry> {
    let rev = |number: i64| revisions.iter().find(|r| r.number == number);
    let entry = |kind, number: i64, archived: bool, events: Vec<String>| {
        let r = rev(number);
        TimelineEntry {
            kind,
            revision: Some(number),
            revision_title: r.map(|r| r.title.clone()).unwrap_or_default(),
            revision_open: r.is_some_and(|r| r.is_open),
            at: r.map(|r| r.created_at.clone()).unwrap_or_default(),
            archived,
            events,
            url: None,
        }
    };

    let mut out = Vec::new();
    let mut previous: Option<&ItemView> = None;
    for v in history {
        match previous {
            // A version that does not continue the previous one (should not happen: a deleted
            // item has no new version) is shown as a new start.
            Some(p) if p.rev_end == Some(v.rev_start) => {
                let changes = compare_items(&p.data, &v.data);
                let kind = match changes.as_slice() {
                    [c] if c.field == Field::Archived && v.data.archived => TimelineKind::Archived,
                    [c] if c.field == Field::Archived => TimelineKind::Restored,
                    _ => TimelineKind::Changed,
                };
                let mut events: Vec<String> = changes.iter().map(describe).collect();
                if events.is_empty() {
                    events.push("Nova versão sem mudança visível".into());
                }
                out.push(entry(kind, v.rev_start, v.data.archived, events));
            }
            _ => {
                let what = if v.is_addendum() {
                    format!("Criado (adendo de {})", v.parent_code().unwrap_or_default())
                } else {
                    "Criado".to_string()
                };
                let status = format!("Status {}", v.data.status.label());
                let mut events = vec![what, status];
                if v.data.archived {
                    events.push("Arquivado".into());
                }
                out.push(entry(TimelineKind::Created, v.rev_start, v.data.archived, events));
            }
        }
        previous = Some(v);
    }
    if let Some(last) = history.last() {
        if let Some(end) = last.rev_end {
            out.push(entry(TimelineKind::Deleted, end, false, vec!["Excluído".into()]));
        }
    }

    for pr in prs {
        out.push(TimelineEntry {
            kind: TimelineKind::Pr,
            revision: None,
            revision_title: String::new(),
            revision_open: false,
            at: pr.created_at.clone(),
            archived: false,
            events: vec![match &pr.group_code {
                Some(code) => format!("PR do grupo {code} vinculado: {}", pr.label),
                None => format!("PR vinculado: {}", pr.label),
            }],
            url: Some(pr.url.clone()),
        });
    }
    if let Some((g, at)) = group {
        out.push(TimelineEntry {
            kind: TimelineKind::Group,
            revision: None,
            revision_title: String::new(),
            revision_open: false,
            at: at.to_string(),
            archived: false,
            events: vec![format!("Entrou no grupo {} · {}", g.code, g.name)],
            url: None,
        });
    }
    // Revisions are in order already (and their dates grow with the number: an open revision
    // is always the latest); a stable sort by date puts each PR in its place.
    out.sort_by(|a, b| a.at.cmp(&b.at));
    out
}
