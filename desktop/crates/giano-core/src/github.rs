//! The status of GitHub pull requests, read with the `gh` of the computer (its own
//! authentication: no token is ever stored by the Giano). Desktop only (GIANO-7).

use std::time::Duration;

use serde::Deserialize;

use crate::domain::PrState;
use crate::error::{Error, Result};
use crate::process;

const TIMEOUT: Duration = Duration::from_secs(30);

/// What GitHub says about one pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrStatus {
    pub state: PrState,
    pub merged_at: Option<String>,
}

/// A failure that stops the whole check (no `gh`, not logged in, offline), not just one PR.
#[derive(Debug)]
pub enum ReadError {
    Fatal(String),
    Pr(String),
}

#[derive(Deserialize)]
struct PrView {
    state: String,
    #[serde(rename = "mergedAt", default)]
    merged_at: Option<String>,
}

/// `gh pr view --json state,mergedAt` output → status (`OPEN`, `MERGED`, `CLOSED`).
pub fn parse_pr_view(json: &str) -> Result<PrStatus> {
    let view: PrView = serde_json::from_str(json.trim())
        .map_err(|e| Error::validation(format!("Resposta inesperada do gh: {e}")))?;
    let state = match view.state.to_ascii_uppercase().as_str() {
        "OPEN" => PrState::Open,
        "MERGED" => PrState::Merged,
        "CLOSED" => PrState::Closed,
        other => return Err(Error::validation(format!("Status de PR desconhecido: {other}"))),
    };
    // GitHub sends `mergedAt: null` (or an empty string) for a PR not merged.
    let merged_at = view.merged_at.filter(|m| !m.trim().is_empty() && state == PrState::Merged);
    Ok(PrStatus { state, merged_at })
}

/// Classify a failed `gh` run: an authentication or network problem stops the check (the
/// next PRs would fail the same way); anything else is about this PR only.
pub fn classify_failure(stderr: &str) -> ReadError {
    let text = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).take(3).collect::<Vec<_>>().join(" ");
    let lower = text.to_lowercase();
    if lower.contains("gh auth login") || lower.contains("not logged") || lower.contains("authentication") {
        ReadError::Fatal("O gh não está autenticado neste computador (rode gh auth login): o status dos PRs não foi atualizado.".into())
    } else if lower.contains("could not resolve host")
        || lower.contains("connect")
        || lower.contains("timeout")
        || lower.contains("network")
    {
        ReadError::Fatal("Sem acesso ao GitHub agora: o status dos PRs não foi atualizado.".into())
    } else {
        ReadError::Pr(text)
    }
}

/// Ask GitHub (through `gh`) about one pull request.
pub fn pr_status(url: &str) -> std::result::Result<PrStatus, ReadError> {
    let Some(gh) = process::find_on_path("gh") else {
        return Err(ReadError::Fatal(
            "O gh (GitHub CLI) não foi encontrado neste computador: o status dos PRs não é atualizado.".into(),
        ));
    };
    let mut cmd = process::command(gh);
    cmd.args(["pr", "view", url, "--json", "state,mergedAt"]).env("GH_PROMPT_DISABLED", "1").env("NO_COLOR", "1");
    let out = process::run(cmd, None, None, TIMEOUT).map_err(|e| ReadError::Fatal(e.to_string()))?;
    if !out.success {
        return Err(classify_failure(&out.stderr));
    }
    parse_pr_view(&out.stdout).map_err(|e| ReadError::Pr(e.to_string()))
}

/// The status of each URL. Stops at the first failure that would repeat for every PR (that
/// message is returned); a PR that fails alone is skipped (its message too, if no other).
pub fn read_statuses(urls: &[String]) -> (Vec<(String, PrStatus)>, Option<String>) {
    let mut out = Vec::new();
    let mut warning = None;
    for url in urls {
        match pr_status(url) {
            Ok(status) => out.push((url.clone(), status)),
            Err(ReadError::Fatal(m)) => return (out, Some(m)),
            Err(ReadError::Pr(m)) => {
                warning.get_or_insert_with(|| format!("Não foi possível ler o PR {}: {m}", crate::domain::pr_label(url)));
            }
        }
    }
    (out, warning)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gh_output() {
        let merged = parse_pr_view(r#"{"mergedAt":"2026-12-08T15:30:00Z","state":"MERGED"}"#).unwrap();
        assert_eq!(merged, PrStatus { state: PrState::Merged, merged_at: Some("2026-12-08T15:30:00Z".into()) });
        let open = parse_pr_view("{\"mergedAt\":null,\"state\":\"OPEN\"}\n").unwrap();
        assert_eq!(open, PrStatus { state: PrState::Open, merged_at: None });
        assert_eq!(parse_pr_view(r#"{"mergedAt":"","state":"CLOSED"}"#).unwrap().state, PrState::Closed);
        assert!(parse_pr_view(r#"{"state":"DRAFT"}"#).is_err());
        assert!(parse_pr_view("not json").is_err());
    }

    #[test]
    fn classifies_failures() {
        assert!(matches!(
            classify_failure("To get started with GitHub CLI, please run:  gh auth login"),
            ReadError::Fatal(_)
        ));
        assert!(matches!(classify_failure("error connecting to api.github.com"), ReadError::Fatal(_)));
        match classify_failure("GraphQL: Could not resolve to a PullRequest with the number of 999.") {
            ReadError::Pr(m) => assert!(m.contains("999")),
            ReadError::Fatal(_) => panic!("one PR only"),
        }
    }
}
