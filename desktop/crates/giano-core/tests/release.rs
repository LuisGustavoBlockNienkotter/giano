//! Versions and new releases (GIANO-19): `release.rs`, same rules as tests/test_release.py.

use std::path::{Path, PathBuf};
use std::process::Command;

use giano_core::release::{self, Bump, Version};

const FILES: [(&str, &str); 7] = [
    (
        "desktop/src-tauri/tauri.conf.json",
        "{\n  \"productName\": \"Giano\",\n  \"version\": \"0.1.0\",\n  \"identifier\": \"app.giano.desktop\",\n  \"plugins\": {\"x\": {\"version\": \"9.9.9\"}}\n}\n",
    ),
    ("desktop/package.json", "{\n  \"name\": \"giano-desktop\",\n  \"version\": \"0.1.0\"\n}\n"),
    (
        "desktop/package-lock.json",
        "{\n  \"name\": \"giano-desktop\",\n  \"version\": \"0.1.0\",\n  \"packages\": {\n    \"\": {\n      \"version\": \"0.1.0\"\n    },\n    \"node_modules/vite\": {\n      \"version\": \"6.0.0\"\n    }\n  }\n}\n",
    ),
    (
        "desktop/Cargo.toml",
        "[workspace]\nmembers = [\"a\"]\n\n[workspace.package]\nversion = \"0.1.0\"\n\n[workspace.dependencies]\nserde = { version = \"1\" }\n",
    ),
    (
        "desktop/Cargo.lock",
        "version = 4\n\n[[package]]\nname = \"giano-core\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"giano-desktop\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"vswhom\"\nversion = \"0.1.0\"\n",
    ),
    ("pyproject.toml", "[project]\nname = \"giano\"\nversion = \"0.1.0\"\n\n[tool.x]\nversion = \"5\"\n"),
    ("uv.lock", "version = 1\n\n[[package]]\nname = \"giano\"\nversion = \"0.1.0\"\n"),
];

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=Teste", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A clone of a bare `origin`, on main, with the version files at 0.1.0.
fn new_repo(root: &Path) -> PathBuf {
    let origin = root.join("origin.git");
    git(root, &["init", "--bare", "-b", "main", origin.to_str().unwrap()]);
    let work = root.join("work");
    git(root, &["clone", origin.to_str().unwrap(), work.to_str().unwrap()]);
    git(&work, &["checkout", "-B", "main"]);
    for (path, text) in FILES {
        let file = work.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    for (k, v) in [("user.name", "Teste"), ("user.email", "t@example.com"), ("commit.gpgsign", "false"), ("tag.gpgsign", "false")] {
        git(&work, &["config", k, v]);
    }
    git(&work, &["add", "."]);
    git(&work, &["commit", "-m", "Início"]);
    git(&work, &["push", "-u", "origin", "main"]);
    work
}

fn noop(_: &str) {}

#[test]
fn the_real_repository_has_one_version() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let v = release::current_version(&root).unwrap();
    assert_eq!(v.to_string(), env!("CARGO_PKG_VERSION"));
}

#[test]
fn versions_and_bumps() {
    let v = Version::parse("v0.1.9").unwrap();
    assert_eq!(v.bump(Bump::Patch).to_string(), "0.1.10");
    assert_eq!(v.bump(Bump::Minor).to_string(), "0.2.0");
    assert_eq!(v.bump(Bump::Major).to_string(), "1.0.0");
    assert!(Version::parse("1.2").is_err());
    assert!(Version::parse("1.2.x").is_err());
    assert!(Version::parse("0.10.0").unwrap() > Version::parse("0.9.9").unwrap());
    assert!(release::is_version_tag("v1.2.3"));
    assert!(!release::is_version_tag("desktop-2026-12-18-abc1234"));
}

#[test]
fn set_version_touches_only_the_app() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = new_repo(tmp.path());
    release::set_version(&repo, Version::parse("0.2.0").unwrap()).unwrap();
    assert_eq!(release::current_version(&repo).unwrap().to_string(), "0.2.0");
    let read = |p: &str| std::fs::read_to_string(repo.join(p)).unwrap();
    assert!(read("desktop/src-tauri/tauri.conf.json").contains("\"version\": \"9.9.9\""));
    assert!(read("desktop/Cargo.lock").contains("name = \"vswhom\"\nversion = \"0.1.0\""));
    assert!(read("desktop/package-lock.json").contains("\"version\": \"6.0.0\""));
    assert!(read("pyproject.toml").contains("version = \"5\""));
    assert!(read("desktop/Cargo.toml").contains("serde = { version = \"1\" }"));

    std::fs::write(repo.join("uv.lock"), FILES[6].1).unwrap();
    let err = release::current_version(&repo).unwrap_err().to_string();
    assert!(err.contains("versões diferentes"), "{err}");
}

#[test]
fn release_commits_tags_and_pushes() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = new_repo(tmp.path());
    std::fs::write(repo.join("a.txt"), "x").unwrap();
    git(&repo, &["add", "a.txt"]);
    git(&repo, &["commit", "-m", "Recurso novo"]);
    git(&repo, &["push"]);

    let plan = release::plan(&repo, true).unwrap();
    assert!(plan.problems.is_empty(), "{:?}", plan.problems);
    assert_eq!((plan.current.as_str(), plan.last_tag.as_deref(), plan.minor.as_str()), ("0.1.0", None, "0.2.0"));
    assert_eq!(plan.commits.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["Recurso novo", "Início"]);

    let r = release::release(&repo, "0.2.0", &mut noop).unwrap();
    assert_eq!((r.version.as_str(), r.tag.as_str()), ("0.2.0", "v0.2.0"));
    assert_eq!(git(&repo, &["log", "-1", "--format=%s"]), "Versão 0.2.0");
    assert!(!git(&repo, &["ls-remote", "--tags", "origin", "v0.2.0"]).is_empty());
    assert_eq!(git(&repo, &["rev-parse", "origin/main"]), git(&repo, &["rev-parse", "HEAD"]));

    let plan = release::plan(&repo, false).unwrap();
    assert_eq!(plan.last_tag.as_deref(), Some("v0.2.0"));
    assert!(plan.commits.is_empty());
    let err = release::release(&repo, "0.1.5", &mut noop).unwrap_err().to_string();
    assert!(err.contains("maior"), "{err}");
}

#[test]
fn release_is_refused_when_the_repository_is_not_ready() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = new_repo(tmp.path());
    std::fs::write(repo.join("pyproject.toml"), format!("{}# x\n", FILES[5].1)).unwrap();
    assert!(release::plan(&repo, false).unwrap().problems.iter().any(|p| p.contains("não commitadas")));
    git(&repo, &["checkout", "--", "pyproject.toml"]);

    git(&repo, &["checkout", "-b", "outra"]);
    assert!(release::plan(&repo, false).unwrap().problems.iter().any(|p| p.contains("branch atual é outra")));
    git(&repo, &["checkout", "main"]);

    std::fs::write(repo.join("b.txt"), "y").unwrap();
    git(&repo, &["add", "b.txt"]);
    git(&repo, &["commit", "-m", "Local"]);
    let err = release::release(&repo, "0.2.0", &mut noop).unwrap_err().to_string();
    assert!(err.contains("push antes"), "{err}");
    assert_eq!(release::current_version(&repo).unwrap().to_string(), "0.1.0");

    git(&repo, &["push"]);
    git(&repo, &["tag", "v0.2.0"]);
    let err = release::release(&repo, "0.2.0", &mut noop).unwrap_err().to_string();
    assert!(err.contains("já existe"), "{err}");
    assert_eq!(release::current_version(&repo).unwrap().to_string(), "0.1.0");
}

#[test]
fn failed_push_undoes_commit_and_tag() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = new_repo(tmp.path());
    let head = git(&repo, &["rev-parse", "HEAD"]);
    // A hook that refuses every push (like a protected main).
    let hook = tmp.path().join("origin.git").join("hooks").join("pre-receive");
    std::fs::write(&hook, "#!/bin/sh\necho protegida >&2\nexit 1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let err = release::release(&repo, "0.1.1", &mut noop).unwrap_err().to_string();
    assert!(err.contains("desfeitos"), "{err}");
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&repo, &["tag", "-l"]), "");
    assert_eq!(release::current_version(&repo).unwrap().to_string(), "0.1.0");
}

#[test]
fn back_to_main_and_pull_before_a_release() {
    // GIANO-33: from another branch and behind origin/main, with a clean tree.
    let tmp = tempfile::tempdir().unwrap();
    let repo = new_repo(tmp.path());
    // Someone else pushed to main (a second clone).
    let other = tmp.path().join("other");
    git(tmp.path(), &["clone", tmp.path().join("origin.git").to_str().unwrap(), other.to_str().unwrap()]);
    std::fs::write(other.join("c.txt"), "z").unwrap();
    git(&other, &["add", "c.txt"]);
    git(&other, &["commit", "-m", "De outro computador"]);
    git(&other, &["push"]);
    git(&repo, &["checkout", "-b", "giano-1-x"]);

    let plan = release::plan(&repo, true).unwrap();
    assert!(plan.problems.iter().any(|p| p.contains("branch atual é giano-1-x")));
    assert!(release::can_go_to_main(&plan));

    // Local changes: refused, nothing touched.
    std::fs::write(repo.join("pyproject.toml"), format!("{}# x\n", FILES[5].1)).unwrap();
    let plan = release::plan(&repo, false).unwrap();
    assert!(!release::can_go_to_main(&plan));
    let err = release::to_main(&repo).unwrap_err().to_string();
    assert!(err.contains("não commitadas"), "{err}");
    assert_eq!(git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]), "giano-1-x");
    git(&repo, &["checkout", "--", "pyproject.toml"]);

    let plan = release::to_main(&repo).unwrap();
    assert_eq!(plan.branch, "main");
    assert_eq!(plan.behind, 0);
    assert!(plan.problems.is_empty(), "{:?}", plan.problems);
    assert!(!release::can_go_to_main(&plan));
    assert_eq!(git(&repo, &["log", "-1", "--format=%s"]), "De outro computador");
}

#[test]
fn reads_the_release_workflow_run() {
    // GIANO-31: what `gh run list/view` answers.
    assert_eq!(release::parse_run_list("[]\n").unwrap(), None);
    let run = release::parse_run_list(
        r#"[{"conclusion":"","databaseId":51,"status":"in_progress","url":"https://github.com/o/r/actions/runs/51"}]"#,
    )
    .unwrap()
    .unwrap();
    assert_eq!((run.id, run.status.as_str(), run.conclusion.as_deref()), (51, "in_progress", None));
    assert!(!run.completed() && !run.succeeded());
    let run = release::parse_run_list(r#"[{"conclusion":"success","databaseId":52,"status":"completed","url":"u"}]"#)
        .unwrap()
        .unwrap();
    assert!(run.succeeded());
    assert!(release::parse_run_list("not json").is_err());

    let jobs = r#"{"jobs":[
        {"name":"desktop","conclusion":"failure","steps":[
            {"name":"Checkout","conclusion":"success"},
            {"name":"Build","conclusion":"failure"},
            {"name":"Upload","conclusion":"skipped"}]},
        {"name":"other","conclusion":"cancelled","steps":[]},
        {"name":"ok","conclusion":"success","steps":[]}]}"#;
    assert_eq!(release::parse_failed_jobs(jobs).unwrap(), ["desktop › Build", "other"]);

    let log: String = (1..=400).map(|i| format!("linha {i}\n")).collect();
    let tail = release::log_tail(&log);
    assert!(tail.starts_with("linha 251") && tail.ends_with("linha 400"), "{tail}");
    let long = "x".repeat(20_000);
    assert_eq!(release::log_tail(&long).chars().count(), 12_000);
}
