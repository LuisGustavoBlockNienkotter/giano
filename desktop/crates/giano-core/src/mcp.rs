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
                let all = items.list_items(self.project_id, None, Archived::Any)?;
                let list: Vec<String> = groups
                    .list(self.project_id)?
                    .iter()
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
                Ok(Json::String(if list.is_empty() { "Nenhum grupo.".into() } else { list.join("\n") }))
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
                let r = self.g.groups().add(group.id, &ids, args["mover"].as_bool().unwrap_or(false))?;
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
            "description": "Lista os grupos de itens do projeto: código (G1...), nome, cor, status derivado, progresso, prioridade/dificuldade (auto = a maior dos itens), itens na ordem do grupo e descrição.",
            "inputSchema": {"type": "object", "properties": {}},
            "annotations": {"readOnlyHint": true},
        }),
        json!({
            "name": "criar_grupo",
            "description": "Cria um grupo de itens (não gera revisão). Um item fica em um grupo só. Sem cor, usa a próxima livre da paleta.",
            "inputSchema": {"type": "object", "properties": {
                "nome": s("Nome do grupo."),
                "cor": s(&format!("Cor: {}.", GROUP_COLORS.iter().map(|(_, l)| l.to_lowercase()).collect::<Vec<_>>().join(", "))),
                "descricao": s("Objetivo/contexto do grupo, em Markdown."),
                "dificuldade": {"type": "integer", "minimum": 1, "maximum": 5, "description": "Opcional: sem ela, a maior dos itens."},
                "prioridade": s(&format!("Opcional ({PRIORITY_VALUES}): sem ela, a maior dos itens.")),
                "codigos": codigos.clone(),
                "mover": {"type": "boolean", "description": "true = move para este grupo itens que já estão em outro."},
            }, "required": ["nome"]},
        }),
        json!({
            "name": "adicionar_ao_grupo",
            "description": "Põe itens no fim de um grupo, na ordem dada. Item que já está em outro grupo é recusado, a menos que mover = true.",
            "inputSchema": {"type": "object", "properties": {
                "grupo": s("Grupo: G1, 1 ou o nome."),
                "codigos": codigos.clone(),
                "mover": {"type": "boolean", "description": "true = move os itens que já estão em outro grupo."},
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
                "codigos": codigos,
                "grupo": s("Grupo do PR, em vez de `codigos`: G1, 1 ou o nome."),
                "url": s("Endereço do pull request (https://...)."),
                "manter_status": {"type": "boolean", "description": "true = só vincula, sem mudar o status."},
            }, "required": ["url"]},
        }),
    ]
}
