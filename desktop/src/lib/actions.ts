// Item actions shared by the keyboard shortcuts, the table and the detail panel.

import { api, errorMessage } from "./api";
import { store } from "./state.svelte";
import type { ItemView, StatusValue } from "./types";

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

/** After a change: reload the list and keep `selectId` selected. */
async function reload(selectId: number | null) {
  await store.loadProject();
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
    await reload(null);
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
  await store.loadProject();
  return true;
}

/** One revision for all the items that change (or into the open revision); all or nothing. */
export async function setStatus(items: ItemView[], status: StatusValue): Promise<boolean> {
  if (refuse(items.find((i) => i.data.archived) ?? null)) return false;
  const todo = items.filter((i) => i.data.status !== status);
  if (!todo.length) {
    store.toast(`Já ${items.length === 1 ? "está" : "estão"} como ${store.statusLabel(status)}.`, "info");
    return false;
  }
  const label = store.statusLabel(status);
  const run = () => api.setStatusMany(todo.map((i) => i.item_id), status);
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
  await reload(items.length === 1 ? items[0].item_id : store.selectedItemId);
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

/** Link a pull request to items. The ones not done yet move to "Desenvolvido" (one revision),
 * so the list is reloaded. */
export async function linkPr(items: ItemView[], url: string): Promise<boolean> {
  if (!items.length || items.some((v) => refuse(v))) return false;
  try {
    const r = await api.linkPr(items.map((v) => v.item_id), url);
    const parts: string[] = [];
    if (r.linked.length) parts.push(`PR ${r.label} vinculado a ${r.linked.map((v) => v.code).join(", ")}`);
    if (r.changed.length) parts.push(`${r.changed.map((v) => v.code).join(", ")} → Desenvolvido`);
    if (r.already.length && !r.linked.length) parts.push(`Esse PR já estava vinculado`);
    store.toast(parts.join(" · ") + ".");
    await reload(items.length === 1 ? items[0].item_id : store.selectedItemId);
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
    await api.unlinkPr(item.item_id, url);
    if (store.pv) {
      const left = (store.pv.prs[item.item_id] ?? []).filter((p) => p.url !== url);
      store.pv.prs = { ...store.pv.prs, [item.item_id]: left };
    }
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

/** "Desenvolver em novo chat": a new chat of the project, sent with the item and a prompt to
 * develop it in a new branch (the chat screen does it, `store.chatDevelop`). Refused when
 * this computer has no repository folder or no Claude Code for the project. */
export async function developInChat(item: ItemView) {
  if (refuse(item) || !store.pv) return;
  const projectId = store.pv.project.id;
  try {
    const repo = await api.repoInfo(projectId);
    const reason = !repo.path
      ? "Este projeto não tem pasta do repositório neste computador: vincule-a na tela do repositório antes de desenvolver no chat."
      : !repo.path_exists
        ? `A pasta do repositório (${repo.path}) não existe neste computador.`
        : !repo.claude
          ? "O Claude Code não foi encontrado neste computador."
          : null;
    if (reason) {
      store.toast(reason, "error");
      return;
    }
  } catch (e) {
    store.toast(errorMessage(e), "error");
    return;
  }
  if (store.projectId !== projectId) return;
  store.lastChat = { ...store.lastChat, [projectId]: null };
  store.chatDevelop = { projectId, itemId: item.item_id };
  store.view = "chat";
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
