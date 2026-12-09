//! Chats of a project (Claude Code sessions linked to it): the links in the database.

mod common;

use common::*;
use giano_core::config;

#[test]
fn chats_of_a_project() {
    // config.json and the computer name are process-wide: one test in this file.
    let cfg = tempfile::tempdir().unwrap();
    std::env::set_var("GIANO_CONFIG_DIR", cfg.path());
    std::env::set_var("GIANO_COMPUTER", "PC-1");
    let e = env();
    let p = project(&e);
    let other = e.projects().create("OUT", "Outro", "").unwrap();

    // A new chat needs the repository folder of the project on this computer.
    let err = e.chats().new_chat_plan(p.id).unwrap_err().to_string();
    assert!(err.contains("não está vinculado"), "{err}");
    let repo = e.dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    config::set_repo_path("MERC", Some(&repo.to_string_lossy())).unwrap();
    let plan = e.chats().new_chat_plan(p.id).unwrap();
    assert_eq!(plan.cwd, repo);

    let cwd = repo.to_string_lossy().into_owned();
    let a = e.chats().create(p.id, "s-a", "Criar o item de login\nmais texto", &cwd).unwrap();
    assert_eq!((a.title.as_str(), a.computer.as_str(), a.local), ("Criar o item de login", "PC-1", true));
    let b = e.chats().create(p.id, "s-b", "", &cwd).unwrap();
    assert_eq!(b.title, "Chat");
    e.chats().create(other.id, "s-c", "outro projeto", &cwd).unwrap();
    // The same session cannot be in two chats.
    assert!(e.chats().create(other.id, "s-a", "de novo", &cwd).is_err());

    // Most recent activity first; only the chats of the project.
    let ids = |list: Vec<giano_core::domain::ProjectChat>| list.iter().map(|c| c.id).collect::<Vec<_>>();
    assert_eq!(ids(e.chats().list(p.id).unwrap()), [b.id, a.id]);
    e.chats().touch(a.id).unwrap();
    assert_eq!(ids(e.chats().list(p.id).unwrap()), [a.id, b.id]);

    let renamed = e.chats().rename(a.id, "  Login   SSO ").unwrap();
    assert_eq!(renamed.title, "Login SSO");
    assert!(e.chats().rename(a.id, "   ").is_err());

    // Continued only on the computer where the session is, in a folder that exists.
    let (chat, project) = e.chats().resume_plan(a.id).unwrap();
    assert_eq!((chat.session_id.as_str(), project.code.as_str()), ("s-a", "MERC"));
    std::env::set_var("GIANO_COMPUTER", "PC-2");
    let listed = e.chats().list(p.id).unwrap();
    assert!(listed.iter().all(|c| !c.local));
    let err = e.chats().resume_plan(a.id).unwrap_err().to_string();
    assert!(err.contains("PC-1"), "{err}");
    std::env::set_var("GIANO_COMPUTER", "pc-1");
    assert!(e.chats().get(a.id).unwrap().local);
    std::fs::remove_dir_all(&repo).unwrap();
    assert!(e.chats().resume_plan(a.id).unwrap_err().to_string().contains("não existe mais"));

    // Unlinking removes the link only.
    e.chats().unlink(b.id).unwrap();
    assert_eq!(ids(e.chats().list(p.id).unwrap()), [a.id]);
    assert!(e.chats().get(b.id).is_err());
    config::set_repo_path("MERC", None).unwrap();
}
