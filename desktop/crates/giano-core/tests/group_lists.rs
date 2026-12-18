//! Groups (3/4, GIANO-18.3): archiving groups, search by group name and export by group.
//! (The automatic archiving of groups is in `auto_archive.rs`.)

mod common;

use common::*;
use giano_core::domain::group_search_snippet;
use giano_core::services::exports::ClaudeOptions;
use giano_core::services::groups::NewGroup;
use giano_core::services::search::SearchHit;

fn new(name: &str) -> NewGroup {
    NewGroup { name: name.into(), ..Default::default() }
}

#[test]
fn archive_and_restore_a_group() {
    let g = env();
    let p = project(&g);
    let a = g.items().create(p.id, &make("A"), None).unwrap();
    let b = g.items().create(p.id, &make("B"), None).unwrap();
    let group = g.groups().create(p.id, &new("Checkout"), &[a.item_id], false).unwrap().group;
    let rev = g.items().latest_revision(p.id).unwrap();

    assert!(g.groups().set_archived(group.id, true).unwrap().archived);
    let stored = g.groups().require(group.id).unwrap();
    assert!(stored.archived);
    assert_eq!(stored.item_ids(), vec![a.item_id]);
    assert_eq!(g.items().latest_revision(p.id).unwrap(), rev);
    assert!(err_msg(g.groups().add(group.id, &[b.item_id], false)).contains("arquivado"));
    // Its color is free again.
    assert_eq!(g.groups().create(p.id, &new("Outro"), &[], false).unwrap().group.color, group.color);

    assert!(!g.groups().set_archived(group.id, false).unwrap().archived);
    assert_eq!(g.groups().add(group.id, &[b.item_id], false).unwrap().added.len(), 1);
}

#[test]
fn search_snippet_rules() {
    assert_eq!(group_search_snippet(1, "Feature Grupos", "grup").as_deref(), Some("Grupo G1 · Feature [Grupos]"));
    assert_eq!(
        group_search_snippet(1, "Checkout rápido", "RAPIDO check").as_deref(),
        Some("Grupo G1 · [Checkout] [rápido]")
    );
    assert_eq!(group_search_snippet(3, "Checkout", "g3").as_deref(), Some("Grupo G3 · Checkout"));
    assert_eq!(group_search_snippet(3, "Checkout", "kout"), None);
    assert_eq!(group_search_snippet(3, "Checkout", "checkout pagamento"), None);
    assert_eq!(group_search_snippet(3, "Checkout", "  "), None);
}

#[test]
fn search_finds_items_by_group_name() {
    let g = env();
    let p = project(&g);
    let a = g.items().create(p.id, &make("Botão de pagar"), None).unwrap();
    let b = g.items().create(p.id, &make("Revisar textos"), None).unwrap();
    g.items().create(p.id, &make("Fora"), None).unwrap();
    let group = g.groups().create(p.id, &new("Checkout rápido"), &[a.item_id, b.item_id], false).unwrap().group;
    let labels = |hits: Vec<SearchHit>| hits.into_iter().map(|h| (h.label, h.snippet)).collect::<Vec<_>>();
    assert_eq!(
        labels(g.search().search("checkout", Some(p.id), 100).unwrap()),
        vec![
            ("MERC-1".to_string(), "Grupo G1 · [Checkout] rápido".to_string()),
            ("MERC-2".to_string(), "Grupo G1 · [Checkout] rápido".to_string()),
        ]
    );
    let hits = g.search().search("pagar", Some(p.id), 100).unwrap();
    assert_eq!(hits.iter().map(|h| h.label.as_str()).collect::<Vec<_>>(), ["MERC-1"]);
    g.groups().set_archived(group.id, true).unwrap();
    assert!(g.search().search("checkout", Some(p.id), 100).unwrap().is_empty());
}

#[test]
fn claude_export_and_html_keys_of_a_group() {
    let g = env();
    let p = project(&g);
    let a = g.items().create(p.id, &make("Primeiro"), None).unwrap();
    let b = g.items().create(p.id, &make("Segundo"), None).unwrap();
    g.items().create(p.id, &make("Fora do grupo"), None).unwrap();
    let new_group = NewGroup { description: "# Objetivo\n\nPagar rápido.".into(), ..new("Checkout") };
    let group = g.groups().create(p.id, &new_group, &[b.item_id, a.item_id], false).unwrap().group;
    let out = g.dir.path().join("out").join("");
    let r = g
        .exports()
        .export_claude("MERC", &ClaudeOptions { group_id: Some(group.id), output: Some(out), ..Default::default() })
        .unwrap();
    assert!(r.path.file_name().unwrap().to_string_lossy().starts_with("giano_MERC_G1_claude_"));
    let md = r.content;
    assert!(md.contains("## 2. Grupo G1 — Checkout (Rev."));
    assert!(md.contains("### Objetivo"));
    assert!(!md.contains("Fora do grupo"));
    assert!(md.find("MERC-2 — Segundo").unwrap() < md.find("MERC-1 — Primeiro").unwrap());
    assert!(md.contains("grupo G1 · 2 itens"));

    assert_eq!(g.exports().group_keys(group.id).unwrap(), vec![(2, 0), (1, 0)]);
    let empty = g.groups().create(p.id, &new("Vazio"), &[], false).unwrap().group;
    assert!(err_msg(g.exports().group_keys(empty.id)).contains("não tem itens"));
}
