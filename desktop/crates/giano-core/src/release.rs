//! Versions of the Giano and new releases (GIANO-19, desktop "Configurações → Versão").
//!
//! The GitHub release is made only when a version tag (`vX.Y.Z`) is pushed
//! (`.github/workflows/release.yml`). "Gerar nova versão" writes the new version in every file
//! that has it, commits "Versão X.Y.Z", creates the tag and pushes `main` and the tag together
//! (`git push --atomic`); a failed push undoes the local commit and tag. Same rules as
//! `src/giano/release.py` (`giano versao nova`). Never touches the database.
//!
//! After the push the desktop follows the workflow run of the tag with `gh` (`ci_run`,
//! GIANO-31). On another branch or behind `origin/main` (clean tree only), `to_main` checks out
//! `main` and pulls before the plan is checked again (GIANO-33).

use std::fmt;
use std::path::Path;
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::domain::CommitInfo;
use crate::error::{Error, Result};
use crate::git;
use crate::process;

pub const BRANCH: &str = "main";
pub const REMOTE: &str = "origin";
const NETWORK: Duration = Duration::from_secs(10 * 60);
/// Commits listed by the plan.
const LOG_LIMIT: usize = 200;

/// Where the version of the app is written.
#[derive(Debug, Clone, Copy)]
enum Spec {
    /// The first N `"version": "..."` of a JSON file.
    Json(usize),
    /// `version = "..."` of a TOML [section].
    Toml(&'static str),
    /// `version` of the `[[package]]` entries with these names (Cargo.lock, uv.lock).
    Lock(&'static [&'static str]),
}

const VERSION_FILES: [(&str, Spec); 7] = [
    ("desktop/src-tauri/tauri.conf.json", Spec::Json(1)),
    ("desktop/package.json", Spec::Json(1)),
    ("desktop/package-lock.json", Spec::Json(2)),
    ("desktop/Cargo.toml", Spec::Toml("workspace.package")),
    ("desktop/Cargo.lock", Spec::Lock(&["giano-core", "giano-desktop"])),
    ("pyproject.toml", Spec::Toml("project")),
    ("uv.lock", Spec::Lock(&["giano"])),
];

// ---------------------------------------------------------------------------
// Versions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

/// Kind of a new version: Correção / Melhoria / Grande.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bump {
    Patch,
    Minor,
    Major,
}

impl Version {
    /// "0.2.0" or "v0.2.0".
    pub fn parse(text: &str) -> Result<Version> {
        let t = text.trim();
        let t = t.strip_prefix('v').unwrap_or(t);
        let parts: Vec<&str> = t.split('.').collect();
        let num = |s: &str| (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<u64>().ok()).flatten();
        match parts.as_slice() {
            [a, b, c] => match (num(a), num(b), num(c)) {
                (Some(major), Some(minor), Some(patch)) => Ok(Version { major, minor, patch }),
                _ => Err(invalid(text)),
            },
            _ => Err(invalid(text)),
        }
    }

    pub fn bump(self, kind: Bump) -> Version {
        match kind {
            Bump::Patch => Version { patch: self.patch + 1, ..self },
            Bump::Minor => Version { minor: self.minor + 1, patch: 0, ..self },
            Bump::Major => Version { major: self.major + 1, minor: 0, patch: 0 },
        }
    }

    pub fn tag(&self) -> String {
        format!("v{self}")
    }
}

fn invalid(text: &str) -> Error {
    Error::validation(format!("Versão inválida: \"{}\" (use X.Y.Z, ex.: 0.2.0).", text.trim()))
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// A version tag: exactly `vX.Y.Z`.
pub fn is_version_tag(tag: &str) -> bool {
    tag.starts_with('v') && Version::parse(tag).is_ok()
}

fn expected(spec: Spec) -> usize {
    match spec {
        Spec::Json(n) => n,
        Spec::Toml(_) => 1,
        Spec::Lock(names) => names.len(),
    }
}

/// Byte ranges of the version values in a file.
fn spans(text: &str, spec: Spec) -> Vec<(usize, usize)> {
    match spec {
        Spec::Json(n) => {
            let re = Regex::new(r#""version"\s*:\s*"([^"]*)""#).expect("regex");
            re.captures_iter(text).take(n).filter_map(|c| c.get(1)).map(|m| (m.start(), m.end())).collect()
        }
        Spec::Toml(section) => {
            let header = Regex::new(&format!(r"(?m)^\[{}\][ \t]*\r?$", regex::escape(section))).expect("regex");
            let Some(h) = header.find(text) else { return vec![] };
            let rest = &text[h.end()..];
            let stop = Regex::new(r"(?m)^\[").expect("regex").find(rest).map_or(rest.len(), |m| m.start());
            let key = Regex::new(r#"(?m)^version\s*=\s*"([^"]*)""#).expect("regex");
            key.captures(&rest[..stop])
                .and_then(|c| c.get(1))
                .map(|m| vec![(h.end() + m.start(), h.end() + m.end())])
                .unwrap_or_default()
        }
        Spec::Lock(names) => names
            .iter()
            .filter_map(|name| {
                let re = Regex::new(&format!(
                    r#"(?m)^\[\[package\]\]\r?\nname = "{}"\r?\nversion = "([^"]*)""#,
                    regex::escape(name)
                ))
                .expect("regex");
                re.captures(text).and_then(|c| c.get(1)).map(|m| (m.start(), m.end()))
            })
            .collect(),
    }
}

/// The versions written in each file (a missing file or entry is an error).
pub fn read_versions(repo: &Path) -> Result<Vec<(String, Vec<String>)>> {
    VERSION_FILES
        .iter()
        .map(|(path, spec)| {
            let text = std::fs::read_to_string(repo.join(path))
                .map_err(|_| Error::validation(format!("Arquivo de versão não encontrado: {path}.")))?;
            let found = spans(&text, *spec);
            if found.len() != expected(*spec) {
                return Err(Error::validation(format!("Versão não encontrada em {path}.")));
            }
            Ok((path.to_string(), found.iter().map(|&(a, b)| text[a..b].to_string()).collect()))
        })
        .collect()
}

/// The version of the app; refused when the files disagree.
pub fn current_version(repo: &Path) -> Result<Version> {
    let versions = read_versions(repo)?;
    let mut all: Vec<&String> = versions.iter().flat_map(|(_, v)| v).collect();
    all.sort();
    all.dedup();
    if all.len() != 1 {
        let detail: Vec<String> = versions.iter().map(|(p, v)| format!("{p}: {}", v.join(", "))).collect();
        return Err(Error::validation(format!("Os arquivos têm versões diferentes ({}).", detail.join("; "))));
    }
    Version::parse(all[0])
}

/// Write `version` in every version file; returns the paths.
pub fn set_version(repo: &Path, version: Version) -> Result<Vec<String>> {
    read_versions(repo)?; // every file is there before writing any
    let value = version.to_string();
    for (path, spec) in VERSION_FILES {
        let file = repo.join(path);
        let mut text = std::fs::read_to_string(&file)?;
        for (a, b) in spans(&text, spec).into_iter().rev() {
            text.replace_range(a..b, &value);
        }
        std::fs::write(&file, text)?;
    }
    Ok(VERSION_FILES.iter().map(|(p, _)| p.to_string()).collect())
}

// ---------------------------------------------------------------------------
// git
// ---------------------------------------------------------------------------

fn git_ok(repo: &Path, args: &[&str]) -> bool {
    git::git_output(repo, args, None, git::QUICK).is_ok_and(|o| o.success)
}

fn git_network(repo: &Path, args: &[&str]) -> Result<String> {
    let out = git::git_output(repo, args, None, NETWORK)?;
    if !out.success {
        return Err(Error::validation(format!("git {}: {}", args.join(" "), git::first_lines(&out.stderr, &out.stdout))));
    }
    Ok(out.stdout)
}

/// The highest `vX.Y.Z` tag of the repository.
pub fn last_tag(repo: &Path) -> Result<Option<String>> {
    let out = git::git(repo, &["tag", "-l", "v*"])?;
    Ok(out
        .lines()
        .map(str::trim)
        .filter(|t| is_version_tag(t))
        .max_by_key(|t| Version::parse(t).ok())
        .map(String::from))
}

/// The tag exists here or (with `remote`) in `origin`.
pub fn tag_exists(repo: &Path, tag: &str, remote: bool) -> Result<bool> {
    let reference = format!("refs/tags/{tag}");
    if git_ok(repo, &["rev-parse", "-q", "--verify", &reference]) {
        return Ok(true);
    }
    Ok(remote && !git_network(repo, &["ls-remote", "--tags", REMOTE, &reference])?.trim().is_empty())
}

/// What the "Gerar nova versão" dialog shows (`problems` = what blocks a new version).
#[derive(Debug, Clone, Serialize)]
pub struct ReleasePlan {
    pub repo: String,
    pub current: String,
    pub last_tag: Option<String>,
    /// Since the last tag, newest first.
    pub commits: Vec<CommitInfo>,
    pub truncated: bool,
    pub branch: String,
    pub dirty: usize,
    pub ahead: usize,
    pub behind: usize,
    pub problems: Vec<String>,
    /// Next version by kind.
    pub patch: String,
    pub minor: String,
    pub major: String,
    /// Web page of the repository (GitHub), for the links of the result.
    pub web_url: Option<String>,
    /// The dialog may go back to `main` and pull (`can_go_to_main`, GIANO-33).
    pub can_go_to_main: bool,
}

/// The state of the repository for a new version (`fetch` = `git fetch origin --tags` first).
pub fn plan(repo: &Path, fetch: bool) -> Result<ReleasePlan> {
    if fetch {
        git_network(repo, &["fetch", REMOTE, "--tags"])?;
    }
    let current = current_version(repo)?;
    let info = git::info(repo)?.ok_or_else(|| Error::validation(format!("{} não é um repositório git.", repo.display())))?;
    let (ahead, behind) = git::git(repo, &["rev-list", "--left-right", "--count", &format!("HEAD...{REMOTE}/{BRANCH}")])
        .ok()
        .and_then(|s| {
            let mut it = s.split_whitespace().map(|n| n.parse::<usize>().ok());
            Some((it.next()??, it.next()??))
        })
        .unwrap_or((0, 0));
    let last = last_tag(repo)?;
    let (commits, truncated) = git::log(repo, last.as_deref(), "HEAD", LOG_LIMIT)?;
    let mut problems = Vec::new();
    if info.branch != BRANCH {
        problems.push(format!("A branch atual é {}: a versão é gerada na {BRANCH}.", info.branch));
    }
    if info.dirty > 0 {
        problems.push(format!("Há {} arquivo(s) com alterações não commitadas.", info.dirty));
    }
    if behind > 0 {
        problems.push(format!("A {BRANCH} está {behind} commit(s) atrás de {REMOTE}/{BRANCH}: faça o pull antes."));
    }
    if ahead > 0 {
        problems.push(format!("A {BRANCH} tem {ahead} commit(s) que não estão em {REMOTE}/{BRANCH}: faça o push antes."));
    }
    let mut plan = ReleasePlan {
        repo: info.root,
        current: current.to_string(),
        last_tag: last,
        commits,
        truncated,
        branch: info.branch,
        dirty: info.dirty,
        ahead,
        behind,
        problems,
        patch: current.bump(Bump::Patch).to_string(),
        minor: current.bump(Bump::Minor).to_string(),
        major: current.bump(Bump::Major).to_string(),
        web_url: info.remote.as_deref().and_then(git::web_url),
        can_go_to_main: false,
    };
    plan.can_go_to_main = can_go_to_main(&plan);
    Ok(plan)
}

#[derive(Debug, Clone, Serialize)]
pub struct ReleaseResult {
    pub version: String,
    pub tag: String,
    /// Short commit "Versão X.Y.Z".
    pub commit: String,
    /// Its full SHA (the workflow run is found by it, `ci_run`).
    pub sha: String,
    /// The release page (exists once the workflow ends) and the workflow runs.
    pub release_url: Option<String>,
    pub actions_url: Option<String>,
}

/// Commit "Versão X.Y.Z", tag `vX.Y.Z` and push both (atomic). Checks everything first
/// (nothing is done on a problem); a failed push undoes the local commit and tag.
pub fn release(repo: &Path, version: &str, progress: &mut dyn FnMut(&str)) -> Result<ReleaseResult> {
    let version = Version::parse(version)?;
    progress("Conferindo o repositório…");
    let plan = plan(repo, true)?;
    if !plan.problems.is_empty() {
        return Err(Error::validation(plan.problems.join("\n")));
    }
    let current = Version::parse(&plan.current)?;
    if version <= current {
        return Err(Error::validation(format!("A versão nova ({version}) tem de ser maior que a atual ({current}).")));
    }
    let tag = version.tag();
    if tag_exists(repo, &tag, true)? {
        return Err(Error::validation(format!("A tag {tag} já existe.")));
    }
    let head = git::head(repo)?;
    progress(&format!("Atualizando a versão para {version}…"));
    let files = set_version(repo, version)?;
    let message = format!("Versão {version}");
    let annotation = format!("Giano {version}");
    let mut steps = || -> Result<()> {
        let mut add = vec!["add", "--"];
        add.extend(files.iter().map(String::as_str));
        git::git(repo, &add)?;
        git::git(repo, &["commit", "-m", &message])?;
        git::git(repo, &["tag", "-a", &tag, "-m", &annotation])?;
        progress(&format!("Enviando a {BRANCH} e a tag {tag}…"));
        git_network(repo, &["push", "--atomic", REMOTE, BRANCH, &tag])?;
        Ok(())
    };
    if let Err(e) = steps() {
        git_ok(repo, &["tag", "-d", &tag]);
        git_ok(repo, &["reset", "--hard", &head]);
        return Err(Error::validation(format!(
            "A versão não foi gerada (o commit e a tag locais foram desfeitos):\n{e}"
        )));
    }
    let commit = git::git(repo, &["rev-parse", "--short=7", "HEAD"])?.trim().to_string();
    let sha = git::head(repo)?;
    Ok(ReleaseResult {
        sha,
        version: version.to_string(),
        release_url: plan.web_url.as_ref().map(|u| format!("{u}/releases/tag/{tag}")),
        actions_url: plan.web_url.as_ref().map(|u| format!("{u}/actions/workflows/release.yml")),
        tag,
        commit,
    })
}

/// `git pull --ff-only` of the repository.
pub fn pull(repo: &Path) -> Result<String> {
    git::pull(repo, None)
}

/// The plan says the dialog can go back to `main` and pull (GIANO-33): on another branch or
/// behind `origin/main`, with no local changes (a dirty tree is never touched).
pub fn can_go_to_main(plan: &ReleasePlan) -> bool {
    plan.dirty == 0 && (plan.branch != BRANCH || plan.behind > 0)
}

/// `git checkout main` + `git pull --ff-only` (GIANO-33), then the plan again (the version
/// files may have changed). Refused with local changes: they would go along to `main` or
/// block the checkout.
pub fn to_main(repo: &Path) -> Result<ReleasePlan> {
    let info = git::info(repo)?.ok_or_else(|| Error::validation(format!("{} não é um repositório git.", repo.display())))?;
    if info.dirty > 0 {
        return Err(Error::validation(format!(
            "Há {} arquivo(s) com alterações não commitadas: faça o commit (ou descarte-as) antes de voltar para a {BRANCH}.",
            info.dirty
        )));
    }
    if info.branch != BRANCH {
        git::git(repo, &["checkout", BRANCH])
            .map_err(|e| Error::validation(format!("Não foi possível voltar para a {BRANCH}: {e}")))?;
    }
    pull(repo)?;
    plan(repo, true)
}

// ---------------------------------------------------------------------------
// The release workflow (GIANO-31)
// ---------------------------------------------------------------------------

/// The workflow file of the release (`.github/workflows/release.yml`).
pub const WORKFLOW: &str = "release.yml";
const GH_TIMEOUT: Duration = Duration::from_secs(60);
/// Lines (and characters) of the failed steps' log kept for the chat that fixes it.
const LOG_LINES: usize = 150;
const LOG_CHARS: usize = 12_000;

/// The release workflow run of a version commit, read with the `gh` of the computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CiRun {
    pub id: u64,
    /// `queued`, `in_progress`, `completed`... (GitHub's words).
    pub status: String,
    /// When completed: `success`, `failure`, `cancelled`...
    pub conclusion: Option<String>,
    pub url: String,
    /// "job › step" of what failed (a run that did not succeed).
    pub failed: Vec<String>,
    /// The end of the failed steps' log (a run that did not succeed).
    pub log: Option<String>,
}

impl CiRun {
    pub fn completed(&self) -> bool {
        self.status == "completed"
    }

    pub fn succeeded(&self) -> bool {
        self.completed() && self.conclusion.as_deref() == Some("success")
    }
}

#[derive(Deserialize)]
struct RunListEntry {
    #[serde(rename = "databaseId")]
    id: u64,
    status: String,
    #[serde(default)]
    conclusion: Option<String>,
    url: String,
}

/// `gh run list --json databaseId,status,conclusion,url` → the newest run (None: not created yet).
pub fn parse_run_list(json: &str) -> Result<Option<CiRun>> {
    let runs: Vec<RunListEntry> =
        serde_json::from_str(json.trim()).map_err(|e| Error::validation(format!("Resposta inesperada do gh: {e}")))?;
    Ok(runs.into_iter().next().map(|r| CiRun {
        id: r.id,
        status: r.status,
        conclusion: r.conclusion.filter(|c| !c.trim().is_empty()),
        url: r.url,
        failed: vec![],
        log: None,
    }))
}

#[derive(Deserialize)]
struct RunJobs {
    #[serde(default)]
    jobs: Vec<RunJob>,
}

#[derive(Deserialize)]
struct RunJob {
    name: String,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    steps: Vec<RunStep>,
}

#[derive(Deserialize)]
struct RunStep {
    name: String,
    #[serde(default)]
    conclusion: Option<String>,
}

fn failed_conclusion(c: &Option<String>) -> bool {
    matches!(c.as_deref(), Some("failure" | "timed_out" | "cancelled" | "startup_failure"))
}

/// `gh run view --json jobs` → "job › step" of each failed step (the job alone when no step failed).
pub fn parse_failed_jobs(json: &str) -> Result<Vec<String>> {
    let run: RunJobs =
        serde_json::from_str(json.trim()).map_err(|e| Error::validation(format!("Resposta inesperada do gh: {e}")))?;
    let mut out = Vec::new();
    for job in run.jobs.iter().filter(|j| failed_conclusion(&j.conclusion)) {
        let steps: Vec<String> =
            job.steps.iter().filter(|s| failed_conclusion(&s.conclusion)).map(|s| format!("{} › {}", job.name, s.name)).collect();
        if steps.is_empty() {
            out.push(job.name.clone());
        } else {
            out.extend(steps);
        }
    }
    Ok(out)
}

/// The end of a log: the last `LOG_LINES` lines, at most `LOG_CHARS` characters.
pub fn log_tail(log: &str) -> String {
    let lines: Vec<&str> = log.lines().collect();
    let mut tail = lines[lines.len().saturating_sub(LOG_LINES)..].join("\n");
    if tail.chars().count() > LOG_CHARS {
        let skip = tail.chars().count() - LOG_CHARS;
        tail = tail.chars().skip(skip).collect();
    }
    tail
}

fn gh(repo: &Path, args: &[&str]) -> Result<String> {
    let gh = process::find_on_path("gh").ok_or_else(|| {
        Error::validation("O gh (GitHub CLI) não foi encontrado neste computador: não dá para acompanhar o workflow da release.")
    })?;
    let mut cmd = process::command(gh);
    cmd.args(args).current_dir(repo).env("GH_PROMPT_DISABLED", "1").env("NO_COLOR", "1");
    let out = process::run(cmd, None, None, GH_TIMEOUT)?;
    if !out.success {
        return Err(Error::validation(format!("gh {}: {}", args.join(" "), git::first_lines(&out.stderr, &out.stdout))));
    }
    Ok(out.stdout)
}

/// The release workflow run of the commit `sha` (None: GitHub has not created it yet). A run
/// that ended without success also brings what failed and the end of its log. No database.
pub fn ci_run(repo: &Path, sha: &str) -> Result<Option<CiRun>> {
    let list = gh(repo, &["run", "list", "--workflow", WORKFLOW, "--commit", sha, "--limit", "1", "--json", "databaseId,status,conclusion,url"])?;
    let Some(mut run) = parse_run_list(&list)? else { return Ok(None) };
    if run.completed() && !run.succeeded() {
        let id = run.id.to_string();
        // Best effort: the run's page is enough when these fail.
        run.failed = gh(repo, &["run", "view", &id, "--json", "jobs"]).and_then(|j| parse_failed_jobs(&j)).unwrap_or_default();
        run.log = gh(repo, &["run", "view", &id, "--log-failed"]).ok().map(|l| log_tail(&l)).filter(|l| !l.trim().is_empty());
    }
    Ok(Some(run))
}
