//! Pull requests and chats of a group (GIANO-18.2): one PR for the whole group, shown by its
//! items (summary, timeline, GitHub check), linked through the MCP; the group's chat.

mod common;

use common::*;
use giano_core::domain::{pr_summary, ItemStatus, PrState, TimelineKind};
use giano_core::github::PrStatus;
use giano_core::mcp::Server;
use giano_core::services::groups::NewGroup;
use serde_json::{json, Value};

const PR: &str = "https://github.com/acme/loja/pull/40";
const OWN: &str = "https://github.com/acme/loja/pull/41";

fn group(g: &giano_core::Giano, p: i64, ids: &[i64]) -> giano_core::domain::ItemGroup {
    g.groups().create(p, &NewGroup { name: "Checkout".into(), ..Default::default() }, ids, false).unwrap().group
}

#[test]
fn link_moves_the_items_in_one_revision() {
    let e = env();
    let p = project(&e);
    let a = e.items().create(p.id, &make("A"), None).unwrap();
    let b = e.items().create(p.id, &make("B").status(ItemStatus::Done), None).unwrap();
    let c = e.items().create(p.id, &make("C"), None).unwrap();
    let out = e.items().create(p.id, &make("Fora"), None).unwrap();
    let grp = group(&e, p.id, &[a.item_id, b.item_id, c.item_id]);
    e.items().archive(c.item_id).unwrap();
    cut(&e, p.id);
    let rev = e.items().latest_revision(p.id).unwrap();
    let r = e.items().link_group_pr(grp.id, &format!("{PR}/files"), true).unwrap();
    assert_eq!((r.url.as_str(), r.label.as_str(), r.already), (PR, "acme/loja#40", false));
    assert_eq!(r.changed.iter().map(|v| v.code()).collect::<Vec<_>>(), ["MERC-1"]);
    assert_eq!(e.items().latest_revision(p.id).unwrap(), rev + 1);
    assert_eq!(e.items().get(out.item_id, None).unwrap().unwrap().data.status, ItemStatus::Open);
    assert!(e.items().link_group_pr(grp.id, PR, true).unwrap().already);
    assert_eq!(e.items().latest_revision(p.id).unwrap(), rev + 1);
}

#[test]
fn items_show_the_group_pr() {
    let e = env();
    let p = project(&e);
    let a = e.items().create(p.id, &make("A"), None).unwrap();
    let b = e.items().create(p.id, &make("B"), None).unwrap();
    let out = e.items().create(p.id, &make("Fora"), None).unwrap();
    let grp = group(&e, p.id, &[a.item_id, b.item_id]);
    e.items().link_pr(&[a.item_id], OWN, true).unwrap();
    e.items().link_group_pr(grp.id, PR, true).unwrap();

    let by_item = e.items().prs_by_item(p.id).unwrap();
    let urls = |id: i64| by_item[&id].iter().map(|p| (p.url.clone(), p.group_code.clone())).collect::<Vec<_>>();
    assert_eq!(urls(a.item_id), [(OWN.to_string(), None), (PR.to_string(), Some("G1".to_string()))]);
    assert_eq!(urls(b.item_id), [(PR.to_string(), Some("G1".to_string()))]);
    assert!(!by_item.contains_key(&out.item_id));
    assert_eq!(pr_summary(&by_item[&a.item_id]).unwrap().label, "PRs vinculados");
    let of = e.items().prs_of(&[b.item_id, out.item_id]).unwrap();
    assert_eq!(of.len(), 1);
    assert_eq!(e.items().prs(b.item_id).unwrap()[0].group_id, Some(grp.id));
    assert_eq!(e.items().group_prs(grp.id).unwrap().len(), 1);
    assert_eq!(e.items().group_prs_by_group(p.id).unwrap().keys().copied().collect::<Vec<_>>(), [grp.id]);
    // The project's load reads items' and groups' PRs in ONE query, an empty group included.
    let empty = e.groups().create(p.id, &NewGroup { name: "Vazio".into(), ..Default::default() }, &[], false).unwrap().group;
    e.items().link_group_pr(empty.id, OWN, true).unwrap();
    let before = e.g.db().round_trips();
    let (items_prs, groups_prs) = e.items().prs_with_groups(p.id).unwrap();
    assert_eq!(e.g.db().round_trips() - before, 1);
    assert_eq!(items_prs, e.items().prs_by_item(p.id).unwrap());
    assert_eq!(groups_prs.keys().copied().collect::<Vec<_>>(), [grp.id, empty.id]);
    assert_eq!((groups_prs[&grp.id].len(), groups_prs[&empty.id][0].url.as_str()), (1, OWN));

    // The same URL linked to the item and to its group shows once.
    e.items().link_pr(&[b.item_id], PR, true).unwrap();
    assert_eq!(e.items().prs(b.item_id).unwrap().iter().map(|p| p.group_id).collect::<Vec<_>>(), [None]);

    // Timeline.
    let t = e.items().timeline(a.item_id).unwrap();
    assert!(t.iter().any(|x| x.kind == TimelineKind::Pr && x.events == ["PR do grupo G1 vinculado: acme/loja#40"]));

    // GitHub status: checked once per URL, stored on both links.
    assert_eq!(e.items().prs_to_check(p.id).unwrap(), [OWN.to_string(), PR.to_string()]);
    let merged = PrStatus { state: PrState::Merged, merged_at: Some("2026-12-01T10:00:00Z".into()) };
    assert_eq!(e.items().store_pr_statuses(p.id, &[(PR.to_string(), merged)]).unwrap(), 1);
    assert_eq!(e.items().group_prs(grp.id).unwrap()[0].state, Some(PrState::Merged));
    assert_eq!(e.items().prs_to_check(p.id).unwrap(), [OWN.to_string()]);

    // Leaving the group: no more group PR; unlinking it from the item is refused.
    assert!(err_msg(e.items().unlink_pr(a.item_id, PR)).contains("do grupo G1"));
    e.groups().remove(&[a.item_id]).unwrap();
    assert_eq!(e.items().prs(a.item_id).unwrap().len(), 1);
    e.items().unlink_group_pr(grp.id, PR).unwrap();
    assert!(e.items().group_prs(grp.id).unwrap().is_empty());
    assert!(e.items().unlink_group_pr(grp.id, PR).is_err());
}

#[test]
fn deleting_the_group_drops_its_prs_and_unlinks_its_chats() {
    let cfg = tempfile::tempdir().unwrap();
    std::env::set_var("GIANO_CONFIG_DIR", cfg.path());
    let e = env();
    let p = project(&e);
    let a = e.items().create(p.id, &make("A"), None).unwrap();
    let grp = group(&e, p.id, &[a.item_id]);
    e.items().link_group_pr(grp.id, PR, true).unwrap();
    let cwd = e.dir.path().to_string_lossy().into_owned();
    let chat = e.chats().create(p.id, "s-g", "Checkout", &cwd, Some(grp.id)).unwrap();
    assert_eq!(chat.group_id, Some(grp.id));
    let other = e.projects().create("OUT", "Outro", "").unwrap();
    assert!(e.chats().create(other.id, "s-x", "x", &cwd, Some(grp.id)).is_err());
    e.groups().delete(grp.id).unwrap();
    assert!(e.items().prs(a.item_id).unwrap().is_empty());
    assert_eq!(e.chats().get(chat.id).unwrap().group_id, None);
}

fn call(server: &mut Server, name: &str, args: Value) -> (String, bool) {
    let r = server.call(name, &args);
    (r["content"][0]["text"].as_str().unwrap_or("").to_string(), r["isError"].as_bool().unwrap_or(false))
}

#[test]
fn mcp_links_the_pr_to_the_group() {
    let e = env();
    let p = project(&e);
    let a = e.items().create(p.id, &make("A"), None).unwrap();
    group(&e, p.id, &[a.item_id]);
    let mut server = Server::new(&e.g, p.id, None);
    let (out, err) = call(&mut server, "vincular_pr", json!({"grupo": "G1", "url": PR}));
    assert!(!err && out.contains("PR acme/loja#40 vinculado ao grupo G1 (Checkout). MERC-1 → Desenvolvido."), "{out}");
    assert!(out.contains("revisao"), "{out}");
    let (out, err) = call(&mut server, "vincular_pr", json!({"grupo": "G1", "codigos": ["MERC-1"], "url": PR}));
    assert!(err && out.contains("não os dois"), "{out}");
    let (out, _) = call(&mut server, "ver_item", json!({"codigo": "MERC-1"}));
    assert!(out.contains("PR: acme/loja#40 (do grupo G1)"), "{out}");
}
