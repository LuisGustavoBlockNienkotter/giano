//! "Sugerir grupos" (GIANO-18.4): what goes to Claude and how its answer is read. Claude
//! itself is not run here.

mod common;

use common::*;
use giano_core::domain::ItemStatus;
use giano_core::services::group_suggest::{build_prompt, interpret};
use giano_core::services::groups::NewGroup;
use serde_json::json;

#[test]
fn plan_has_only_open_items_outside_groups() {
    let g = env();
    let p = project(&g);
    let a = g.items().create(p.id, &make("Login com SSO").tags(&["auth"]).body("Usar o Azure AD."), None).unwrap();
    let b = g.items().create(p.id, &make("Logout"), None).unwrap();
    let done = g.items().create(p.id, &make("Feito").status(ItemStatus::Done), None).unwrap();
    let archived = g.items().create(p.id, &make("Velho"), None).unwrap();
    g.items().archive(archived.item_id).unwrap();
    let grouped = g.items().create(p.id, &make("No grupo"), None).unwrap();
    g.groups().create(p.id, &NewGroup { name: "Checkout".into(), ..Default::default() }, &[grouped.item_id], false).unwrap();

    let plan = g.groups().suggest_plan(p.id).unwrap();
    let ids: Vec<i64> = plan.items.iter().map(|v| v.item_id).collect();
    assert!(ids.contains(&a.item_id) && ids.contains(&b.item_id));
    assert!(!ids.contains(&done.item_id) && !ids.contains(&archived.item_id) && !ids.contains(&grouped.item_id));
    assert_eq!(plan.groups.len(), 1);

    let prompt = build_prompt(&plan);
    assert!(prompt.contains("- MERC-1 — Login com SSO ("), "{prompt}");
    assert!(prompt.contains("#auth") && prompt.contains("Usar o Azure AD."));
    assert!(prompt.contains("- G1 Checkout"));
    assert!(!prompt.contains("Velho") && !prompt.contains("No grupo"));

    // Fewer than two items to group: refused.
    g.items().set_status(b.item_id, ItemStatus::Discarded).unwrap();
    assert!(err_msg(g.groups().suggest_plan(p.id)).contains("ao menos dois"));
}

#[test]
fn answer_is_checked_against_the_plan() {
    let g = env();
    let p = project(&g);
    let items: Vec<_> = ["A", "B", "C", "D", "E"].iter().map(|t| g.items().create(p.id, &make(t), None).unwrap()).collect();
    let plan = g.groups().suggest_plan(p.id).unwrap();
    let answer = json!({
        "resumo": "Dois temas.",
        "grupos": [
            { "nome": "  Tela   de login ", "descricao": "Entrar.", "motivo": "Mesma tela.", "itens": ["MERC-2", "1", "RH-3", "MERC-99"] },
            // MERC-2 is already in the first group: only MERC-3 is left, not a group.
            { "nome": "Sozinho", "itens": ["MERC-2", "MERC-3"] },
            { "nome": "", "itens": ["MERC-4", "MERC-5"] },
            { "nome": "Busca", "itens": ["merc-3", "MERC-4"] }
        ]
    });
    let (summary, groups) = interpret(&answer, &plan);
    assert_eq!(summary, "Dois temas.");
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].name, "Tela de login");
    assert_eq!(groups[0].item_ids, [items[1].item_id, items[0].item_id]);
    assert_eq!((groups[0].description.as_str(), groups[0].reason.as_str()), ("Entrar.", "Mesma tela."));
    assert_eq!(groups[1].name, "Busca");
    assert_eq!(groups[1].item_ids, [items[2].item_id, items[3].item_id]);
}
