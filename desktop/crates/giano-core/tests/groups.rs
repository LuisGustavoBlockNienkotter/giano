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
    cut(&e, p.id);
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

/// GIANO-22: managing groups through the MCP server (no revision; `recarregar` for the app).
#[test]
fn mcp_group_management() {
    let e = env();
    let p = project(&e);
    for t in ["A", "B", "C", "D"] {
        e.items().create(p.id, &make(t).difficulty(2), None).unwrap();
    }
    let rev = e.items().latest_revision(p.id).unwrap();
    let mut server = Server::new(&e.g, p.id, None);
    let json_of = |r: &Value| -> Value { serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap() };
    call(&mut server, "criar_grupo", json!({"nome": "Checkout", "cor": "verde", "codigos": ["1", "2", "3"]}));

    // ver_grupo: read only, the whole group in Markdown.
    let r = server.call("ver_grupo", &json!({"grupo": "G1"}));
    let out = r["content"][0]["text"].as_str().unwrap();
    assert!(out.starts_with("# G1 — Checkout"), "{out}");
    assert!(out.contains("Prioridade **Média** (auto)") && out.contains("Dificuldade **2/5** (auto)"), "{out}");
    assert!(out.contains("1. MERC-1 — A · Aberto\n2. MERC-2 — B · Aberto\n3. MERC-3 — C · Aberto"), "{out}");
    assert!(!out.contains("recarregar"));

    // editar_grupo: only the fields given; "auto" goes back to automatic.
    let r = server.call("editar_grupo", &json!({"grupo": "checkout", "nome": "Checkout novo", "dificuldade": 5, "prioridade": "alta"}));
    assert_eq!(r["isError"], false, "{r}");
    let b = json_of(&r);
    assert_eq!(b["mensagem"], "Grupo G1 alterado: Checkout novo.");
    assert_eq!(b["recarregar"], true);
    assert!(b.get("revisao").is_none());
    let g = e.groups().find(p.id, "G1").unwrap();
    assert_eq!((g.name.as_str(), g.color.as_str(), g.difficulty, g.priority.map(|x| x.value())), ("Checkout novo", "emerald", Some(5), Some("high")));
    let (out, _) = call(&mut server, "editar_grupo", json!({"grupo": "G1", "dificuldade": "auto", "prioridade": null}));
    assert!(out.contains("alterado"), "{out}");
    let g = e.groups().find(p.id, "G1").unwrap();
    assert_eq!((g.difficulty, g.priority), (None, None));
    let (out, _) = call(&mut server, "editar_grupo", json!({"grupo": "G1", "nome": "Checkout novo"}));
    assert!(out.contains("Nada mudou em G1"), "{out}");
    let (out, err) = call(&mut server, "editar_grupo", json!({"grupo": "G1", "dificuldade": 9}));
    assert!(err && out.contains("1 a 5"), "{out}");
    let (out, err) = call(&mut server, "editar_grupo", json!({"grupo": "G9", "nome": "x"}));
    assert!(err && out.contains("Grupo não encontrado"), "{out}");

    // reordenar_grupo: the codes given go first, the rest keep their order.
    let (out, err) = call(&mut server, "reordenar_grupo", json!({"grupo": "G1", "codigos": ["MERC-3"]}));
    assert!(!err && out.contains("Nova ordem de G1: MERC-3, MERC-1, MERC-2."), "{out}");
    let (out, _) = call(&mut server, "reordenar_grupo", json!({"grupo": "G1", "codigos": ["2", "1", "3"]}));
    assert!(out.contains("MERC-2, MERC-1, MERC-3"), "{out}");
    let (out, err) = call(&mut server, "reordenar_grupo", json!({"grupo": "G1", "codigos": ["MERC-4"]}));
    assert!(err && out.contains("MERC-4 não está no grupo G1"), "{out}");

    // adicionar_ao_grupo with posicao (1 = the start).
    let (out, err) = call(&mut server, "adicionar_ao_grupo", json!({"grupo": "G1", "codigos": ["MERC-4"], "posicao": 2}));
    assert!(!err, "{out}");
    let g = e.groups().find(p.id, "G1").unwrap();
    let codes: Vec<String> =
        g.item_ids().iter().map(|&id| e.items().get(id, None).unwrap().unwrap().code()).collect();
    assert_eq!(codes, ["MERC-2", "MERC-4", "MERC-1", "MERC-3"]);

    // arquivar_grupo / restaurar_grupo: an archived group takes no items; listar_grupos hides it.
    let (out, err) = call(&mut server, "arquivar_grupo", json!({"grupo": "G1"}));
    assert!(!err && out.contains("arquivado"), "{out}");
    assert!(e.groups().find(p.id, "G1").unwrap().archived);
    let (out, _) = call(&mut server, "listar_grupos", json!({}));
    assert_eq!(out, "Nenhum grupo.");
    let (out, _) = call(&mut server, "listar_grupos", json!({"arquivados": true}));
    assert!(out.starts_with("G1 · Checkout novo") && out.contains("arquivado"), "{out}");
    assert!(call(&mut server, "ver_grupo", json!({"grupo": "G1"})).0.contains("**Arquivado**"));
    call(&mut server, "remover_do_grupo", json!({"codigos": ["MERC-4"]}));
    let (out, err) = call(&mut server, "adicionar_ao_grupo", json!({"grupo": "G1", "codigos": ["MERC-4"]}));
    assert!(err && out.contains("arquivado"), "{out}");
    let (out, _) = call(&mut server, "arquivar_grupo", json!({"grupo": "G1"}));
    assert!(out.contains("já estava arquivado"), "{out}");
    let (out, err) = call(&mut server, "restaurar_grupo", json!({"grupo": "G1"}));
    assert!(!err && out.contains("restaurado"), "{out}");
    assert!(!e.groups().find(p.id, "G1").unwrap().archived);

    // desvincular_pr: the group's PR only through the group; an item's PR by its codes.
    let url = "https://github.com/acme/loja/pull/9";
    call(&mut server, "vincular_pr", json!({"grupo": "G1", "url": url, "manter_status": true}));
    call(&mut server, "vincular_pr", json!({"codigos": ["MERC-4"], "url": url, "manter_status": true}));
    e.items().close_revision(p.id, None).ok();
    assert!(call(&mut server, "ver_grupo", json!({"grupo": "G1"})).0.contains("## PRs do grupo\n\n- acme/loja#9"));
    let (out, err) = call(&mut server, "desvincular_pr", json!({"codigos": ["MERC-1"], "url": url}));
    assert!(err && out.contains("do grupo G1"), "{out}");
    let (out, err) = call(&mut server, "desvincular_pr", json!({"grupo": "G1", "codigos": ["MERC-1"], "url": url}));
    assert!(err && out.contains("não os dois"), "{out}");
    let r = server.call("desvincular_pr", &json!({"grupo": "G1", "url": url}));
    assert_eq!(r["isError"], false, "{r}");
    assert_eq!(json_of(&r)["recarregar"], true);
    assert!(e.items().group_prs(g.id).unwrap().is_empty());
    let (out, err) = call(&mut server, "desvincular_pr", json!({"codigos": ["MERC-4"], "url": url}));
    assert!(!err && out.contains("PR desvinculado de MERC-4"), "{out}");
    let m4 = e.items().get_by_code("MERC-4").unwrap().unwrap();
    assert!(e.items().prs(m4.item_id).unwrap().is_empty());

    // excluir_grupo: destructive (annotated); the items stay, without a group.
    let tools = server.handle(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).unwrap();
    let excluir = tools["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == "excluir_grupo").unwrap().clone();
    assert_eq!(excluir["annotations"]["destructiveHint"], true);
    assert!(excluir["description"].as_str().unwrap().contains("confirme com o usuário"));
    let (out, err) = call(&mut server, "excluir_grupo", json!({"grupo": "G1"}));
    assert!(!err && out.contains("Grupo G1 (Checkout novo) excluído. 3 itens continuam na lista"), "{out}");
    assert!(e.groups().list(p.id).unwrap().is_empty());
    assert_eq!(e.items().list_items(p.id, None, giano_core::services::items::Archived::No).unwrap().len(), 4);

    // Groups are not versioned: only the PR links above touched revisions (manter_status: none).
    assert!(e.items().get_open_revision(p.id).unwrap().is_none());
    assert!(e.items().latest_revision(p.id).unwrap() <= rev + 1);
}
