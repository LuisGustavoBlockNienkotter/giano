use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn main() {
    build_info();
    tauri_build::build()
}

/// Which build this is (`giano-desktop --versao`, Configurações, "Atualizar o Giano"):
/// `GIANO_COMMIT` (short commit, `+` with uncommitted changes) and `GIANO_BUILT_AT` (Unix
/// seconds). Recomputed when the code of the app changes.
fn build_info() {
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let mut commit = git(&["rev-parse", "--short=7", "HEAD"]).unwrap_or_default();
    if !commit.is_empty() && git(&["status", "--porcelain", "--untracked-files=no"]).is_some_and(|s| !s.is_empty()) {
        commit.push('+');
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    println!("cargo:rustc-env=GIANO_COMMIT={commit}");
    println!("cargo:rustc-env=GIANO_BUILT_AT={now}");
    for path in ["src", "../src", "../crates", "../../src/giano/migrations", "../index.html", "tauri.conf.json"] {
        println!("cargo:rerun-if-changed={path}");
    }
    if let Some(dir) = git(&["rev-parse", "--absolute-git-dir"]) {
        println!("cargo:rerun-if-changed={dir}/HEAD");
        println!("cargo:rerun-if-changed={dir}/index");
    }
}
