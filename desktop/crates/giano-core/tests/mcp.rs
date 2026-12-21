//! The Giano MCP server (chat, etapa 4): protocol, tools, one revision per answer, and the
//! tools see only the chat's project.

mod common;

use common::*;
use giano_core::domain::ItemStatus;
use giano_core::mcp::{serve, Server};
use serde_json::{json, Value};

fn text(result: &Value) -> String {
    result["content"][0]["text"].as_str().unwrap_or("").to_string()
}

fn body(result: &Value) -> Value {
    serde_json::from_str(&text(result)).unwrap_or(Value::Null)
}

#[test]
fn protocol_over_stdio() {
    let e = env();
    let p = project(&e);
    let input = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26", "capabilities": {}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "nada"}),
    ]
    .iter()
    .map(|m| m.to_string())
    .collect::<Vec<_>>()
    .join("\n")
        + "\nnão é json\n";
    let mut out = Vec::new();
    serve(&e.g, p.id, None, None, input.as_bytes(), &mut out).unwrap();
    let replies: Vec<Value> = String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(replies.len(), 4, "{replies:?}"); // the notification gets no answer
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "giano");
    assert!(replies[0]["result"]["instructions"].as_str().unwrap().contains("MERC"));
    let names: Vec<&str> = replies[1]["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "listar_itens",
            "ver_item",
            "criar_item",
            "editar_item",
            "mudar_status",
            "criar_adendo",
            "arquivar",
            "restaurar",
            "listar_grupos",
            "ver_grupo",
            "editar_grupo",
            "reordenar_grupo",
            "arquivar_grupo",
            "restaurar_grupo",
            "excluir_grupo",
            "criar_grupo",
            "adicionar_ao_grupo",
            "remover_do_grupo",
            "vincular_pr",
            "desvincular_pr"
        ]
    );
    assert_eq!(replies[2]["error"]["code"], -32601);
    assert_eq!(replies[3]["error"]["code"], -32700);
}

#[test]
fn changes_of_an_answer_go_into_one_revision() {
    let e = env();
    let p = project(&e);
    let mut s = Server::new(&e.g, p.id, None);
    let before = e.items().latest_revision(p.id).unwrap();

    let r = s.call("criar_item", &json!({"titulo": "Login com SSO", "tipo": "ajuste", "prioridade": "alta", "tags": ["sso", "#auth"], "corpo": "Azure AD"}));
    assert_eq!(r["isError"], false, "{}", text(&r));
    let b = body(&r);
    assert_eq!(b["mensagem"], "MERC-1 criado.");
    assert_eq!((b["revisao"].as_i64(), b["revisao_do_chat"].as_bool()), (Some(before + 1), Some(true)));
    let open = e.items().get_open_revision(p.id).unwrap().unwrap();
    assert_eq!((open.number, open.summary.as_str()), (before + 1, "Chat"));

    let r = s.call("criar_item", &json!({"titulo": "Busca"}));
    assert_eq!(body(&r)["revisao"].as_i64(), Some(before + 1));
    let r = s.call("mudar_status", &json!({"codigos": ["MERC-1", "2"], "status": "em-desenvolvimento"}));
    assert_eq!(body(&r)["mensagem"], "MERC-1, MERC-2 → Em desenvolvimento.");
    assert_eq!(body(&r)["revisao_do_chat"], true);

    // The app closes it when the answer ends: one revision with the net changes.
    let closed = e.g.chats().close_chat_revision(p.id, before + 1).unwrap().unwrap();
    assert!(!closed.is_open);
    assert!(e.items().get_open_revision(p.id).unwrap().is_none());
    assert_eq!(e.items().latest_revision(p.id).unwrap(), before + 1);
    assert!(e.g.chats().close_chat_revision(p.id, before + 1).unwrap().is_none());

    // Next answer: a new revision.
    let r = s.call("editar_item", &json!({"codigo": "MERC-1", "prioridade": "critica"}));
    assert_eq!(body(&r)["revisao"].as_i64(), Some(before + 2));
    e.g.chats().close_chat_revision(p.id, before + 2).unwrap();

    // The user's open revision is used and left open.
    let mine = e.items().open_revision(p.id, "Reunião").unwrap();
    let r = s.call("editar_item", &json!({"codigo": "MERC-2", "titulo": "Busca tolerante"}));
    assert_eq!((body(&r)["revisao"].as_i64(), body(&r)["revisao_do_chat"].as_bool()), (Some(mine.number), Some(false)));
    assert!(e.items().get_open_revision(p.id).unwrap().is_some());
    e.items().close_revision(p.id, None).unwrap();

    // Nothing changed: an empty revision is deleted when closed.
    let latest = e.items().latest_revision(p.id).unwrap();
    let r = s.call("editar_item", &json!({"codigo": "MERC-2", "titulo": "Busca tolerante"}));
    assert_eq!(body(&r)["mensagem"], "Nada mudou em MERC-2.");
    e.g.chats().close_chat_revision(p.id, body(&r)["revisao"].as_i64().unwrap()).unwrap();
    assert_eq!(e.items().latest_revision(p.id).unwrap(), latest);
}

#[test]
fn tools_read_and_change_only_the_chat_project() {
    let e = env();
    let p = project(&e);
    let q = e.g.projects().create("RH", "Portal de RH", "").unwrap();
    let other = e.items().create(q.id, &make("De outro projeto"), None).unwrap();
    let mut s = Server::new(&e.g, p.id, None);
    s.call("criar_item", &json!({"titulo": "Login", "status": "aprovado", "tags": "sso, auth"}));
    s.call("criar_item", &json!({"titulo": "Relatório de vendas", "tipo": "discussao"}));

    let list = text(&s.call("listar_itens", &json!({})));
    assert!(list.starts_with("MERC-1 · Login · Melhoria · Média · dif. 3/5 · Aprovado · tags: auth, sso"), "{list}");
    assert!(!list.contains("RH-"));
    assert_eq!(text(&s.call("listar_itens", &json!({"tipo": "discussão"}))).lines().count(), 1);
    assert!(text(&s.call("listar_itens", &json!({"texto": "relatorio"}))).starts_with("MERC-2"));
    assert!(text(&s.call("listar_itens", &json!({"status": ["concluido"]}))).contains("Nenhum item"));
    assert!(text(&s.call("ver_item", &json!({"codigo": "1"}))).starts_with("# MERC-1 — Login"));

    let r = s.call("editar_item", &json!({"codigo": other.code(), "titulo": "x"}));
    assert_eq!(r["isError"], true);
    assert!(body(&r)["erro"].as_str().unwrap().contains("não é do projeto MERC"), "{}", text(&r));
    assert!(body(&r)["revisao"].is_i64()); // the app still closes what was opened
    let r = s.call("criar_item", &json!({"tipo": "melhoria"}));
    assert!(body(&r)["erro"].as_str().unwrap().contains("título"));
    let r = s.call("mudar_status", &json!({"codigos": ["MERC-1"], "status": "talvez"}));
    assert!(body(&r)["erro"].as_str().unwrap().contains("Valor inválido"));
    assert_eq!(s.call("nada", &json!({}))["isError"], true);

    // Addendum defaults, PR, archive and restore.
    e.items().set_priority(e.items().get_by_code("MERC-1").unwrap().unwrap().item_id, giano_core::domain::Priority::High).unwrap();
    let r = s.call("criar_adendo", &json!({"codigo": "MERC-1", "titulo": "Voltou do teste"}));
    assert_eq!(body(&r)["mensagem"], "Adendo MERC-1.1 criado (de MERC-1).");
    let add = e.items().get_by_code("MERC-1.1").unwrap().unwrap();
    assert_eq!((add.data.kind.value(), add.data.priority.value(), add.data.tags.clone()), ("adjustment", "high", vec!["auth".to_string(), "sso".to_string()]));
    let r = s.call("vincular_pr", &json!({"codigos": ["MERC-1"], "url": "https://github.com/acme/loja/pull/7"}));
    assert_eq!(body(&r)["mensagem"], "PR acme/loja#7 vinculado a MERC-1; MERC-1 → Desenvolvido.");
    assert_eq!(e.items().get_by_code("MERC-1").unwrap().unwrap().data.status, ItemStatus::Developed);
    assert!(text(&s.call("ver_item", &json!({"codigo": "MERC-1"}))).contains("PR: acme/loja#7"));
    assert!(text(&s.call("listar_itens", &json!({}))).lines().next().unwrap().ends_with(" · PR vinculado"));
    let r = s.call("arquivar", &json!({"codigos": "MERC-2"}));
    assert_eq!(body(&r)["mensagem"], "MERC-2 arquivado(s).");
    assert!(text(&s.call("listar_itens", &json!({"arquivados": true}))).starts_with("MERC-2"));
    let r = s.call("restaurar", &json!({"codigos": ["MERC-2"]}));
    assert_eq!(body(&r)["itens"][0]["arquivado"], false);
}

