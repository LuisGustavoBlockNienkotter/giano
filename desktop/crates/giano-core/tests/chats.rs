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
    let a = e.chats().create(p.id, "s-a", "Criar o item de login\nmais texto", &cwd, None).unwrap();
    assert_eq!((a.title.as_str(), a.computer.as_str(), a.local), ("Criar o item de login", "PC-1", true));
    let b = e.chats().create(p.id, "s-b", "", &cwd, None).unwrap();
    assert_eq!(b.title, "Chat");
    e.chats().create(other.id, "s-c", "outro projeto", &cwd, None).unwrap();
    // The same session cannot be in two chats.
    assert!(e.chats().create(other.id, "s-a", "de novo", &cwd, None).is_err());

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

#[test]
fn cited_items_carry_their_current_content() {
    use giano_core::claude_session::{split_cited, with_cited};
    let e = env();
    let p = project(&e);
    let a = e.items().create(p.id, &make("Login com SSO").body("Usar o Azure AD."), None).unwrap();
    let b = e.items().create(p.id, &make("Busca"), None).unwrap();
    e.items().update(b.item_id, &giano_core::domain::ItemData { title: "Busca tolerante".into(), ..b.data.clone() }).unwrap();
    let q = e.g.projects().create("RH", "Portal de RH", "").unwrap();
    let other = e.items().create(q.id, &make("De outro projeto"), None).unwrap();

    let cited = e.g.chats().cited(p.id, &[b.item_id, a.item_id, b.item_id]).unwrap();
    assert_eq!(cited.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["MERC-2", "MERC-1"]);
    assert!(cited[0].1.starts_with("# MERC-2 — Busca tolerante"), "{}", cited[0].1);
    assert!(cited[1].1.contains("Usar o Azure AD."));
    assert!(e.g.chats().cited(p.id, &[other.item_id]).is_err());

    let msg = with_cited("Compare os dois", &cited);
    assert_eq!(split_cited(&msg).1, ["MERC-2", "MERC-1"]);
}

#[test]
fn cited_groups_bring_their_items_not_archived() {
    use giano_core::claude_session::{split_cited_groups, with_cited_groups};
    use giano_core::services::groups::NewGroup;
    let e = env();
    let p = project(&e);
    let a = e.items().create(p.id, &make("Login"), None).unwrap();
    let b = e.items().create(p.id, &make("Busca"), None).unwrap();
    let c = e.items().create(p.id, &make("Antigo"), None).unwrap();
    let d = e.items().create(p.id, &make("Avulso"), None).unwrap();
    let new = NewGroup { name: "Checkout".into(), ..Default::default() };
    let group = e.g.groups().create(p.id, &new, &[b.item_id, c.item_id, a.item_id], false).unwrap().group;
    e.items().archive(c.item_id).unwrap();

    // A (cited by hand too) goes once; C (archived) stays out.
    let (groups, items) = e.g.chats().cited_with_groups(p.id, &[d.item_id, a.item_id], &[group.id, group.id]).unwrap();
    assert_eq!(items.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["MERC-4", "MERC-1", "MERC-2"]);
    assert_eq!(groups.len(), 1);
    assert_eq!((groups[0].code.as_str(), groups[0].name.as_str()), ("G1", "Checkout"));
    assert_eq!(groups[0].items, ["MERC-2", "MERC-1"]);

    let msg = with_cited_groups("", &groups, &items);
    let (text, cited, back) = split_cited_groups(&msg);
    assert_eq!(text, "");
    assert_eq!(cited, ["MERC-4", "MERC-1", "MERC-2"]);
    assert_eq!(back, groups);

    let q = e.g.projects().create("RH", "Portal de RH", "").unwrap();
    assert!(e.g.chats().cited_with_groups(q.id, &[], &[group.id]).is_err());
}
