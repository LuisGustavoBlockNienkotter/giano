//! The Giano MCP server: tools for Claude to read and change the items of ONE project, used
//! by the chat of the desktop app (SPEC "Chat do Claude por projeto", etapa 4).
//!
//! The desktop executable runs it with `--mcp --project <id> [--chat <id>]`; Claude Code
//! starts it (stdio, `--mcp-config`) and speaks MCP: JSON-RPC 2.0, one message per line
//! (`initialize`, `tools/list`, `tools/call`, `ping`).
//!
//! Changes follow the revision rules: the first change of an answer opens a revision
//! "Chat: <title>" (unless the project already has an open revision, which is then used and
//! left open); every result says which revision the change went into and whether this chat
//! opened it (`revisao`, `revisao_do_chat`). The app closes that revision when the answer
//! ends (`claude_session` reads those fields from the tool results).
//!
//! Groups (GIANO-18, GIANO-22) and PR unlinking are not versioned: those tools open no
//! revision; their results carry `"recarregar": true` instead, so the app reloads the
//! project when the answer ends.

use std::io::{BufRead, Write};

use serde_json::{json, Value as Json};

use crate::domain::{
    parse_choice, pr_summary, ItemData, ItemGroup, ItemPr, ItemStatus, ItemType, ItemView, Priority, Project, GROUP_COLORS,
};
use crate::config;
use crate::error::{Error, Result};
use crate::self_update::{self, BuildInfo, RestartRequest};
use crate::services::formatting::item_preview;
use crate::services::groups::NewGroup;
use crate::services::items::Archived;
use crate::services::Giano;

/// Prefix of the tool names in Claude Code (`mcp__<server>__<tool>`).
pub const TOOL_PREFIX: &str = "mcp__giano__";
const PROTOCOL_VERSION: &str = "2025-06-18";

const STATUS_VALUES: &str = "aberto, em-analise, aprovado, em-desenvolvimento, desenvolvido, concluido, descartado";
const TYPE_VALUES: &str = "melhoria, discussao, ajuste";
const PRIORITY_VALUES: &str = "critica, alta, media, baixa";

/// Tools that change items (their results carry the revision; the rest only read).
const CHANGES: [&str; 7] =
    ["criar_item", "editar_item", "mudar_status", "criar_adendo", "arquivar", "restaurar", "vincular_pr"];

/// Tools that change groups or PRs without a revision (the app reloads the project).
const RELOADS: [&str; 10] = [
    "criar_grupo",
    "editar_grupo",
    "adicionar_ao_grupo",
    "remover_do_grupo",
    "reordenar_grupo",
    "arquivar_grupo",
    "restaurar_grupo",
    "excluir_grupo",
    "desvincular_pr",
    "vincular_pr",
];

pub struct Server<'g> {
    g: &'g Giano,
    project_id: i64,
    chat_id: Option<i64>,
    /// The revision this chat opened (closed by the app at the end of the answer).
    opened: Option<i64>,
    /// The build of the running app (the server is the same executable): with it, a project
    /// whose repository is the Giano itself gets the tools to build and restart the app.
    running: Option<BuildInfo>,
}

/// Serve MCP on `input`/`output` until the input ends.
pub fn serve(
    g: &Giano,
    project_id: i64,
    chat_id: Option<i64>,
    running: Option<BuildInfo>,
    input: impl BufRead,
    mut output: impl Write,
) -> Result<()> {
    let mut server = Server::new(g, project_id, chat_id);
    server.running = running;
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Json>(&line) {
            Ok(msg) => server.handle(&msg),
            Err(e) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": e.to_string()}})),
        };
        if let Some(reply) = reply {
            writeln!(output, "{reply}")?;
            output.flush()?;
        }
    }
    Ok(())
}

impl<'g> Server<'g> {
    pub fn new(g: &'g Giano, project_id: i64, chat_id: Option<i64>) -> Self {
        Server { g, project_id, chat_id, opened: None, running: None }
    }

    /// The build of the running app (enables the update tools in the Giano's own repository).
    pub fn with_build(mut self, running: BuildInfo) -> Self {
        self.running = Some(running);
        self
    }

    /// The local repository of the project when it is the Giano's source code and the build of
    /// the app is known: the update tools are offered.
    fn giano_repo(&self) -> Option<std::path::PathBuf> {
        self.running.as_ref()?;
        let project = self.project().ok()?;
        let path = config::repo_path(&project.code).ok()??;
        self_update::is_giano_source(&path).then_some(path)
    }

    /// Answer one JSON-RPC message (None for notifications).
    pub fn handle(&mut self, msg: &Json) -> Option<Json> {
        let id = msg.get("id").cloned()?;
        let params = &msg["params"];
        let result = match msg["method"].as_str().unwrap_or("") {
            "initialize" => Ok(json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or(PROTOCOL_VERSION),
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "giano", "version": env!("CARGO_PKG_VERSION")},
                "instructions": self.instructions(),
            })),
            "ping" => Ok(json!({})),
            "tools/list" => {
                let mut list = tools();
                if self.giano_repo().is_some() {
                    list.extend(update_tools());
                }
                Ok(json!({"tools": list}))
            }
            "tools/call" => Ok(self.call(params["name"].as_str().unwrap_or(""), &params["arguments"])),
            other => Err(json!({"code": -32601, "message": format!("Método desconhecido: {other}")})),
        };
        Some(match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(error) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
        })
    }

    fn instructions(&self) -> String {
        match self.project() {
            Ok(p) => {
                let mut text = format!(
                    "Ferramentas da lista de itens do projeto {} ({}) no Giano. Itens: {}-N; adendos: {}-N.M.",
                    p.code, p.name, p.code, p.code
                );
                if self.giano_repo().is_some() {
                    text.push_str(
                        " Este repositório é o código do próprio Giano: para o usuário usar um build novo do app, \
                         chame preparar_build_giano, rode o build que ela indicar e, com o build ok, chame reiniciar_giano.",
                    );
                }
                text
            }
            Err(e) => e.to_string(),
        }
    }

    /// Run a tool: the MCP `tools/call` result (`isError` for refused operations).
    pub fn call(&mut self, name: &str, args: &Json) -> Json {
        let empty = json!({});
        let args = if args.is_object() { args } else { &empty };
        let changes = CHANGES.contains(&name);
        let mut revision = None;
        let outcome = (|| -> Result<Json> {
            if changes {
                revision = Some(self.revision()?);
            }
            self.run(name, args)
        })();
        let (mut body, is_error) = match outcome {
            Ok(body) => (body, false),
            Err(e) => (json!({"erro": e.to_string()}), true),
        };
        if let (Some((number, ours)), Some(obj)) = (revision, body.as_object_mut()) {
            obj.insert("revisao".into(), json!(number));
            obj.insert("revisao_do_chat".into(), json!(ours));
        }
        if !is_error && RELOADS.contains(&name) {
            if let Some(obj) = body.as_object_mut() {
                obj.insert("recarregar".into(), json!(true));
            }
        }
        let text = match body {
            Json::String(s) => s,
            other => serde_json::to_string_pretty(&other).unwrap_or_default(),
        };
        json!({"content": [{"type": "text", "text": text}], "isError": is_error})
    }

    fn project(&self) -> Result<Project> {
        self.g.projects().get(self.project_id)?.ok_or_else(|| Error::validation("Projeto não encontrado."))
    }

    /// The revision a change goes into: the project's open one (this chat's, or the user's),
    /// else a new "Chat: <title>". Returns (number, opened by this chat).
    fn revision(&mut self) -> Result<(i64, bool)> {
        let items = self.g.items();
        if let Some(open) = items.get_open_revision(self.project_id)? {
            return Ok((open.number, self.opened == Some(open.number)));
        }
        let title = self
            .chat_id
            .and_then(|id| self.g.chats().get(id).ok())
            .map(|c| format!("Chat: {}", c.title))
            .unwrap_or_else(|| "Chat".to_string());
        let rev = items.open_revision(self.project_id, &title)?;
        self.opened = Some(rev.number);
        Ok((rev.number, true))
    }

    /// An item of this project by code (`MERC-12`, `MERC-12.1`) or number (`12`, `12.1`).
    fn item(&self, code: &str) -> Result<ItemView> {
        let project = self.project()?;
        let code = code.trim();
        let full = if code.chars().all(|c| c.is_ascii_digit() || c == '.') && !code.is_empty() {
            format!("{}-{code}", project.code)
        } else {
            code.to_uppercase()
        };
        match self.g.items().get_by_code(&full)? {
            Some(v) if v.project_id == self.project_id => Ok(v),
            Some(_) => Err(Error::validation(format!("{full} não é do projeto {}: este chat só mexe nos itens dele.", project.code))),
            None => Err(Error::validation(format!("Item {full} não encontrado."))),
        }
    }

    fn items_of(&self, args: &Json) -> Result<Vec<ItemView>> {
        let codes = codes(&args["codigos"]);
        if codes.is_empty() {
            return Err(Error::validation("Informe os itens em `codigos`, ex.: [\"MERC-12\"]."));
        }
        codes.iter().map(|c| self.item(c)).collect()
    }

    fn run(&mut self, name: &str, args: &Json) -> Result<Json> {
        let items = self.g.items();
        match name {
            "listar_itens" => {
                let archived = match args["arquivados"].as_bool() {
                    Some(true) => Archived::Only,
                    _ => Archived::No,
                };
                let statuses = codes(&args["status"])
                    .iter()
                    .map(|s| parse_choice::<ItemStatus>(s))
                    .collect::<Result<Vec<_>>>()?;
                let kind = opt_choice::<ItemType>(&args["tipo"])?;
                let tag = args["tag"].as_str().map(|t| t.trim().trim_start_matches('#').to_lowercase());
                let text = args["texto"].as_str().map(fold).filter(|t| !t.is_empty());
                let prs = items.prs_by_item(self.project_id)?;
                let groups = self.g.groups().list(self.project_id)?;
                let group_of = |id: i64| groups.iter().find(|g| g.has(id));
                let list: Vec<String> = items
                    .list_items(self.project_id, None, archived)?
                    .iter()
                    .filter(|v| statuses.is_empty() || statuses.contains(&v.data.status))
                    .filter(|v| kind.is_none_or(|k| v.data.kind == k))
                    .filter(|v| tag.as_ref().is_none_or(|t| v.data.tags.iter().any(|x| x.to_lowercase() == *t)))
                    .filter(|v| {
                        text.as_ref().is_none_or(|t| {
                            fold(&format!("{} {} {}", v.data.title, v.data.body, v.data.tags.join(" "))).contains(t.as_str())
                        })
                    })
                    .map(|v| {
                        let mut line = item_line(v, prs.get(&v.item_id).map(Vec::as_slice).unwrap_or_default());
                        if let Some(g) = group_of(v.item_id) {
                            line.push_str(&format!(" · grupo {} {}", g.code, g.name));
                        }
                        line
                    })
                    .collect();
                Ok(Json::String(if list.is_empty() { "Nenhum item.".into() } else { list.join("\n") }))
            }
            "ver_item" => {
                let v = self.item(args["codigo"].as_str().unwrap_or(""))?;
                let original = items.parent(&v, None)?;
                let addenda = if v.is_addendum() { Vec::new() } else { items.addenda(&v, None)? };
                let mut text = item_preview(&v, None, original.as_ref(), &addenda);
                for pr in items.prs(v.item_id)? {
                    let of_group = pr.group_code.as_ref().map(|c| format!(" (do grupo {c})")).unwrap_or_default();
                    text.push_str(&format!("\n\nPR: {}{of_group} · {}", pr.label, pr.url));
                    if let Some(state) = pr.state {
                        text.push_str(&format!(" · {}", state.label()));
                        if let Some(at) = &pr.merged_at {
                            text.push_str(&format!(" em {at}"));
                        }
                    }
                }
                if let Some((g, _)) = self.g.groups().group_of(v.item_id)? {
                    text.push_str(&format!("\n\nGrupo: {} {}", g.code, g.name));
                }
                Ok(Json::String(text))
            }
            "listar_grupos" => {
                let groups = self.g.groups();
                let archived = args["arquivados"].as_bool().unwrap_or(false);
                let all = items.list_items(self.project_id, None, Archived::Any)?;
                let list: Vec<String> = groups
                    .list(self.project_id)?
                    .iter()
                    .filter(|g| g.archived == archived)
                    .map(|g| {
                        let mut line = group_line(g, &groups.summary(g, &all));
                        let codes: Vec<String> = g
                            .members
                            .iter()
                            .filter_map(|m| all.iter().find(|v| v.item_id == m.item_id).map(ItemView::code))
                            .collect();
                        if !codes.is_empty() {
                            line.push_str(&format!(" · itens: {}", codes.join(", ")));
                        }
                        if !g.description.is_empty() {
                            line.push_str(&format!("\n  {}", g.description.replace('\n', "\n  ")));
                        }
                        line
                    })
                    .collect();
                Ok(Json::String(if list.is_empty() {
                    if archived { "Nenhum grupo arquivado.".into() } else { "Nenhum grupo.".into() }
                } else {
                    list.join("\n")
                }))
            }
            "ver_grupo" => {
                let group = self.group(args)?;
                Ok(Json::String(self.group_markdown(&group)?))
            }
            "editar_grupo" => {
                let group = self.group(args)?;
                let mut data = group.data();
                let given = |k: &str| args.get(k).is_some();
                if let Some(n) = args["nome"].as_str() {
                    data.name = n.to_string();
                }
                if let Some(c) = args["cor"].as_str() {
                    data.color = c.to_string();
                }
                if let Some(d) = args["descricao"].as_str() {
                    data.description = d.to_string();
                }
                if given("dificuldade") {
                    data.difficulty = match &args["dificuldade"] {
                        Json::Null => None,
                        Json::String(t) if is_auto(t) => None,
                        v => Some(
                            v.as_i64()
                                .or_else(|| v.as_str().and_then(|t| t.trim().parse().ok()))
                                .ok_or_else(|| Error::validation("A dificuldade vai de 1 a 5 (ou \"auto\")."))?,
                        ),
                    };
                }
                if given("prioridade") {
                    data.priority = match &args["prioridade"] {
                        Json::String(t) if !is_auto(t) => Some(parse_choice::<Priority>(t.trim())?),
                        Json::Null | Json::String(_) => None,
                        _ => return Err(Error::validation(format!("Prioridade: {PRIORITY_VALUES} ou \"auto\"."))),
                    };
                }
                let before = group.data().normalized()?;
                let after = data.normalized()?;
                if before == after {
                    return Ok(group_json(format!("Nada mudou em {}.", group.code), &group));
                }
                let updated = self.g.groups().update(group.id, &after)?;
                Ok(group_json(format!("Grupo {} alterado: {}.", updated.code, updated.name), &updated))
            }
            "reordenar_grupo" => {
                let group = self.group(args)?;
                let first: Vec<i64> = self.items_of(args)?.iter().map(|v| v.item_id).collect();
                let order = self.order_with(&group, &first, 0)?;
                let updated = self.g.groups().reorder(group.id, &order)?;
                let codes = self.codes_in_order(&updated)?;
                Ok(group_json(format!("Nova ordem de {}: {}.", updated.code, codes.join(", ")), &updated))
            }
            "arquivar_grupo" | "restaurar_grupo" => {
                let group = self.group(args)?;
                let archive = name == "arquivar_grupo";
                let updated = self.g.groups().set_archived(group.id, archive)?;
                let msg = match (group.archived == archive, archive) {
                    (true, true) => format!("O grupo {} já estava arquivado.", group.code),
                    (true, false) => format!("O grupo {} não estava arquivado.", group.code),
                    (false, true) => format!("Grupo {} ({}) arquivado: os itens continuam na lista e no grupo.", group.code, group.name),
                    (false, false) => format!("Grupo {} ({}) restaurado.", group.code, group.name),
                };
                Ok(group_json(msg, &updated))
            }
            "excluir_grupo" => {
                let group = self.group(args)?;
                let gone = self.g.groups().delete(group.id)?;
                let n = gone.members.len();
                Ok(json!({
                    "mensagem": format!(
                        "Grupo {} ({}) excluído. {} continuam na lista, sem grupo.",
                        gone.code,
                        gone.name,
                        if n == 1 { "1 item".to_string() } else { format!("{n} itens") }
                    ),
                    "grupo": {"codigo": gone.code, "nome": gone.name},
                }))
            }
            "desvincular_pr" => {
                let url = args["url"].as_str().unwrap_or("");
                if !args["grupo"].is_null() {
                    if !codes(&args["codigos"]).is_empty() {
                        return Err(Error::validation("Informe `grupo` ou `codigos`, não os dois."));
                    }
                    let group = self.group(args)?;
                    let g = items.unlink_group_pr(group.id, url)?;
                    return Ok(json!({"mensagem": format!("PR desvinculado do grupo {} ({}). O status dos itens não muda.", g.code, g.name)}));
                }
                let views = self.items_of(args)?;
                // No revision (PRs are not versioned): all or nothing in one transaction.
                self.g.db.transaction(|| views.iter().try_for_each(|v| items.unlink_pr(v.item_id, url)))?;
                Ok(json!({"mensagem": format!("PR desvinculado de {}. O status não muda.", codes_of(&views))}))
            }
            "criar_grupo" => {
                let ids: Vec<i64> = if args["codigos"].is_null() {
                    Vec::new()
                } else {
                    self.items_of(args)?.iter().map(|v| v.item_id).collect()
                };
                let new = NewGroup {
                    name: args["nome"].as_str().unwrap_or("").to_string(),
                    color: args["cor"].as_str().map(String::from),
                    description: args["descricao"].as_str().unwrap_or("").to_string(),
                    difficulty: args["dificuldade"].as_i64(),
                    priority: opt_choice::<Priority>(&args["prioridade"])?,
                };
                let r = self.g.groups().create(self.project_id, &new, &ids, args["mover"].as_bool().unwrap_or(false))?;
                Ok(group_changed(format!("Grupo {} criado: {}.", r.group.code, r.group.name), &r))
            }
            "adicionar_ao_grupo" => {
                let group = self.g.groups().find(self.project_id, &json_text(&args["grupo"]))?;
                let ids: Vec<i64> = self.items_of(args)?.iter().map(|v| v.item_id).collect();
                let position = match &args["posicao"] {
                    Json::Null => None,
                    v => Some(v.as_i64().filter(|&n| n >= 1).ok_or_else(|| Error::validation("`posicao` começa em 1."))?),
                };
                let mut r = self.g.groups().add(group.id, &ids, args["mover"].as_bool().unwrap_or(false))?;
                if let Some(pos) = position {
                    let order = self.order_with(&r.group, &ids, pos as usize - 1)?;
                    r.group = self.g.groups().reorder(group.id, &order)?;
                }
                let mut parts = Vec::new();
                if !r.added.is_empty() {
                    parts.push(format!("{} → {} {}", codes_of(&r.added), r.group.code, r.group.name));
                }
                for m in &r.moved {
                    parts.push(format!("{} saiu de {} {}", m.code, m.from_code, m.from_name));
                }
                if !r.already.is_empty() {
                    parts.push(format!("já estava(m) no grupo: {}", codes_of(&r.already)));
                }
                Ok(group_changed(format!("{}.", parts.join("; ")), &r))
            }
            "remover_do_grupo" => {
                let views = self.items_of(args)?;
                let ids: Vec<i64> = views.iter().map(|v| v.item_id).collect();
                let left = self.g.groups().remove(&ids)?;
                Ok(json!({"mensagem": if left.is_empty() {
                    "Nenhum desses itens estava num grupo.".to_string()
                } else {
                    format!("Fora do grupo: {}.", codes_of(&views))
                }}))
            }
            "criar_item" => {
                let data = item_data(ItemData::new(""), args, true)?;
                let v = items.create(self.project_id, &data, None)?;
                Ok(changed(format!("{} criado.", v.code()), &[v]))
            }
            "criar_adendo" => {
                let base = self.item(args["codigo"].as_str().unwrap_or(""))?;
                // Defaults: an adjustment with the original's priority, difficulty and tags.
                let defaults = ItemData {
                    kind: ItemType::Adjustment,
                    priority: base.data.priority,
                    difficulty: base.data.difficulty,
                    tags: base.data.tags.clone(),
                    ..ItemData::new("")
                };
                let data = item_data(defaults, args, true)?;
                let v = items.create_addendum(base.item_id, &data, None)?;
                Ok(changed(format!("Adendo {} criado (de {}).", v.code(), base.code()), &[v]))
            }
            "editar_item" => {
                let v = self.item(args["codigo"].as_str().unwrap_or(""))?;
                let data = item_data(v.data.clone(), args, false)?;
                match items.update(v.item_id, &data)? {
                    Some(new) => Ok(changed(format!("{} alterado.", new.code()), &[new])),
                    None => Ok(changed(format!("Nada mudou em {}.", v.code()), &[])),
                }
            }
            "mudar_status" => {
                let status = parse_choice::<ItemStatus>(args["status"].as_str().unwrap_or(""))?;
                let ids: Vec<i64> = self.items_of(args)?.iter().map(|v| v.item_id).collect();
                let changed_items = items.set_status_many(&ids, status, None)?;
                let msg = if changed_items.is_empty() {
                    format!("Nada mudou: os itens já estavam em {}.", status.label())
                } else {
                    format!("{} → {}.", codes_of(&changed_items), status.label())
                };
                Ok(changed(msg, &changed_items))
            }
            "arquivar" | "restaurar" => {
                let ids: Vec<i64> = self.items_of(args)?.iter().map(|v| v.item_id).collect();
                let archive = name == "arquivar";
                let done = items.batch(if archive { "Itens arquivados" } else { "Itens restaurados" }, || {
                    ids.iter()
                        .map(|&id| if archive { items.archive(id) } else { items.unarchive(id) })
                        .collect::<Result<Vec<_>>>()
                })?;
                let verb = if archive { "arquivado(s)" } else { "restaurado(s)" };
                Ok(changed(format!("{} {verb}.", codes_of(&done)), &done))
            }
            "vincular_pr" => {
                let keep = args["manter_status"].as_bool().unwrap_or(false);
                let url = args["url"].as_str().unwrap_or("");
                // A group's PR (GIANO-18.2): one PR for the whole group, shown by its items.
                if !args["grupo"].is_null() {
                    if !codes(&args["codigos"]).is_empty() {
                        return Err(Error::validation("Informe `grupo` ou `codigos`, não os dois."));
                    }
                    let group = self.g.groups().find(self.project_id, &json_text(&args["grupo"]))?;
                    let r = items.link_group_pr(group.id, url, !keep)?;
                    let mut msg = if r.already {
                        format!("O PR {} já estava vinculado ao grupo {}.", r.label, r.group.code)
                    } else {
                        format!("PR {} vinculado ao grupo {} ({}).", r.label, r.group.code, r.group.name)
                    };
                    if !r.changed.is_empty() {
                        msg.push_str(&format!(" {} → Desenvolvido.", codes_of(&r.changed)));
                    }
                    return Ok(changed(msg, &r.changed));
                }
                let ids: Vec<i64> = self.items_of(args)?.iter().map(|v| v.item_id).collect();
                let r = items.link_pr(&ids, url, !keep)?;
                let mut parts = Vec::new();
                if !r.linked.is_empty() {
                    parts.push(format!("PR {} vinculado a {}", r.label, codes_of(&r.linked)));
                }
                if !r.already.is_empty() {
                    parts.push(format!("já estava vinculado a {}", codes_of(&r.already)));
                }
                if !r.changed.is_empty() {
                    parts.push(format!("{} → Desenvolvido", codes_of(&r.changed)));
                }
                Ok(changed(format!("{}.", parts.join("; ")), &r.changed))
            }
            "preparar_build_giano" => {
                let repo = self.require_giano_repo()?;
                let freed = self_update::free_build_output(&repo)?;
                let running = self.running.as_ref().map(BuildInfo::label).unwrap_or_default();
                let mut msg = format!(
                    "Rode `{}` na pasta {} (demora vários minutos: rode em segundo plano e espere terminar). \
                     Se o build falhar, corrija e rode de novo. Com o build ok, chame reiniciar_giano.",
                    self_update::BUILD_COMMAND,
                    self_update::desktop_dir(&repo).display()
                );
                if freed.is_some() {
                    msg.push_str(" O executável em uso foi renomeado para o build poder gravar o novo.");
                }
                Ok(json!({
                    "mensagem": msg,
                    "pasta": self_update::desktop_dir(&repo).display().to_string(),
                    "comando": self_update::BUILD_COMMAND,
                    "executavel": self_update::built_exe(&repo).display().to_string(),
                    "versao_aberta": running,
                }))
            }
            "reiniciar_giano" => {
                let repo = self.require_giano_repo()?;
                let running = self.running.clone().unwrap_or(BuildInfo { version: String::new(), commit: String::new(), built_at: 0 });
                let Some(build) = self_update::new_build(&repo, &running)? else {
                    return Err(Error::validation(format!(
                        "Não há build novo em {}: o Giano aberto já é {}. Rode o build antes (preparar_build_giano).",
                        self_update::built_exe(&repo).display(),
                        running.label()
                    )));
                };
                let message = args["mensagem_ao_voltar"].as_str().map(str::trim).filter(|m| !m.is_empty()).map(String::from);
                let request = RestartRequest { build: build.clone(), message };
                Ok(json!({
                    "mensagem": format!(
                        "Build {} pronto. Quando esta resposta terminar, o Giano pergunta ao usuário se fecha e abre a versão nova neste chat: termine a resposta agora.",
                        build.label()
                    ),
                    "reinicio_giano": request.to_json(),
                }))
            }
            other => Err(Error::validation(format!("Ferramenta desconhecida: {other}"))),
        }
    }

    /// The group of `args["grupo"]` (G1, 1 or the name), of this project.
    fn group(&self, args: &Json) -> Result<ItemGroup> {
        let reference = json_text(&args["grupo"]);
        if reference.trim().is_empty() {
            return Err(Error::validation("Informe o grupo em `grupo`: G1, 1 ou o nome."));
        }
        self.g.groups().find(self.project_id, &reference)
    }

    /// The group's items with `ids` (in that order) moved to `at` (0-based; past the end =
    /// the end), the others keeping their order. An item not in the group is refused.
    fn order_with(&self, group: &ItemGroup, ids: &[i64], at: usize) -> Result<Vec<i64>> {
        let all = group.item_ids();
        let mut seen = std::collections::HashSet::new();
        let ids: Vec<i64> = ids.iter().copied().filter(|id| seen.insert(*id)).collect();
        if let Some(&out) = ids.iter().find(|id| !all.contains(id)) {
            let code = self.g.items().get(out, None)?.map(|v| v.code()).unwrap_or_default();
            return Err(Error::validation(format!("{code} não está no grupo {}.", group.code)));
        }
        let mut rest: Vec<i64> = all.into_iter().filter(|id| !ids.contains(id)).collect();
        let at = at.min(rest.len());
        rest.splice(at..at, ids);
        Ok(rest)
    }

    fn codes_in_order(&self, group: &ItemGroup) -> Result<Vec<String>> {
        let views = crate::db::items::get_current_many(&self.g.db, &group.item_ids())?;
        Ok(group.item_ids().iter().filter_map(|id| views.iter().find(|v| v.item_id == *id).map(ItemView::code)).collect())
    }

    /// `ver_grupo`: the whole group in Markdown.
    fn group_markdown(&self, g: &ItemGroup) -> Result<String> {
        let items = self.g.items();
        let views = crate::db::items::get_current_many(&self.g.db, &g.item_ids())?;
        let s = self.g.groups().summary(g, &views);
        let color = GROUP_COLORS.iter().find(|(c, _)| *c == g.color).map_or(g.color.clone(), |(_, l)| l.to_string());
        let mut out = format!("# {} — {}\n\n", g.code, g.name);
        let mut facts = vec![
            format!("Cor **{color}**"),
            format!("Status **{}**", s.status.label()),
            format!("**{}/{}** concluídos", s.done, s.total),
        ];
        facts.push(match s.priority {
            Some(p) => format!("Prioridade **{}**{}", p.label(), if s.priority_auto { " (auto)" } else { "" }),
            None => "Prioridade auto".into(),
        });
        facts.push(match s.difficulty {
            Some(d) => format!("Dificuldade **{d}/5**{}", if s.difficulty_auto { " (auto)" } else { "" }),
            None => "Dificuldade auto".into(),
        });
        if g.archived {
            facts.push("**Arquivado**".into());
        }
        out.push_str(&facts.join(" · "));
        out.push('\n');
        if !g.description.is_empty() {
            out.push_str(&format!("\n## Descrição\n\n{}\n", g.description));
        }
        out.push_str("\n## Itens (na ordem do grupo)\n\n");
        if g.members.is_empty() {
            out.push_str("Nenhum item.\n");
        }
        for (i, id) in g.item_ids().iter().enumerate() {
            if let Some(v) = views.iter().find(|v| v.item_id == *id) {
                let archived = if v.data.archived { " · arquivado" } else { "" };
                out.push_str(&format!("{}. {} — {} · {}{archived}\n", i + 1, v.code(), v.data.title, v.data.status.label()));
            }
        }
        let prs = items.group_prs(g.id)?;
        if !prs.is_empty() {
            out.push_str("\n## PRs do grupo\n\n");
            for pr in prs {
                let state = pr.state.map(|st| format!(" · {}", st.label())).unwrap_or_default();
                out.push_str(&format!("- {} · {}{state}\n", pr.label, pr.url));
            }
        }
        let chats: Vec<_> = self.g.chats().list(self.project_id)?.into_iter().filter(|c| c.group_id == Some(g.id)).collect();
        if !chats.is_empty() {
            out.push_str("\n## Chats do grupo\n\n");
            for c in chats {
                let archived = if c.archived_at.is_some() { " · arquivado" } else { "" };
                out.push_str(&format!("- {} (computador {}){archived}\n", c.title, c.computer));
            }
        }
        Ok(out)
    }

    fn require_giano_repo(&self) -> Result<std::path::PathBuf> {
        self.giano_repo().ok_or_else(|| {
            Error::validation("Só no projeto cujo repositório (neste computador) é o código do próprio Giano.")
        })
    }
}

// ---------------------------------------------------------------------------
// Arguments and results
// ---------------------------------------------------------------------------

/// Codes from an array or a comma-separated text.
fn codes(v: &Json) -> Vec<String> {
    let parts: Vec<String> = match v {
        Json::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from).or_else(|| x.as_i64().map(|n| n.to_string()))).collect(),
        Json::String(s) => s.split(',').map(String::from).collect(),
        Json::Number(n) => vec![n.to_string()],
        _ => Vec::new(),
    };
    parts.into_iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
}

fn opt_choice<T: crate::domain::Choice>(v: &Json) -> Result<Option<T>> {
    match v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => parse_choice::<T>(s).map(Some),
        None => Ok(None),
    }
}

/// `base` with the fields given in `args` (`titulo` required when creating).
fn item_data(base: ItemData, args: &Json, creating: bool) -> Result<ItemData> {
    let mut data = base;
    match args["titulo"].as_str() {
        Some(t) => data.title = t.to_string(),
        None if creating => return Err(Error::validation("Informe o título do item (`titulo`).")),
        None => {}
    }
    if let Some(k) = opt_choice::<ItemType>(&args["tipo"])? {
        data.kind = k;
    }
    if let Some(p) = opt_choice::<Priority>(&args["prioridade"])? {
        data.priority = p;
    }
    if let Some(s) = opt_choice::<ItemStatus>(&args["status"])? {
        data.status = s;
    }
    match &args["dificuldade"] {
        Json::Null => {}
        v => {
            data.difficulty = v
                .as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
                .ok_or_else(|| Error::validation("A dificuldade vai de 1 a 5."))?
        }
    }
    if !args["tags"].is_null() {
        data.tags = codes(&args["tags"]).into_iter().map(|t| t.trim_start_matches('#').to_string()).collect();
    }
    if let Some(b) = args["corpo"].as_str() {
        data.body = b.to_string();
    }
    data.normalized()
}

/// The result of a change: what Claude reads (and the app, for the revision and the codes).
fn changed(message: String, items: &[ItemView]) -> Json {
    json!({
        "mensagem": message,
        "itens": items.iter().map(|v| json!({
            "codigo": v.code(),
            "titulo": v.data.title,
            "status": v.data.status.label(),
            "arquivado": v.data.archived,
        })).collect::<Vec<_>>(),
    })
}

/// A group reference given as text or number (`G1`, `1`, the name).
fn json_text(v: &Json) -> String {
    match v {
        Json::Number(n) => n.to_string(),
        other => other.as_str().unwrap_or("").to_string(),
    }
}

/// One line of `listar_grupos`, like `giano grupo listar`.
fn group_line(g: &ItemGroup, s: &crate::domain::GroupSummary) -> String {
    let color = GROUP_COLORS.iter().find(|(c, _)| *c == g.color).map_or(g.color.clone(), |(_, l)| l.to_lowercase());
    let mut line = format!("{} · {} · {color} · {} · {}/{} concluídos", g.code, g.name, s.status.label(), s.done, s.total);
    if let Some(p) = s.priority {
        line.push_str(&format!(" · prioridade {}{}", p.label(), if s.priority_auto { " (auto)" } else { "" }));
    }
    if let Some(d) = s.difficulty {
        line.push_str(&format!(" · dif. {d}/5{}", if s.difficulty_auto { " (auto)" } else { "" }));
    }
    if g.archived {
        line.push_str(" · arquivado");
    }
    line
}

/// "auto" (or empty): back to the automatic difficulty/priority of a group.
fn is_auto(text: &str) -> bool {
    let t = text.trim().to_lowercase();
    t.is_empty() || t == "auto" || t == "automatico" || t == "automático"
}

/// The result of a change of a group's own fields.
fn group_json(message: String, g: &ItemGroup) -> Json {
    json!({
        "mensagem": message,
        "grupo": {"codigo": g.code, "nome": g.name, "cor": g.color, "arquivado": g.archived, "itens": g.members.len()},
    })
}

/// The result of a group change (groups are not versioned: no revision).
fn group_changed(message: String, r: &crate::services::groups::GroupAddResult) -> Json {
    json!({
        "mensagem": message,
        "grupo": {"codigo": r.group.code, "nome": r.group.name, "cor": r.group.color, "itens": r.group.members.len()},
    })
}

fn codes_of(items: &[ItemView]) -> String {
    items.iter().map(ItemView::code).collect::<Vec<_>>().join(", ")
}

/// One line of the list, like `giano itens`.
fn item_line(v: &ItemView, prs: &[ItemPr]) -> String {
    let d = &v.data;
    let mut line = format!(
        "{} · {} · {} · {} · dif. {}/5 · {}",
        v.code(),
        d.title,
        d.kind.label(),
        d.priority.label(),
        d.difficulty,
        d.status.label()
    );
    if !d.tags.is_empty() {
        line.push_str(&format!(" · tags: {}", d.tags.join(", ")));
    }
    if let Some(parent) = v.parent_code() {
        line.push_str(&format!(" · adendo de {parent}"));
    }
    if d.archived {
        line.push_str(" · arquivado");
    }
    if let Some(s) = pr_summary(prs) {
        line.push_str(&format!(" · {}", s.label));
    }
    line
}

fn fold(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    text.nfkd().filter(char::is_ascii).collect::<String>().to_lowercase()
}

// ---------------------------------------------------------------------------
// Tool definitions
// ---------------------------------------------------------------------------

/// Only in the project whose repository is the Giano itself.
fn update_tools() -> Vec<Json> {
    vec![
        json!({
            "name": "preparar_build_giano",
            "description": "Prepara o build do app desktop do Giano a partir deste repositório: libera o executável em uso e diz o comando e a pasta do build. Use antes de compilar o Giano para o usuário testar.",
            "inputSchema": {"type": "object", "properties": {}},
        }),
        json!({
            "name": "reiniciar_giano",
            "description": "Depois de um build ok: pede ao Giano para fechar e abrir a versão nova, voltando a este chat. Não fecha nada na hora: quando a resposta terminar, o app pergunta ao usuário. Termine a resposta logo depois de chamar.",
            "inputSchema": {"type": "object", "properties": {
                "mensagem_ao_voltar": {"type": "string", "description": "Opcional: mensagem enviada a você neste chat quando o Giano novo abrir (ex.: o que conferir na versão nova)."},
            }},
        }),
    ]
}

fn tools() -> Vec<Json> {
    let s = |d: &str| json!({"type": "string", "description": d});
    let codigo = s("Código do item, ex.: MERC-12, MERC-12.1 ou só 12.");
    let codigos = json!({"type": "array", "items": {"type": "string"}, "description": "Códigos dos itens, ex.: [\"MERC-12\", \"MERC-14.1\"]."});
    let grupo = s("Grupo: G1, 1 ou o nome.");
    let colors = GROUP_COLORS.iter().map(|(_, l)| l.to_lowercase()).collect::<Vec<_>>().join(", ");
    let fields = || {
        let mut props = serde_json::Map::new();
        props.insert("titulo".into(), s("Título do item (em português)."));
        props.insert("tipo".into(), s(&format!("Tipo: {TYPE_VALUES}.")));
        props.insert("prioridade".into(), s(&format!("Prioridade: {PRIORITY_VALUES}.")));
        props.insert("dificuldade".into(), json!({"type": "integer", "minimum": 1, "maximum": 5, "description": "Dificuldade de 1 a 5."}));
        props.insert("status".into(), s(&format!("Status: {STATUS_VALUES}.")));
        props.insert("tags".into(), json!({"type": "array", "items": {"type": "string"}, "description": "Tags (substituem todas as atuais ao editar)."}));
        props.insert("corpo".into(), s("Descrição em Markdown (substitui a atual ao editar)."));
        props
    };
    let with = |mut props: serde_json::Map<String, Json>, extra: &[(&str, Json)]| {
        for (k, v) in extra {
            props.insert((*k).into(), v.clone());
        }
        Json::Object(props)
    };
    vec![
        json!({
            "name": "listar_itens",
            "description": "Lista os itens do projeto (uma linha por item: código, título, tipo, prioridade, dificuldade, status, tags). Sem filtros, a lista normal (sem arquivados).",
            "inputSchema": {"type": "object", "properties": {
                "status": {"type": "array", "items": {"type": "string"}, "description": format!("Só estes status: {STATUS_VALUES}.")},
                "tipo": s(&format!("Só este tipo: {TYPE_VALUES}.")),
                "tag": s("Só itens com esta tag."),
                "texto": s("Só itens com este texto no título, na descrição ou nas tags."),
                "arquivados": {"type": "boolean", "description": "true = lista os itens arquivados."},
            }},
            "annotations": {"readOnlyHint": true},
        }),
        json!({
            "name": "ver_item",
            "description": "O item completo em Markdown: campos, adendos, PRs e descrição.",
            "inputSchema": {"type": "object", "properties": {"codigo": codigo}, "required": ["codigo"]},
            "annotations": {"readOnlyHint": true},
        }),
        json!({
            "name": "criar_item",
            "description": "Cria um item. Padrões: tipo melhoria, prioridade media, dificuldade 3, status aberto.",
            "inputSchema": {"type": "object", "properties": Json::Object(fields()), "required": ["titulo"]},
        }),
        json!({
            "name": "editar_item",
            "description": "Altera só os campos informados de um item. Item arquivado não pode ser editado (restaure antes).",
            "inputSchema": {"type": "object", "properties": with(fields(), &[("codigo", codigo.clone())]), "required": ["codigo"]},
        }),
        json!({
            "name": "mudar_status",
            "description": "Muda o status de um ou vários itens (numa revisão só).",
            "inputSchema": {"type": "object", "properties": {"codigos": codigos, "status": s(&format!("Novo status: {STATUS_VALUES}."))}, "required": ["codigos", "status"]},
        }),
        json!({
            "name": "criar_adendo",
            "description": "Cria um adendo de um item (ajuste ou retorno de algo já feito), sem mexer no original. Padrões: tipo ajuste, e a prioridade, a dificuldade e as tags do original.",
            "inputSchema": {"type": "object", "properties": with(fields(), &[("codigo", s("Código do item original, ex.: MERC-12."))]), "required": ["codigo", "titulo"]},
        }),
        json!({
            "name": "arquivar",
            "description": "Arquiva itens: saem da lista e das exportações (nada se perde).",
            "inputSchema": {"type": "object", "properties": {"codigos": codigos}, "required": ["codigos"]},
        }),
        json!({
            "name": "restaurar",
            "description": "Restaura itens arquivados para a lista normal.",
            "inputSchema": {"type": "object", "properties": {"codigos": codigos}, "required": ["codigos"]},
        }),
        json!({
            "name": "listar_grupos",
            "description": "Lista os grupos de itens do projeto: código (G1...), nome, cor, status derivado, progresso, prioridade/dificuldade (auto = a maior dos itens), itens na ordem do grupo e descrição. Sem filtros, só os não arquivados.",
            "inputSchema": {"type": "object", "properties": {
                "arquivados": {"type": "boolean", "description": "true = lista os grupos arquivados."},
            }},
            "annotations": {"readOnlyHint": true},
        }),
        json!({
            "name": "ver_grupo",
            "description": "O grupo completo em Markdown: nome, cor, status derivado, progresso, prioridade/dificuldade (auto ou definidas), descrição, itens na ordem (código, título, status), PRs e chats do grupo.",
            "inputSchema": {"type": "object", "properties": {"grupo": grupo.clone()}, "required": ["grupo"]},
            "annotations": {"readOnlyHint": true},
        }),
        json!({
            "name": "editar_grupo",
            "description": "Altera só os campos informados de um grupo (não gera revisão). Dificuldade/prioridade \"auto\" (ou null) voltam ao automático: a maior dos itens.",
            "inputSchema": {"type": "object", "properties": {
                "grupo": grupo.clone(),
                "nome": s("Novo nome."),
                "cor": s(&format!("Cor: {colors}.")),
                "descricao": s("Objetivo/contexto do grupo, em Markdown (substitui a atual)."),
                "dificuldade": {"type": ["integer", "string", "null"], "description": "1 a 5, ou \"auto\"."},
                "prioridade": {"type": ["string", "null"], "description": format!("{PRIORITY_VALUES}, ou \"auto\".")},
            }, "required": ["grupo"]},
        }),
        json!({
            "name": "reordenar_grupo",
            "description": "Muda a ordem dos itens de um grupo: os `codigos` informados vão para o início, nessa ordem, e os demais seguem na ordem atual (para a ordem inteira, informe todos). Código que não é do grupo é recusado.",
            "inputSchema": {"type": "object", "properties": {"grupo": grupo.clone(), "codigos": codigos.clone()}, "required": ["grupo", "codigos"]},
        }),
        json!({
            "name": "arquivar_grupo",
            "description": "Arquiva um grupo (não gera revisão): sai da barra lateral, do filtro e da lista agrupada; os itens continuam na lista e no grupo. Grupo arquivado não recebe itens.",
            "inputSchema": {"type": "object", "properties": {"grupo": grupo.clone()}, "required": ["grupo"]},
        }),
        json!({
            "name": "restaurar_grupo",
            "description": "Restaura um grupo arquivado.",
            "inputSchema": {"type": "object", "properties": {"grupo": grupo.clone()}, "required": ["grupo"]},
        }),
        json!({
            "name": "excluir_grupo",
            "description": "Exclui um grupo: os itens saem do grupo (continuam na lista), os PRs do grupo são desvinculados e os chats do grupo ficam só no projeto. Não dá para desfazer: confirme com o usuário antes de chamar.",
            "inputSchema": {"type": "object", "properties": {"grupo": grupo.clone()}, "required": ["grupo"]},
            "annotations": {"destructiveHint": true},
        }),
        json!({
            "name": "criar_grupo",
            "description": "Cria um grupo de itens (não gera revisão). Um item fica em um grupo só. Sem cor, usa a próxima livre da paleta.",
            "inputSchema": {"type": "object", "properties": {
                "nome": s("Nome do grupo."),
                "cor": s(&format!("Cor: {colors}.")),
                "descricao": s("Objetivo/contexto do grupo, em Markdown."),
                "dificuldade": {"type": "integer", "minimum": 1, "maximum": 5, "description": "Opcional: sem ela, a maior dos itens."},
                "prioridade": s(&format!("Opcional ({PRIORITY_VALUES}): sem ela, a maior dos itens.")),
                "codigos": codigos.clone(),
                "mover": {"type": "boolean", "description": "true = move para este grupo itens que já estão em outro."},
            }, "required": ["nome"]},
        }),
        json!({
            "name": "adicionar_ao_grupo",
            "description": "Põe itens no fim de um grupo (ou em `posicao`), na ordem dada. Item que já está em outro grupo é recusado, a menos que mover = true.",
            "inputSchema": {"type": "object", "properties": {
                "grupo": grupo.clone(),
                "codigos": codigos.clone(),
                "mover": {"type": "boolean", "description": "true = move os itens que já estão em outro grupo."},
                "posicao": {"type": "integer", "minimum": 1, "description": "Opcional: posição (1 = início) onde os itens entram, em vez do fim."},
            }, "required": ["grupo", "codigos"]},
        }),
        json!({
            "name": "remover_do_grupo",
            "description": "Tira itens do grupo deles (continuam na lista).",
            "inputSchema": {"type": "object", "properties": {"codigos": codigos.clone()}, "required": ["codigos"]},
        }),
        json!({
            "name": "vincular_pr",
            "description": "Vincula um pull request aos itens (`codigos`) ou a um grupo (`grupo`: um PR para o grupo inteiro, que os itens do grupo passam a mostrar). Os que ainda não estavam feitos passam para Desenvolvido (não Concluído: o PR ainda pode voltar).",
            "inputSchema": {"type": "object", "properties": {
                "codigos": codigos.clone(),
                "grupo": s("Grupo do PR, em vez de `codigos`: G1, 1 ou o nome."),
                "url": s("Endereço do pull request (https://...)."),
                "manter_status": {"type": "boolean", "description": "true = só vincula, sem mudar o status."},
            }, "required": ["url"]},
        }),
        json!({
            "name": "desvincular_pr",
            "description": "Desvincula um pull request dos itens (`codigos`) ou de um grupo (`grupo`). Não muda o status dos itens. Um PR do grupo só sai pelo grupo.",
            "inputSchema": {"type": "object", "properties": {
                "codigos": codigos,
                "grupo": s("Grupo do PR, em vez de `codigos`: G1, 1 ou o nome."),
                "url": s("Endereço do pull request."),
            }, "required": ["url"]},
        }),
    ]
}
