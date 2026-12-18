//! Groups of items (GIANO-18): not versioned, one item in one group, derived summary, round
//! trips, the MCP tools and the item's timeline.

mod common;

use common::*;
use giano_core::domain::{GroupStatus, ItemStatus, Priority, TimelineKind};
use giano_core::mcp::Server;
use giano_core::services::groups::NewGroup;
use giano_core::services::items::Archived;
use serde_json::{json, Value};

fn new(name: &str) -> NewGroup {
    NewGroup { name: name.into(), ..Default::default() }
}

fn trips(g: &giano_core::Giano, f: impl FnOnce()) -> u64 {
    let before = g.db().round_trips();
    f();
    g.db().round_trips() - before
}

#[test]
fn create_find_and_not_versioned() {
    let g = env();
    let p = project(&g);
    let a = g.items().create(p.id, &make("A"), None).unwrap();
    let rev = g.items().latest_revision(p.id).unwrap();
    let g1 = g.groups().create(p.id, &new("  Checkout   novo "), &[a.item_id], false).unwrap().group;
    let g2 = g
        .groups()
        .create(p.id, &NewGroup { color: Some("rosa".into()), description: "Objetivo\n\n".into(), ..new("Relatórios") }, &[], false)
        .unwrap()
        .group;
    assert_eq!((g1.code.as_str(), g1.name.as_str(), g1.color.as_str()), ("G1", "Checkout novo", "blue"));
    assert_eq!(g1.item_ids(), vec![a.item_id]);
    assert_eq!((g2.code.as_str(), g2.color.as_str(), g2.description.as_str()), ("G2", "pink", "Objetivo"));
    assert_eq!(g.items().latest_revision(p.id).unwrap(), rev);
    assert_eq!(g.groups().find(p.id, "g2").unwrap().id, g2.id);
    assert_eq!(g.groups().find(p.id, "CHECKOUT novo").unwrap().id, g1.id);
    assert!(g.groups().find(p.id, "G9").is_err());
    assert!(err_msg(g.groups().create(p.id, &new(" "), &[], false)).contains("obrigatório"));
    assert_eq!(g.groups().create(p.id, &new("Terceiro"), &[], false).unwrap().group.color, "emerald");
}

#[test]
fn one_item_one_group_move_order_remove_delete() {
    let g = env();
    let p = project(&g);
    let ids: Vec<i64> = ["A", "B", "C"].iter().map(|t| g.items().create(p.id, &make(t), None).unwrap().item_id).collect();
    let g1 = g.groups().create(p.id, &new("Um"), &ids, false).unwrap().group;
    let g2 = g.groups().create(p.id, &new("Dois"), &[], false).unwrap().group;
    assert!(err_msg(g.groups().add(g2.id, &[ids[1]], false)).contains("já está no grupo G1"));
    let r = g.groups().add(g2.id, &[ids[1]], true).unwrap();
    assert_eq!(r.moved.len(), 1);
    assert_eq!(r.moved[0].from_code, "G1");
    assert_eq!(r.left[0].item_ids(), vec![ids[0], ids[2]]);
    assert_eq!(r.group.item_ids(), vec![ids[1]]);
    assert_eq!(g.groups().require(g1.id).unwrap().item_ids(), vec![ids[0], ids[2]]);
    assert_eq!(g.groups().add(g2.id, &[ids[1]], false).unwrap().already.len(), 1);

    let reordered = g.groups().reorder(g1.id, &[ids[2], ids[0]]).unwrap();
    assert_eq!(reordered.item_ids(), vec![ids[2], ids[0]]);
    assert_eq!(g.groups().require(g1.id).unwrap().item_ids(), vec![ids[2], ids[0]]);
    assert!(g.groups().reorder(g1.id, &[ids[2]]).is_err());

    assert_eq!(g.groups().remove(&[ids[0], ids[1]]).unwrap(), vec![g1.id, g2.id]);
    assert!(g.groups().group_of(ids[0]).unwrap().is_none());
    g.groups().delete(g1.id).unwrap();
    assert_eq!(g.groups().list(p.id).unwrap().len(), 1);
    assert_eq!(g.items().list_items(p.id, None, Archived::Any).unwrap().len(), 3);
}

#[test]
fn refuses_archived_items_other_projects_and_archived_projects() {
    let g = env();
    let p = project(&g);
    let a = g.items().create(p.id, &make("A"), None).unwrap();
    g.items().archive(a.item_id).unwrap();
    let grp = g.groups().create(p.id, &new("G"), &[], false).unwrap().group;
    assert!(err_msg(g.groups().add(grp.id, &[a.item_id], false)).contains("arquivado"));
    let other = g.projects().create("RH", "RH", "").unwrap();
    let b = g.items().create(other.id, &make("B"), None).unwrap();
    assert!(err_msg(g.groups().add(grp.id, &[b.item_id], false)).contains("não é do projeto"));
    g.projects().update(p.id, "MERC", "Mercurius", "", false).unwrap();
    assert!(err_msg(g.groups().create(p.id, &new("Outro"), &[], false)).contains("somente leitura"));
}

#[test]
fn summary_auto_values_and_status() {
    let g = env();
    let p = project(&g);
    let items = g.items();
    let a = items.create(p.id, &make("A").difficulty(2).priority(Priority::Low), None).unwrap();
    let b = items.create(p.id, &make("B").difficulty(4).priority(Priority::High), None).unwrap();
    let c = items.create(p.id, &make("C").difficulty(5).priority(Priority::Critical), None).unwrap();
    let ids = [a.item_id, b.item_id, c.item_id];
    let grp = g.groups().create(p.id, &new("G"), &ids, false).unwrap().group;
    items.archive(c.item_id).unwrap();
    let summary = |grp: &giano_core::domain::ItemGroup| {
        g.groups().summary(grp, &items.list_items(p.id, None, Archived::Any).unwrap())
    };
    let s = summary(&grp);
    assert_eq!((s.difficulty, s.difficulty_auto, s.priority, s.priority_auto), (Some(4), true, Some(Priority::High), true));
    assert_eq!((s.status, s.done, s.total), (GroupStatus::Open, 0, 2));
    let mut data = grp.data();
    data.difficulty = Some(1);
    data.priority = Some(Priority::Low);
    let grp = g.groups().update(grp.id, &data).unwrap();
    let s = summary(&grp);
    assert_eq!((s.difficulty, s.difficulty_auto, s.priority, s.priority_auto), (Some(1), false, Some(Priority::Low), false));
    items.set_status(a.item_id, ItemStatus::InProgress).unwrap();
    assert_eq!(summary(&grp).status, GroupStatus::InProgress);
    items.set_status_many(&ids[..2], ItemStatus::Developed, None).unwrap();
    assert_eq!(summary(&grp).status, GroupStatus::Developed);
    items.set_status(a.item_id, ItemStatus::Done).unwrap();
    items.set_status(b.item_id, ItemStatus::Discarded).unwrap();
    let s = summary(&grp);
    assert_eq!((s.status, s.done, s.total), (GroupStatus::Done, 1, 1));
}

#[test]
fn round_trips_do_not_grow_with_the_items() {
    let g = env();
    let p = project(&g);
    let ids: Vec<i64> = (0..10).map(|i| g.items().create(p.id, &make(&format!("Item {i}")), None).unwrap().item_id).collect();
    let grp = g.groups().create(p.id, &new("G"), &[], false).unwrap().group;
    let other = g.groups().create(p.id, &new("H"), &[], false).unwrap().group;
    // group (with members), project, items, memberships + last position, COMMIT (the insert rides along)
    assert_eq!(trips(&g, || drop(g.groups().add(grp.id, &ids[..2], false).unwrap())), 5);
    assert_eq!(trips(&g, || drop(g.groups().add(grp.id, &ids[2..], false).unwrap())), 5);
    // + the groups the items come from
    assert_eq!(trips(&g, || drop(g.groups().add(other.id, &ids, true).unwrap())), 6);
    // Loading the project's groups with their members: one query.
    assert_eq!(trips(&g, || drop(g.groups().list(p.id).unwrap())), 1);
    // group, project, COMMIT
    assert_eq!(trips(&g, || drop(g.groups().reorder(other.id, &ids.iter().rev().copied().collect::<Vec<_>>()).unwrap())), 3);
    // items, project, memberships, COMMIT
    assert_eq!(trips(&g, || drop(g.groups().remove(&ids).unwrap())), 4);
}

#[test]
fn timeline_shows_when_the_item_joined() {
    let g = env();
    let p = project(&g);
    let a = g.items().create(p.id, &make("A"), None).unwrap();
    g.items().set_status(a.item_id, ItemStatus::Approved).unwrap();
    g.groups().create(p.id, &new("Checkout"), &[a.item_id], false).unwrap();
    let t = g.items().timeline(a.item_id).unwrap();
    assert_eq!(t.len(), 3);
    assert_eq!(t[2].kind, TimelineKind::Group);
    assert_eq!(t[2].events, ["Entrou no grupo G1 · Checkout"]);
    assert_eq!(t[2].revision, None);
}

fn call(server: &mut Server, name: &str, args: Value) -> (String, bool) {
    let r = server.call(name, &args);
    (r["content"][0]["text"].as_str().unwrap_or("").to_string(), r["isError"].as_bool().unwrap_or(false))
}

#[test]
fn mcp_tools() {
    let e = env();
    let p = project(&e);
    let a = e.items().create(p.id, &make("A").difficulty(2), None).unwrap();
    e.items().create(p.id, &make("B").difficulty(4), None).unwrap();
    let rev = e.items().latest_revision(p.id).unwrap();
    let mut server = Server::new(&e.g, p.id, None);
    let (out, err) = call(&mut server, "criar_grupo", json!({"nome": "Checkout", "cor": "verde", "codigos": ["MERC-1"]}));
    assert!(!err, "{out}");
    assert!(out.contains("Grupo G1 criado: Checkout."), "{out}");
    assert!(!out.contains("revisao"), "{out}"); // not versioned
    let (out, err) = call(&mut server, "adicionar_ao_grupo", json!({"grupo": "G1", "codigos": ["2"]}));
    assert!(!err && out.contains("MERC-2 → G1 Checkout"), "{out}");
    let (out, _) = call(&mut server, "listar_grupos", json!({}));
    assert!(out.contains("G1 · Checkout · verde · Aberto · 0/2 concluídos · prioridade Média (auto) · dif. 4/5 (auto) · itens: MERC-1, MERC-2"), "{out}");
    let (out, _) = call(&mut server, "listar_itens", json!({}));
    assert!(out.contains("· grupo G1 Checkout"), "{out}");
    let (out, _) = call(&mut server, "ver_item", json!({"codigo": "MERC-1"}));
    assert!(out.contains("Grupo: G1 Checkout"), "{out}");
    call(&mut server, "criar_grupo", json!({"nome": "Outro"}));
    let (out, err) = call(&mut server, "adicionar_ao_grupo", json!({"grupo": 2, "codigos": ["MERC-1"]}));
    assert!(err && out.contains("já está no grupo G1"), "{out}");
    let (out, err) = call(&mut server, "adicionar_ao_grupo", json!({"grupo": "outro", "codigos": ["MERC-1"], "mover": true}));
    assert!(!err && out.contains("MERC-1 saiu de G1 Checkout"), "{out}");
    let (out, _) = call(&mut server, "remover_do_grupo", json!({"codigos": ["MERC-1", "MERC-2"]}));
    assert!(out.contains("Fora do grupo: MERC-1, MERC-2."), "{out}");
    assert!(e.groups().group_of(a.item_id).unwrap().is_none());
    assert_eq!(e.items().latest_revision(p.id).unwrap(), rev);
    assert!(e.items().get_open_revision(p.id).unwrap().is_none());
}
