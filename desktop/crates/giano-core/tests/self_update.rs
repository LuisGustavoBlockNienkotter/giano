//! Updating the desktop app from the Giano's own code (GIANO-6): the pure parts of the swap
//! and the update tools of the MCP server.

mod common;

use common::*;
use giano_core::config;
use giano_core::mcp::Server;
use giano_core::self_update::{self as su, BuildInfo, RestartRequest, Startup};
use serde_json::{json, Value};

fn build(at: i64) -> BuildInfo {
    BuildInfo { version: "0.1.0".into(), commit: "abc1234".into(), built_at: at }
}

#[test]
fn update_tools_only_in_the_giano_repository() {
    // config.json is process-wide: one test of this file uses it.
    let cfg = tempfile::tempdir().unwrap();
    std::env::set_var("GIANO_CONFIG_DIR", cfg.path());
    let e = env();
    let p = project(&e);
    let names = |s: &mut Server| -> Vec<String> {
        let reply = s.handle(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).unwrap();
        reply["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
    };

    // Another repository: no update tools, and calling them is refused.
    let repo = e.dir.path().join("repo");
    std::fs::create_dir_all(repo.join("desktop").join("src-tauri")).unwrap();
    config::set_repo_path("MERC", Some(&repo.to_string_lossy())).unwrap();
    let mut s = Server::new(&e.g, p.id, None).with_build(build(100));
    assert!(!names(&mut s).contains(&"reiniciar_giano".to_string()));
    let r = s.call("reiniciar_giano", &json!({}));
    assert_eq!(r["isError"], true);
    assert!(!su::is_giano_source(&repo));

    // The Giano's code: the tools appear (only when the app's build is known).
    std::fs::write(repo.join("desktop/src-tauri/tauri.conf.json"), r#"{"identifier": "app.giano.desktop"}"#).unwrap();
    assert!(su::is_giano_source(&repo));
    let all = names(&mut s);
    assert!(all.contains(&"preparar_build_giano".to_string()) && all.contains(&"reiniciar_giano".to_string()), "{all:?}");
    let mut without = Server::new(&e.g, p.id, None);
    assert!(!names(&mut without).contains(&"reiniciar_giano".to_string()));
    let init = s.handle(&json!({"jsonrpc": "2.0", "id": 2, "method": "initialize", "params": {}})).unwrap();
    assert!(init["result"]["instructions"].as_str().unwrap().contains("preparar_build_giano"));

    let r = s.call("preparar_build_giano", &json!({}));
    assert_eq!(r["isError"], false);
    let body: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body["comando"], su::BUILD_COMMAND);
    assert!(body["executavel"].as_str().unwrap().ends_with(su::EXE_NAME));

    // No build yet: nothing to restart into.
    let r = s.call("reiniciar_giano", &json!({"mensagem_ao_voltar": "oi"}));
    assert_eq!(r["isError"], true);
    assert!(r["content"][0]["text"].as_str().unwrap().contains("Não há build novo"));
    config::set_repo_path("MERC", None).unwrap();
}

#[test]
fn restart_request_round_trip() {
    let req = RestartRequest { build: build(1_800_000_000), message: Some("Confira".into()) };
    let text = serde_json::to_string_pretty(&json!({"mensagem": "ok", "reinicio_giano": req.to_json()})).unwrap();
    assert_eq!(RestartRequest::from_result(&text), Some(req));
    assert_eq!(RestartRequest::from_result(r#"{"mensagem": "ok"}"#), None);
    assert_eq!(RestartRequest::from_result("texto"), None);
    let b = build(5);
    assert_eq!(BuildInfo::from_json(&serde_json::from_str(&b.to_json()).unwrap()), Some(b.clone()));
    assert!(b.label().starts_with("0.1.0 · abc1234 · "));
}

#[test]
fn startup_arguments_round_trip() {
    let s = Startup {
        wait_pid: Some(42),
        project_id: Some(3),
        chat_id: Some(7),
        mode: Some("acceptEdits".into()),
        message: Some("Olá, \"mundo\" com espaços".into()),
        updated: true,
        cli_updated: false,
        cli_error: Some("O uv não foi encontrado no PATH.".into()),
    };
    let mut args = vec!["giano-desktop.exe".to_string()];
    args.extend(s.to_args());
    assert_eq!(Startup::parse(&args), s);
    assert_eq!(Startup::parse(&["x".to_string()]), Startup::default());
    let ok = Startup { updated: true, cli_updated: true, ..Startup::default() };
    assert_eq!(Startup::parse(&ok.to_args()), ok);
}

#[test]
fn the_cli_is_updated_only_when_uv_tool_installed_it() {
    let list = "giano v0.3.0
- giano.exe
ruff v0.6.0
- ruff.exe
";
    assert!(su::lists_giano(list));
    assert!(!su::lists_giano("ruff v0.6.0
- ruff.exe
- giano.exe
"));
    assert!(!su::lists_giano("No tools installed"));
    let cmd = su::cli_install_command(std::path::Path::new("C:/dev/giano"));
    assert_eq!(cmd, "uv tool install \"C:/dev/giano\" --python 3.12 --reinstall");
}

#[test]
fn install_moves_the_old_executable_aside_and_can_undo() {
    let dir = tempfile::tempdir().unwrap();
    let new = dir.path().join("build").join(su::EXE_NAME);
    std::fs::create_dir_all(new.parent().unwrap()).unwrap();
    std::fs::write(&new, "novo").unwrap();

    // Not installed yet.
    let dest = dir.path().join("app").join(su::EXE_NAME);
    assert_eq!(su::install(&new, &dest).unwrap(), None);
    assert_eq!(std::fs::read_to_string(&dest).unwrap(), "novo");

    // Over an existing one: the old goes aside, and undo puts it back.
    std::fs::write(&dest, "velho").unwrap();
    let old = su::install(&new, &dest).unwrap().unwrap();
    assert!(old.file_name().unwrap().to_string_lossy().starts_with("giano-desktop.old-"));
    assert_eq!(std::fs::read_to_string(&dest).unwrap(), "novo");
    assert_eq!(std::fs::read_to_string(&old).unwrap(), "velho");
    su::undo_install(&dest, Some(&old));
    assert_eq!(std::fs::read_to_string(&dest).unwrap(), "velho");
    assert!(!old.exists());

    // Leftovers are deleted on the next install.
    let old = su::install(&new, &dest).unwrap().unwrap();
    su::delete_leftovers(&dest, "old");
    assert!(!old.exists());
    assert!(dest.exists());
}

#[test]
fn build_folder_detection() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("desktop").join("target");
    std::fs::create_dir_all(target.join("release")).unwrap();
    let exe = target.join("release").join(su::EXE_NAME);
    assert!(!su::in_build_dir(&exe)); // a folder named target is not enough
    std::fs::write(target.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55").unwrap();
    assert!(su::in_build_dir(&exe));
    assert!(su::install_path(&exe).ends_with(std::path::Path::new("Programs").join("Giano").join(su::EXE_NAME)));
    let installed = dir.path().join("Giano").join(su::EXE_NAME);
    assert_eq!(su::install_path(&installed), installed);
    // Nothing to free when the output is not in use.
    assert_eq!(su::free_build_output(dir.path()).unwrap(), None);
}
