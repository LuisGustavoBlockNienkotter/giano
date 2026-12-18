//! `ItemPr`: a pull request linked to an item. Not versioned (like the control date): the
//! same at every revision. Linking one moves the item to "Desenvolvido" (a versioned change).

use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;

use super::choice::choice_enum;
use crate::error::{Error, Result};

choice_enum!(
    /// The status of a pull request as last read from GitHub (`gh pr view`).
    PrState {
        Open = "open", "Aberto";
        Merged = "merged", "Mergeado";
        Closed = "closed", "Fechado sem merge";
    }
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ItemPr {
    pub id: i64,
    pub item_id: i64,
    pub url: String,
    pub created_at: String,
    /// `owner/repo#12` (the URL when it is not a known PR page).
    pub label: String,
    /// Last status read from GitHub (V9); `None` = never read (or not a GitHub PR).
    pub state: Option<PrState>,
    /// The label of `state` ("Mergeado"...).
    pub state_label: Option<String>,
    /// When GitHub merged it (ISO 8601, as GitHub gives it).
    pub merged_at: Option<String>,
    /// When the status was last read.
    pub checked_at: Option<String>,
    /// A PR of the item's group (GIANO-18.2: `group_prs`), shown with the item's own PRs; `id`
    /// is then the id in `group_prs`. `None` = linked to the item itself.
    pub group_id: Option<i64>,
    /// `G3`, with `group_id`.
    pub group_code: Option<String>,
}

impl ItemPr {
    /// Still worth asking GitHub about: never read, or open. A merged or closed PR is final.
    pub fn needs_check(&self) -> bool {
        matches!(self.state, None | Some(PrState::Open))
    }
}

/// The pull requests of one item at a glance (the list's indicator and its filter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PrSummaryKind {
    /// At least one merged and none still open (one closed without merge was replaced).
    Merged,
    /// Some merged, some still open: "1 de 2".
    Partial,
    Open,
    /// Every one closed without merge.
    Closed,
    /// Never read (no `gh`, offline, not GitHub).
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PrSummary {
    pub kind: PrSummaryKind,
    /// Merged PRs and the PRs not closed without merge.
    pub merged: usize,
    pub total: usize,
    pub label: String,
}

/// The summary of an item's pull requests (`None` without any). Same rules as
/// `domain.pr_summary` in Python (the CLI shows the same label).
pub fn pr_summary(prs: &[ItemPr]) -> Option<PrSummary> {
    if prs.is_empty() {
        return None;
    }
    let count = |s: PrState| prs.iter().filter(|p| p.state == Some(s)).count();
    let (merged, closed, open) = (count(PrState::Merged), count(PrState::Closed), count(PrState::Open));
    let pending = prs.len() - merged - closed;
    let total = merged + pending;
    let one = |n: usize, a: &str, b: &str| if n == 1 { a.to_string() } else { b.to_string() };
    let (kind, label) = if merged > 0 && pending == 0 {
        (PrSummaryKind::Merged, one(merged, "PR mergeado", "PRs mergeados"))
    } else if merged > 0 {
        (PrSummaryKind::Partial, format!("PRs: {merged} de {total} mergeados"))
    } else if open > 0 {
        (PrSummaryKind::Open, one(total, "PR aberto", "PRs abertos"))
    } else if pending == 0 {
        return Some(PrSummary {
            kind: PrSummaryKind::Closed,
            merged: 0,
            total: 0,
            label: one(closed, "PR fechado", "PRs fechados"),
        });
    } else {
        (PrSummaryKind::Unknown, one(total, "PR vinculado", "PRs vinculados"))
    };
    Some(PrSummary { kind, merged, total, label })
}

/// A GitHub pull request page (`https://github.com/owner/repo/pull/12`, or a GitHub
/// Enterprise host with the same path): the ones `gh` can read.
pub fn is_github_pr(url: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^https?://[^/\s]+/[^/\s]+/[^/\s]+/pull/\d+$").unwrap()).is_match(url)
}

/// A pull/merge request page: GitHub (/pull/12), GitLab (/-/merge_requests/12), Bitbucket
/// (/pull-requests/12), Azure DevOps (/pullrequest/12). Group 0 = the canonical URL.
fn pr_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^https?://[^/\s]+/(.+?)/(?:-/)?(?:pull|pulls|merge_requests|pull-requests|pullrequest)/(\d+)")
            .unwrap()
    })
}

/// The URL of a pull request as it is stored: a known PR page is cut after its number
/// (`.../pull/12/files` → `.../pull/12`); any other http(s) URL is kept. Without `validate`
/// anything is accepted (to remove a link).
pub fn normalize_pr_url(url: &str, validate: bool) -> Result<String> {
    let url = url.trim().trim_end_matches('/');
    if let Some(m) = pr_re().find(url) {
        return Ok(m.as_str().to_string());
    }
    let looks_like_url = {
        let lower = url.to_lowercase();
        (lower.starts_with("http://") || lower.starts_with("https://"))
            && url.len() > 8
            && !url.chars().any(char::is_whitespace)
    };
    if validate && !looks_like_url {
        return Err(Error::validation("Informe o endereço do PR (https://...)."));
    }
    Ok(url.to_string())
}

/// `owner/repo#12` for a known PR page; the URL otherwise.
pub fn pr_label(url: &str) -> String {
    let url = url.trim();
    match pr_re().captures(url) {
        Some(c) => format!("{}#{}", c[1].replace("/_git/", "/"), &c[2]),
        None => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PR: &str = "https://github.com/acme/loja/pull/12";

    #[test]
    fn urls_and_labels() {
        assert_eq!(normalize_pr_url(" https://github.com/acme/loja/pull/12/files ", true).unwrap(), PR);
        assert!(normalize_pr_url("https://gitlab.com/g/sub/proj/-/merge_requests/7/diffs", true)
            .unwrap()
            .ends_with("/merge_requests/7"));
        assert_eq!(normalize_pr_url("https://example.com/review/9/", true).unwrap(), "https://example.com/review/9");
        assert!(normalize_pr_url("acme/loja#12", true).is_err());
        assert_eq!(normalize_pr_url("acme/loja#12", false).unwrap(), "acme/loja#12");
        assert_eq!(pr_label(PR), "acme/loja#12");
        assert_eq!(pr_label("https://dev.azure.com/org/proj/_git/repo/pullrequest/5"), "org/proj/repo#5");
        assert_eq!(pr_label("https://example.com/review/9"), "https://example.com/review/9");
        assert!(is_github_pr(PR));
        assert!(is_github_pr("https://github.example.com/acme/loja/pull/3"));
        assert!(!is_github_pr("https://gitlab.com/g/proj/-/merge_requests/7"));
        assert!(!is_github_pr("https://example.com/review/9"));
    }

    fn pr(state: Option<PrState>) -> ItemPr {
        ItemPr {
            id: 1,
            item_id: 1,
            url: PR.into(),
            created_at: String::new(),
            label: String::new(),
            state,
            state_label: None,
            merged_at: None,
            checked_at: None,
            group_id: None,
            group_code: None,
        }
    }

    #[test]
    fn summaries() {
        use PrState::*;
        let s = |states: &[Option<PrState>]| pr_summary(&states.iter().map(|s| pr(*s)).collect::<Vec<_>>());
        assert_eq!(s(&[]), None);
        assert_eq!(s(&[None]).unwrap().label, "PR vinculado");
        assert_eq!(s(&[Some(Open)]).unwrap().kind, PrSummaryKind::Open);
        assert_eq!(s(&[Some(Merged)]).unwrap().label, "PR mergeado");
        let partial = s(&[Some(Merged), Some(Open), Some(Closed)]).unwrap();
        assert_eq!((partial.kind, partial.merged, partial.total), (PrSummaryKind::Partial, 1, 2));
        assert_eq!(partial.label, "PRs: 1 de 2 mergeados");
        assert_eq!(s(&[Some(Merged), Some(Closed)]).unwrap().kind, PrSummaryKind::Merged);
        assert_eq!(s(&[Some(Merged), None]).unwrap().kind, PrSummaryKind::Partial);
        assert_eq!(s(&[Some(Closed), Some(Closed)]).unwrap().label, "PRs fechados");
        assert_eq!(s(&[Some(Closed), Some(Open)]).unwrap().label, "PR aberto");
        assert!(pr(None).needs_check() && pr(Some(Open)).needs_check() && !pr(Some(Merged)).needs_check());
    }
}
