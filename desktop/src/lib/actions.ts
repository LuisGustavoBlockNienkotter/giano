// Item actions shared by the keyboard shortcuts, the table and the detail panel.

import { api, errorMessage } from "./api";
import { store } from "./state.svelte";
import { groupItemsToDevelop, releaseFixPrompt, releaseFixTitle } from "./develop";
import type { ItemGroup, ItemView, ProjectChat, ReleaseResult, StatusValue } from "./types";

function readOnlyReason(item: ItemView | null): string | null {
  if (!store.pv) return "Nenhum projeto aberto.";
  if (store.pv.rev !== store.pv.latest_rev)
    return `Rev. ${store.pv.rev} de ${store.pv.latest_rev}: somente leitura. Volte à última revisão para editar.`;
  if (!store.pv.project.active) return "Projeto arquivado: somente leitura.";
  if (item?.data.archived) return `${item.code} está arquivado: restaure-o para a lista antes de editar.`;
  return null;
}

function refuse(item: ItemView | null): boolean {
  const reason = readOnlyReason(item);
  if (reason) store.toast(reason, "info");
  return !!reason;
}

export function newItem() {
  if (refuse(null) || !store.pv) return;
  store.editor = { mode: "new", projectId: store.pv.project.id };
}

/** "Novo item" of a group's screen (GIANO-18): created, then put in the group. */
export function newItemInGroup(groupId: number) {
  if (refuse(null) || !store.pv) return;
  store.editor = { mode: "new", projectId: store.pv.project.id, groupId };
}

export function editItem(item: ItemView) {
  if (readOnlyReason(item)) {
    store.editor = { mode: "view", item };
    return;
  }
  store.editor = { mode: "edit", item };
}

export function newAddendum(item: ItemView) {
  if (!store.pv) return;
  if (store.pv.rev !== store.pv.latest_rev || !store.pv.project.active) {
    refuse(null);
    return;
  }
  const original = item.is_addendum
    ? (store.pv.items.find((v) => v.number === item.number && v.addendum === 0) ?? null)
    : item;
  store.editor = { mode: "addendum", base: item, original };
}

/** After a change (the list was already patched in place by the command, GIANO-15.3): keep
 * `selectId` selected. */
function keepSelected(selectId: number | null) {
  if (selectId != null) store.selectedItemId = selectId;
}

export async function deleteItem(item: ItemView) {
  if (refuse(null)) return;
  const ok = await store.confirm(
    `Excluir ${item.code} — ${item.data.title}?\n\nA exclusão gera uma nova revisão; o item continua visível nas revisões anteriores.`,
    { title: "Excluir item", confirmLabel: "Excluir", danger: true },
  );
  if (!ok) return;
  try {
    const rev = await api.deleteItem(item.item_id);
    store.toast(`${item.code} excluído (Rev. ${rev}).`);
  } catch (e) {
    store.toast(errorMessage(e), "error");
  }
}

/** Archive the items, or restore them when they are archived (all of them must be in the same
 * state: the list and the archive are separate views). One revision, all or nothing. An item
 * that leaves the view moves the selection to its neighbour (ItemsView). */
export async function toggleArchive(items: ItemView[]): Promise<boolean> {
  if (!items.length || refuse(null)) return false;
  const archived = !items[0].data.archived;
  const todo = items.filter((i) => i.data.archived !== archived);
  const run = () => api.setArchivedMany(todo.map((i) => i.item_id), archived);
  const changed =
    todo.length > 1
      ? await store.withBusy(archived ? "Arquivando…" : "Restaurando…", run)
      : await run().catch((e) => {
          store.toast(errorMessage(e), "error");
          return null;
        });
  if (!changed?.length) return false;
  const rev = changed[0].rev_start;
  store.toast(
    changed.length === 1
      ? `${changed[0].code} ${archived ? "arquivado" : "restaurado à lista"} (Rev. ${rev}).`
      : `${changed.length} itens ${archived ? "arquivados" : "restaurados à lista"} (Rev. ${rev}).`,
  );
  return true;
}

/** One revision for all the items that change (or into the open revision); all or nothing. */
export async function setStatus(items: ItemView[], status: StatusValue, repoCheck = false): Promise<boolean> {
  if (refuse(items.find((i) => i.data.archived) ?? null)) return false;
  const todo = items.filter((i) => i.data.status !== status);
  if (!todo.length) {
    store.toast(`Já ${items.length === 1 ? "está" : "estão"} como ${store.statusLabel(status)}.`, "info");
    return false;
  }
  const label = store.statusLabel(status);
  const run = () => api.setStatusMany(todo.map((i) => i.item_id), status, repoCheck);
  const changed = todo.length > 1 ? await store.withBusy(`Mudando o status para ${label}…`, run) : await run().catch((e) => {
    store.toast(errorMessage(e), "error");
    return null;
  });
  if (!changed) return false;
  store.toast(
    changed.length === 1
      ? `${changed[0].code}: status → ${label} (Rev. ${changed[0].rev_start}).`
      : `${changed.length} itens → ${label} (Rev. ${changed[0].rev_start}).`,
  );
  keepSelected(items.length === 1 ? items[0].item_id : store.selectedItemId);
  return true;
}

/** Set (`YYYY-MM-DD`) or clear (null) the control date. Not versioned: no revision, so the
 * views are patched in place instead of reloading the list. */
export async function setControlDate(item: ItemView, day: string | null): Promise<boolean> {
  if (!store.pv?.project.active) {
    store.toast("Projeto arquivado: somente leitura.", "info");
    return false;
  }
  try {
    const views = await api.setControlDate([item.item_id], day);
    for (const v of views) {
      const local = store.pv?.items.find((x) => x.item_id === v.item_id);
      if (local) local.control_date = v.control_date;
    }
    return true;
  } catch (e) {
    store.toast(errorMessage(e), "error");
    return false;
  }
}

/** Link a pull request to items. The ones not done yet move to "Desenvolvido" (one revision);
 * the list is patched with them and the PRs. */
export async function linkPr(items: ItemView[], url: string): Promise<boolean> {
  if (!items.length || items.some((v) => refuse(v))) return false;
  try {
    const r = await api.linkPr(items.map((v) => v.item_id), url);
    const parts: string[] = [];
    if (r.linked.length) parts.push(`PR ${r.label} vinculado a ${r.linked.map((v) => v.code).join(", ")}`);
    if (r.changed.length) parts.push(`${r.changed.map((v) => v.code).join(", ")} → Desenvolvido`);
    if (r.already.length && !r.linked.length) parts.push(`Esse PR já estava vinculado`);
    store.toast(parts.join(" · ") + ".");
    keepSelected(items.length === 1 ? items[0].item_id : store.selectedItemId);
    return true;
  } catch (e) {
    store.toast(errorMessage(e), "error");
    return false;
  }
}

/** Remove a pull request from an item (the status does not change; no revision). */
export async function unlinkPr(item: ItemView, url: string): Promise<void> {
  if (!store.pv?.project.active) {
    store.toast("Projeto arquivado: somente leitura.", "info");
    return;
  }
  try {
    await api.unlinkPr(item.item_id, url); // the list's PRs are patched
  } catch (e) {
    store.toast(errorMessage(e), "error");
  }
}

/** Take items to the project's chat (the chat last open there), as cited items. */
export function citeInChat(items: ItemView[]) {
  if (!items.length) return;
  store.chatCite = items.map((v) => v.item_id);
  store.view = "chat";
}

/** Why a new chat can't start in the project on this computer (no repository folder, or no
 * Claude Code), shown as an error; null when it can. */
async function chatRefusal(projectId: number): Promise<string | null> {
  try {
    const repo = await api.repoInfo(projectId);
    return !repo.path
      ? "Este projeto não tem pasta do repositório neste computador: vincule-a na tela do repositório antes de desenvolver no chat."
      : !repo.path_exists
        ? `A pasta do repositório (${repo.path}) não existe neste computador.`
        : !repo.claude
          ? "O Claude Code não foi encontrado neste computador."
          : null;
  } catch (e) {
    return errorMessage(e);
  }
}

/** "Desenvolver em novo chat": a new chat of the project, sent with the item and a prompt to
 * develop it in a new branch (the chat screen does it, `store.chatDevelop`). Refused when
 * this computer has no repository folder or no Claude Code for the project. */
export async function developInChat(item: ItemView) {
  if (refuse(item) || !store.pv) return;
  const projectId = store.pv.project.id;
  const reason = await chatRefusal(projectId);
  if (reason) return store.toast(reason, "error");
  if (store.projectId !== projectId) return;
  store.lastChat = { ...store.lastChat, [projectId]: null };
  store.chatDevelop = { projectId, itemId: item.item_id, groupId: null };
  store.view = "chat";
}

/** "Desenvolver grupo" (GIANO-18.2): a new chat named after the group and linked to it, sent
 * with the group's items still to do (in its order) and a prompt for one branch and ONE pull
 * request linked to the group. */
export async function developGroupInChat(group: ItemGroup) {
  if (refuse(null) || !store.pv) return;
  const projectId = store.pv.project.id;
  if (!groupItemsToDevelop(group, store.itemsById).length) {
    return store.toast(
      group.members.length ? `Nenhum item a desenvolver em ${group.code}: estão todos concluídos, descartados ou arquivados.` : `O grupo ${group.code} não tem itens.`,
      "info",
    );
  }
  const reason = await chatRefusal(projectId);
  if (reason) return store.toast(reason, "error");
  if (store.projectId !== projectId) return;
  store.lastChat = { ...store.lastChat, [projectId]: null };
  store.chatDevelop = { projectId, itemId: null, groupId: group.id };
  store.view = "chat";
}

/** Open one of the project's chats (the chat screen opens the last one of the project). */
export function openChat(chat: ProjectChat) {
  if (!chat.local) return store.toast(`Este chat é do computador ${chat.computer}: a conversa só existe lá.`, "info");
  store.lastChat = { ...store.lastChat, [chat.project_id]: chat.id };
  store.view = "chat";
}

/** Link a pull request to a group (GIANO-18.2): its items show it; those not done yet move to
 * "Desenvolvido" (one revision). */
export async function linkGroupPr(group: ItemGroup, url: string): Promise<boolean> {
  if (refuse(null)) return false;
  try {
    const r = await api.linkGroupPr(group.id, url);
    if (r.already) {
      store.toast(`Esse PR já estava vinculado a ${group.code}.`, "info");
      return true;
    }
    const moved = r.changed.length ? ` · ${r.changed.map((v) => v.code).join(", ")} → Desenvolvido` : "";
    store.toast(`PR ${r.label} vinculado ao grupo ${group.code}${moved}.`);
    return true;
  } catch (e) {
    store.toast(errorMessage(e), "error");
    return false;
  }
}

/** Remove a pull request from a group (the items' status does not change; no revision). */
export async function unlinkGroupPr(group: ItemGroup, url: string): Promise<void> {
  if (refuse(null)) return;
  try {
    await api.unlinkGroupPr(group.id, url);
  } catch (e) {
    store.toast(errorMessage(e), "error");
  }
}

export async function copyItemMarkdown(item: ItemView) {
  try {
    const md = await api.itemMarkdown(item.item_id, store.pv?.rev === store.pv?.latest_rev ? null : (store.pv?.rev ?? null));
    await navigator.clipboard.writeText(md);
    store.toast(`${item.code} copiado como Markdown.`);
  } catch (e) {
    store.toast(errorMessage(e), "error");
  }
}

export { readOnlyReason };

/** Number of a pull request from its URL (`.../pull/16` -> `#16`), or null. */
export function prNumber(url: string): string | null {
  const m = /\/(\d+)\/?$/.exec(url.trim());
  return m ? `#${m[1]}` : null;
}

async function copyText(text: string, what: string) {
  try {
    await navigator.clipboard.writeText(text);
    store.toast(`${what} copiado.`);
  } catch (e) {
    store.toast(errorMessage(e), "error");
  }
}

/** Right click on the link of a linked PR (GIANO-16): open, copy the link or the number. */
export function prContextMenu(e: MouseEvent, url: string) {
  const number = prNumber(url);
  store.showContextMenu(e, [
    { label: "Abrir no navegador", run: () => api.openUrl(url).catch((err) => store.toast(errorMessage(err), "error")) },
    { label: "Copiar link", run: () => copyText(url, "Link do PR") },
    ...(number ? [{ label: `Copiar número (${number})`, run: () => copyText(number, "Número do PR") }] : []),
  ]);
}

// -- new version: following the release workflow (GIANO-31) ----------------------------

/** How often GitHub is asked about the run, and for how long at most (the build takes ~10 min). */
const RELEASE_CI_MS = 20_000;
const RELEASE_CI_MAX_MS = 90 * 60_000;
/** Failures of `gh` in a row before giving up (no gh, not logged in, offline). */
const RELEASE_CI_ERRORS = 3;

/** Follow the release workflow of the version just pushed (`gh run list/view`, no database).
 * When it ends: success offers to update this Giano to the new version at once (build from
 * the repository + restart); a failure offers a chat of the project to fix it, with what
 * failed and the end of the log in the prompt. */
export function watchRelease(r: ReleaseResult, projectCode: string | null) {
  const sha = r.sha;
  store.releaseWatch = { version: r.version, tag: r.tag, commit: r.commit, sha, projectCode, run: null, error: null, done: false };
  const started = Date.now();
  let errors = 0;
  const current = () => (store.releaseWatch?.sha === sha ? store.releaseWatch : null);
  const tick = async () => {
    let w = current();
    if (!w || w.done) return;
    try {
      const run = await api.releaseCi(sha);
      errors = 0;
      w = current();
      if (!w) return;
      store.releaseWatch = { ...w, run, error: null, done: run?.status === "completed" };
      if (run?.status === "completed") return void releaseFinished();
    } catch (e) {
      errors += 1;
      w = current();
      if (!w) return;
      const done = errors >= RELEASE_CI_ERRORS;
      store.releaseWatch = { ...w, error: errorMessage(e), done };
      if (done) return store.toast(`Não foi possível acompanhar o workflow da versão ${w.version}: ${errorMessage(e)}`, "error");
    }
    if (Date.now() - started > RELEASE_CI_MAX_MS) {
      const last = current();
      if (last) store.releaseWatch = { ...last, done: true, error: "O workflow demorou demais: acompanhe-o pelo GitHub." };
      return;
    }
    setTimeout(() => void tick(), RELEASE_CI_MS);
  };
  setTimeout(() => void tick(), 5_000);
}

async function releaseFinished() {
  const w = store.releaseWatch;
  if (!w?.run) return;
  const project = store.projects.find((p) => p.code === w.projectCode) ?? null;
  if (w.run.conclusion === "success") {
    if (!project) return store.toast(`Release ${w.tag} publicada pelo GitHub.`);
    const ok = await store.confirm(
      `O GitHub publicou a release ${w.tag}. Atualizar este Giano para a versão ${w.version} agora? Ele é compilado a partir do repositório (alguns minutos, na tela Repositório de ${project.code}) e reinicia no fim, se você confirmar.`,
      { title: `Versão ${w.version} publicada`, confirmLabel: "Atualizar agora", cancelLabel: "Depois" },
    );
    if (!ok) return;
    if (store.projectId !== project.id) await store.selectProject(project.id);
    store.view = "repo";
    await store.buildGiano(project.id);
    return;
  }
  const failed = w.run.failed.length ? ` (${w.run.failed.join("; ")})` : "";
  if (!project) return store.toast(`O workflow da release ${w.tag} falhou${failed}: ${w.run.url}`, "error");
  const ok = await store.confirm(
    `O workflow da release ${w.tag} terminou com "${w.run.conclusion ?? "erro"}"${failed}. Abrir um chat novo do projeto ${project.code} para corrigir? O Claude recebe o que falhou e o final do log.`,
    { title: `A versão ${w.version} falhou no CI`, confirmLabel: "Corrigir no chat", cancelLabel: "Fechar" },
  );
  if (ok) await fixReleaseInChat(project.id);
}

/** A new chat of the project that fixes the failed release workflow (GIANO-31). */
export async function fixReleaseInChat(projectId: number) {
  const w = store.releaseWatch;
  if (!w?.run) return;
  const reason = await chatRefusal(projectId);
  if (reason) return store.toast(reason, "error");
  if (store.projectId !== projectId) await store.selectProject(projectId);
  const failed = { version: w.version, tag: w.tag, commit: w.commit, run: w.run };
  store.lastChat = { ...store.lastChat, [projectId]: null };
  store.chatDevelop = { projectId, itemId: null, groupId: null, prompt: releaseFixPrompt(failed), title: releaseFixTitle(failed) };
  store.view = "chat";
}

// -- merged pull request: conclude its items (GIANO-32) ----------------------------------

/** The items that show the pull request `url` (their own or their group's) and are still to
 * conclude: not archived, not done, not discarded. */
export function itemsToConcludeByPr(url: string): ItemView[] {
  const pv = store.pv;
  if (!pv) return [];
  return pv.items.filter(
    (v) =>
      !v.data.archived &&
      v.data.status !== "done" &&
      v.data.status !== "discarded" &&
      (pv.prs[v.item_id] ?? []).some((p) => p.url === url),
  );
}

/** "Concluir itens" of a merged PR: every item that shows it moves to Concluído, in one batch
 * (the project's open revision). Only on the user's click: reading the PR status never changes
 * an item. */
export async function concludeItemsOfPr(url: string, label: string): Promise<boolean> {
  const items = itemsToConcludeByPr(url);
  if (!items.length) {
    store.toast(`Os itens do PR ${label} já estão concluídos, descartados ou arquivados.`, "info");
    return false;
  }
  const codes = items.map((v) => v.code).join(", ");
  const ok = await store.confirm(
    `O PR ${label} teve o merge feito. Mudar para ${store.statusLabel("done")} ${items.length === 1 ? "o item" : `os ${items.length} itens`} com ele vinculado (${codes})?`,
    { title: "Concluir itens do PR", confirmLabel: `Concluir ${items.length === 1 ? "item" : `${items.length} itens`}` },
  );
  return ok && setStatus(items, "done");
}
