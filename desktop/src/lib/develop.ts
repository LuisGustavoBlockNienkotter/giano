// "Desenvolver em novo chat" (GIANO-3): the message that starts a chat developing an item.
// The item's content goes along as a cited item (`<giano-itens>`), so the text only says
// what to do with it: a new branch first, the status, the tests, the pull request.
// "Desenvolver grupo" (GIANO-18.2): the same for every item of a group, in the group's order,
// with ONE pull request linked to the group.

import type { CiRun, ItemGroup, ItemView } from "./types";

/** Lowercase ASCII words joined by `-`. */
function slug(s: string): string {
  return s
    .normalize("NFD")
    .replace(/[̀-ͯ]/g, "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
}

/** `<prefix>-<words of the title>`, at most ~50 characters. */
function branch(prefix: string, title: string): string {
  const code = slug(prefix);
  let words = "";
  for (const word of slug(title).split("-").filter(Boolean)) {
    const next = words ? `${words}-${word}` : word;
    if (code.length + 1 + next.length > 50) break;
    words = next;
  }
  return words ? `${code}-${words}` : code;
}

/** Branch for the item: `giano-3-desenvolver-em-novo-chat` (code + title, ASCII, short). */
export function branchName(item: ItemView): string {
  return branch(item.code, item.data.title);
}

/** Branch for a group: `giano-g2-checkout-novo` (project code, group number and name). */
export function groupBranchName(group: ItemGroup, projectCode: string): string {
  return branch(`${projectCode}-g${group.number}`, group.name);
}

/** Name of the chat: the item's code and title. */
export function developTitle(item: ItemView): string {
  return `${item.code} — ${item.data.title}`;
}

/** The first step of both prompts: a new branch from the updated main branch. */
function branchStep(name: string): string {
  return `1. Antes de alterar qualquer arquivo, crie uma branch nova a partir da \`main\` atualizada (ou da branch principal do repositório, se não for \`main\`): \`git checkout main\`, \`git pull\` e \`git checkout -b ${name}\`. Nunca desenvolva direto na \`main\` nem na branch em que o repositório estiver. Se houver alterações não commitadas, pare e me pergunte o que fazer.`;
}

export function developPrompt(item: ItemView): string {
  const code = item.code;
  return [
    `Desenvolva o ${code} (conteúdo abaixo).`,
    "",
    branchStep(branchName(item)),
    `2. Mude o status do ${code} para "Em desenvolvimento" com a ferramenta mudar_status do Giano.`,
    "3. Implemente seguindo as convenções do projeto (CLAUDE.md) e rode os testes.",
    `4. Faça o commit na branch. Ao abrir o pull request, vincule-o ao ${code} com vincular_pr.`,
  ].join("\n");
}

/** The items of a group still to develop, in the group's order: not archived, not done, not
 * discarded. */
export function groupItemsToDevelop(group: ItemGroup, byId: Map<number, ItemView>): ItemView[] {
  return group.members
    .map((m) => byId.get(m.item_id))
    .filter((v): v is ItemView => !!v && !v.data.archived && v.data.status !== "done" && v.data.status !== "discarded");
}

/** The message of "Desenvolver grupo": the group's goal, its items in order (cited along with
 * it), one branch and ONE pull request linked to the group. */
export function developGroupPrompt(group: ItemGroup, projectCode: string, items: ItemView[]): string {
  const codes = items.map((v) => v.code).join(", ");
  const lines = [
    `Desenvolva o grupo ${group.code} — ${group.name}: ${items.length === 1 ? "o item citado abaixo" : `os ${items.length} itens citados abaixo, nesta ordem`} (${codes}).`,
  ];
  if (group.description.trim()) lines.push("", "Objetivo e contexto do grupo:", "", group.description.trim());
  lines.push(
    "",
    branchStep(groupBranchName(group, projectCode)),
    `2. Mude o status de ${codes} para "Em desenvolvimento" com a ferramenta mudar_status do Giano.`,
    "3. Implemente os itens na ordem do grupo, seguindo as convenções do projeto (CLAUDE.md), e rode os testes.",
    `4. Faça os commits nessa mesma branch e abra UM pull request só, com todas as alterações do grupo. Ao abri-lo, vincule-o ao grupo com vincular_pr usando \`grupo: "${group.code}"\` (não item a item): os itens do grupo passam a mostrá-lo.`,
  );
  return lines.join("\n");
}

/** Name of the chat that develops a group: the group's name. */
export function developGroupTitle(group: ItemGroup): string {
  return group.name;
}

/** What a release whose workflow failed knows (GIANO-31). */
export interface FailedRelease {
  version: string;
  tag: string;
  commit: string;
  run: CiRun;
}

/** Name of the chat that fixes a failed release workflow. */
export function releaseFixTitle(r: FailedRelease): string {
  return `CI da versão ${r.version}`;
}

/** The message of "Corrigir no chat" when the release workflow of a version fails (GIANO-31):
 * what failed, the end of its log and how to fix it (a new branch and a pull request; the tag
 * stays where it is). */
export function releaseFixPrompt(r: FailedRelease): string {
  const how = r.run.conclusion ? ` (${r.run.conclusion})` : "";
  const lines = [
    `O workflow de release (\`.github/workflows/release.yml\`) da versão ${r.version} (tag \`${r.tag}\`, commit \`${r.commit}\`) falhou no GitHub Actions${how}: ${r.run.url}`,
  ];
  if (r.run.failed.length) lines.push("", `Falhou: ${r.run.failed.join("; ")}.`);
  if (r.run.log) lines.push("", "Final do log das etapas que falharam:", "", "````text", r.run.log, "````");
  lines.push(
    "",
    `1. Descubra a causa (o log completo: \`gh run view ${r.run.id} --log-failed\`).`,
    branchStep(`corrigir-release-${r.tag.replace(/\./g, "-")}`).replace(/^1\. /, "2. "),
    "3. Corrija seguindo as convenções do projeto (CLAUDE.md), rode os testes, faça o commit e abra um pull request com a correção.",
    `4. Não mova nem apague a tag \`${r.tag}\` sem me perguntar: depois do merge, a correção sai numa versão nova (Configurações → Versão).`,
  );
  return lines.join("\n");
}
