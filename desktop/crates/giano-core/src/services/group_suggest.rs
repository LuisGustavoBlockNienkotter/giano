//! "Sugerir grupos" (GIANO-18.4): Claude Code (`claude -p`, read-only tools) proposes groups
//! of the open items not yet in a group, by theme, tags and the files they touch. Nothing is
//! created here: the user reviews each proposal (name, items) and accepts it in the app, which
//! creates the group with `GroupService::create`.
//!
//! Like "Atualizar e verificar", the slow part (`suggest`: Claude, minutes) needs no database:
//! `plan` (database) → `suggest` (no database) → the user accepts (`create_group`).

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use serde::Serialize;
use serde_json::{json, Value as Json};

use crate::claude_cli;
use crate::config;
use crate::db::{groups as groups_repo, projects as projects_repo};
use crate::domain::{ItemGroup, ItemKey, ItemStatus, ItemView, Project};
use crate::error::{Error, Result};
use crate::services::items::Archived;
use crate::services::repo::parse_code;

/// Characters of an item's description sent to Claude.
const BODY_CHARS: usize = 500;
/// A group's name is cut to this.
const NAME_CHARS: usize = 60;

/// What a suggestion needs: the project, the items to group, the groups that already exist
/// and the folder Claude runs in.
#[derive(Debug, Clone)]
pub struct SuggestPlan {
    pub project: Project,
    /// The project's repository on this computer, else a temporary folder (no files to read).
    pub cwd: PathBuf,
    pub has_repo: bool,
    /// Open items (not archived, not done, not discarded) not in any group.
    pub items: Vec<ItemView>,
    /// Groups not archived (Claude avoids repeating them).
    pub groups: Vec<ItemGroup>,
}

/// One group proposed by Claude.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GroupSuggestion {
    pub name: String,
    pub description: String,
    /// Why these items go together.
    pub reason: String,
    /// In the order Claude gave (the order to develop them).
    pub item_ids: Vec<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GroupSuggestions {
    pub summary: String,
    pub groups: Vec<GroupSuggestion>,
    pub cost_usd: Option<f64>,
}

impl<'g> super::groups::GroupService<'g> {
    /// Read what `suggest` needs. Refused when there are fewer than two items to group.
    pub fn suggest_plan(&self, project_id: i64) -> Result<SuggestPlan> {
        let g = self.g;
        let project =
            projects_repo::get(&g.db, project_id)?.ok_or_else(|| Error::validation("Projeto não encontrado."))?;
        if !project.active {
            return Err(Error::validation("Projeto arquivado: somente leitura."));
        }
        let groups = groups_repo::for_project(&g.db, project_id)?;
        let grouped: HashSet<i64> = groups.iter().flat_map(|gr| gr.item_ids()).collect();
        let items: Vec<ItemView> = g
            .items()
            .list_items(project_id, None, Archived::No)?
            .into_iter()
            .filter(|v| !matches!(v.data.status, ItemStatus::Done | ItemStatus::Discarded))
            .filter(|v| !grouped.contains(&v.item_id))
            .collect();
        if items.len() < 2 {
            return Err(Error::validation(
                "Não há itens em aberto fora de grupos suficientes para sugerir grupos (são precisos ao menos dois).",
            ));
        }
        let repo = config::repo_path(&project.code)?.filter(|p| p.is_dir());
        let has_repo = repo.is_some();
        let cwd = repo.unwrap_or_else(std::env::temp_dir);
        Ok(SuggestPlan { project, cwd, has_repo, items, groups: groups.into_iter().filter(|g| !g.archived).collect() })
    }
}

/// Ask Claude (no database held). `cancel` stops it.
pub fn suggest(plan: &SuggestPlan, cancel: Option<&AtomicBool>) -> Result<GroupSuggestions> {
    let exe = claude_cli::find().ok_or_else(|| Error::validation(claude_cli::not_found_message()))?;
    let answer = claude_cli::run(&exe, Path::new(&plan.cwd), &build_prompt(plan), &answer_schema(), cancel)?;
    let (summary, groups) = interpret(&answer.json, plan);
    Ok(GroupSuggestions { summary, groups, cost_usd: answer.cost_usd })
}

fn cut(text: &str, max: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= max {
        return text;
    }
    let mut t: String = text.chars().take(max).collect();
    t.push_str(" […]");
    t
}

/// The request to Claude (pt-BR).
pub fn build_prompt(plan: &SuggestPlan) -> String {
    let p = &plan.project;
    let code = &p.code;
    let mut s = String::new();
    s.push_str(&format!(
        "Você ajuda a organizar a lista de melhorias do projeto {code} ({}) no Giano. Proponha GRUPOS \
         de itens que faça sentido desenvolver juntos (numa branch e num pull request só): mesmo tema, \
         mesma tela ou funcionalidade, mesmas tags, ou que mexem nos mesmos arquivos.\n\n",
        p.name
    ));
    s.push_str("## Regras\n");
    s.push_str("- NÃO altere nada: não edite arquivos, não rode comandos que mudem o repositório e não use o comando `giano`. Apenas leia.\n");
    if plan.has_repo {
        s.push_str("- Você está no repositório do projeto: leia o código quando precisar descobrir quais arquivos cada item toca.\n");
    } else {
        s.push_str("- Não há repositório disponível: agrupe pelo conteúdo dos itens (tema, tags, telas citadas).\n");
    }
    s.push_str(&format!(
        "- Use só os itens da lista abaixo, citados pelo código exato (ex.: {code}-12 ou {code}-12.1). Cada item entra em no máximo um grupo; deixe de fora o que não combina com nenhum outro.\n\
         - Cada grupo tem ao menos 2 itens, de preferência até 6. Liste os itens na ordem em que faz sentido desenvolvê-los.\n\
         - \"nome\": curto (até ~40 caracteres), em português, dizendo o assunto do grupo. Não repita um grupo que já existe.\n\
         - \"descricao\": uma ou duas frases com o objetivo do grupo. \"motivo\": por que esses itens andam juntos.\n\
         - \"resumo\": uma ou duas frases sobre os agrupamentos propostos.\n\n"
    ));
    if !p.description.trim().is_empty() {
        s.push_str(&format!("## Contexto do projeto\n{}\n\n", cut(&p.description, 3000)));
    }
    if !plan.groups.is_empty() {
        s.push_str("## Grupos que já existem (não os repita)\n");
        for g in &plan.groups {
            s.push_str(&format!("- {} {}\n", g.code, g.name));
        }
        s.push('\n');
    }
    s.push_str("## Itens em aberto fora de grupos\n");
    for v in &plan.items {
        let d = &v.data;
        let tags = if d.tags.is_empty() {
            String::new()
        } else {
            format!(" · tags: {}", d.tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" "))
        };
        s.push_str(&format!(
            "- {} — {} ({} · prioridade {} · dificuldade {}/5 · {}{tags})\n",
            v.code(),
            d.title,
            d.kind.label(),
            d.priority.label(),
            d.difficulty,
            d.status.label()
        ));
        if !d.body.trim().is_empty() {
            s.push_str(&format!("  {}\n", cut(&d.body, BODY_CHARS)));
        }
    }
    s
}

pub fn answer_schema() -> Json {
    json!({
        "type": "object",
        "properties": {
            "resumo": { "type": "string" },
            "grupos": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "nome": { "type": "string" },
                        "descricao": { "type": "string" },
                        "motivo": { "type": "string" },
                        "itens": { "type": "array", "items": { "type": "string" } }
                    },
                    "required": ["nome", "itens"]
                }
            }
        },
        "required": ["resumo", "grupos"]
    })
}

/// The answer, checked against the plan: unknown codes are dropped, an item goes into the first
/// group that has it, a group needs a name and at least two items.
pub fn interpret(answer: &Json, plan: &SuggestPlan) -> (String, Vec<GroupSuggestion>) {
    let by_key: BTreeMap<ItemKey, &ItemView> = plan.items.iter().map(|v| (v.key(), v)).collect();
    let text = |v: &Json, k: &str| v.get(k).and_then(Json::as_str).map(str::trim).unwrap_or("").to_string();
    let mut used = HashSet::new();
    let mut groups = Vec::new();
    for entry in answer.get("grupos").and_then(Json::as_array).into_iter().flatten() {
        let name = cut(&text(entry, "nome"), NAME_CHARS);
        if name.is_empty() {
            continue;
        }
        let mut item_ids = Vec::new();
        for c in entry.get("itens").and_then(Json::as_array).into_iter().flatten().filter_map(Json::as_str) {
            let Some(v) = parse_code(c, &plan.project.code).and_then(|k| by_key.get(&k)) else { continue };
            if used.insert(v.item_id) {
                item_ids.push(v.item_id);
            }
        }
        if item_ids.len() < 2 {
            for id in &item_ids {
                used.remove(id);
            }
            continue;
        }
        groups.push(GroupSuggestion {
            name,
            description: text(entry, "descricao"),
            reason: text(entry, "motivo"),
            item_ids,
        });
    }
    (text(answer, "resumo"), groups)
}
