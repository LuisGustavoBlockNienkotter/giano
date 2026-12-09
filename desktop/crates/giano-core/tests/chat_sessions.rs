//! Linking existing Claude Code sessions to a project (chat, etapa 2). Session files live in
//! a temporary `CLAUDE_CONFIG_DIR` (this test binary is the only one that sets it).

mod common;

use std::fs;
use std::path::Path;

use common::*;
use giano_core::claude_session::{find_session, is_inside, list_sessions, project_folder_name};

const A: &str = "11111111-1111-4111-8111-111111111111";
const B: &str = "22222222-2222-4222-8222-222222222222";
const C: &str = "33333333-3333-4333-8333-333333333333";
const D: &str = "44444444-4444-4444-8444-444444444444";

fn user(cwd: &str, text: &str) -> String {
    serde_json::json!({"type": "user", "cwd": cwd, "message": {"role": "user", "content": text}}).to_string()
}

fn write(projects: &Path, cwd: &str, id: &str, lines: &[String]) {
    let dir = projects.join(project_folder_name(cwd));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{id}.jsonl")), lines.join("\n") + "\n").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20)); // distinct modification times
}

#[test]
fn existing_sessions_are_listed_and_linked() {
    let tmp = tempfile::tempdir().unwrap();
    std::env::set_var("CLAUDE_CONFIG_DIR", tmp.path());
    let projects = tmp.path().join("projects");
    let repo = tmp.path().join("repo");
    let repo_s = repo.to_string_lossy().to_string();
    let worktree = repo.join(".claude").join("worktrees").join("x").to_string_lossy().to_string();
    let other = tmp.path().join("repo-other").to_string_lossy().to_string();

    write(&projects, &repo_s, A, &[
        r#"{"type":"queue-operation","operation":"enqueue"}"#.to_string(),
        user(&repo_s, "<command-name>/model</command-name>"),
        serde_json::json!({"type": "user", "cwd": repo_s, "isMeta": true, "message": {"role": "user", "content": "lembrete"}}).to_string(),
        user(&repo_s, "Criar o item   de login\ncom SSO"),
        r#"{"type":"custom-title","customTitle":"Login SSO"}"#.to_string(),
        "não é json".to_string(),
        r#"{"type":"custom-title","customTitle":"Login SSO (renomeado)"}"#.to_string(),
    ]);
    write(&projects, &worktree, B, &[user(&worktree, "Ajuste no worktree")]);
    write(&projects, &other, C, &[user(&other, "Outro repositório")]);
    write(&projects, &repo_s, D, &[r#"{"type":"custom-title","customTitle":"Vazia"}"#.to_string()]);
    write(&projects, &repo_s, "not-a-uuid", &[user(&repo_s, "x")]);

    // The repository and its worktrees; most recent first; empty sessions are left out.
    let found = list_sessions(Some(&repo), 50);
    let ids: Vec<&str> = found.iter().map(|s| s.session_id.as_str()).collect();
    assert_eq!(ids, [B, A]);
    let a = &found[1];
    assert_eq!(a.title, "Login SSO (renomeado)");
    assert_eq!(a.first_message, "Criar o item de login com SSO");
    assert_eq!(a.cwd, repo_s);
    assert_eq!(found[0].title, "Ajuste no worktree");
    assert_eq!(list_sessions(None, 50).len(), 3);
    assert_eq!(list_sessions(None, 1).len(), 1);
    assert_eq!(find_session(C).unwrap().cwd, other);
    assert!(find_session(D).is_none());
    assert!(is_inside(&worktree, &repo_s) && !is_inside(&other, &repo_s));

    // Link: one project per session, all or nothing.
    let e = env();
    let p = project(&e);
    let q = e.g.projects().create("RH", "Portal de RH", "").unwrap();
    let choices = e.g.chats().choices(list_sessions(None, 50)).unwrap();
    assert!(choices.iter().all(|c| c.linked_to.is_none()));

    let chats = e.g.chats().link(p.id, std::slice::from_ref(a)).unwrap();
    assert_eq!(chats[0].title, "Login SSO (renomeado)");
    assert_eq!(chats[0].last_activity_at, a.last_activity_at);
    assert!(chats[0].local && chats[0].cwd == repo_s);

    let other_session = find_session(C).unwrap();
    let err = e.g.chats().link(q.id, &[other_session.clone(), a.clone()]).unwrap_err();
    assert!(err.to_string().contains("já está no projeto MERC"), "{err}");
    assert!(e.g.chats().list(q.id).unwrap().is_empty()); // nothing linked
    assert!(e.g.chats().link(p.id, std::slice::from_ref(a)).unwrap_err().to_string().contains("já está neste projeto"));
    assert!(e.g.chats().link(p.id, &[]).is_err());

    let choices = e.g.chats().choices(list_sessions(None, 50)).unwrap();
    let linked: Vec<_> = choices.iter().filter_map(|c| c.linked_to.as_deref()).collect();
    assert_eq!(linked, ["MERC"]);
}
