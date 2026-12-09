//! `ItemPr`: a pull request linked to an item. Not versioned (like the control date): the
//! same at every revision. Linking one moves the item to "Desenvolvido" (a versioned change).

use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;

use crate::error::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ItemPr {
    pub id: i64,
    pub item_id: i64,
    pub url: String,
    pub created_at: String,
    /// `owner/repo#12` (the URL when it is not a known PR page).
    pub label: String,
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
    }
}
