// Groups of items (GIANO-18): palette classes, the derived summary and the actions shared by
// the list, the group screen and the "Adicionar ao grupo" dialog. Groups are not versioned:
// no revision; every command patches the loaded list (`ProjectPatch.groups`).

import { api, errorMessage } from "./api";
import { developGroupInChat } from "./actions";
import { store } from "./state.svelte";
import type { GroupColor, GroupStatusValue, ItemGroup, ItemView, PriorityValue, StatusValue } from "./types";

/** The color bar / dot of a group (readable in the light and the dark theme). */
export const GROUP_BAR: Record<GroupColor, string> = {
  blue: "bg-blue-500 dark:bg-blue-400",
  emerald: "bg-emerald-500 dark:bg-emerald-400",
  orange: "bg-orange-500 dark:bg-orange-400",
  violet: "bg-violet-500 dark:bg-violet-400",
  pink: "bg-pink-500 dark:bg-pink-400",
  cyan: "bg-cyan-500 dark:bg-cyan-400",
  amber: "bg-amber-400 dark:bg-amber-300",
  red: "bg-red-500 dark:bg-red-400",
  lime: "bg-lime-500 dark:bg-lime-400",
  indigo: "bg-indigo-500 dark:bg-indigo-400",
};

/** A chip with the group's color (name, code). */
export const GROUP_CHIP: Record<GroupColor, string> = {
  blue: "bg-blue-100 text-blue-800 dark:bg-blue-500/15 dark:text-blue-300",
  emerald: "bg-emerald-100 text-emerald-800 dark:bg-emerald-500/15 dark:text-emerald-300",
  orange: "bg-orange-100 text-orange-800 dark:bg-orange-500/15 dark:text-orange-300",
  violet: "bg-violet-100 text-violet-800 dark:bg-violet-500/15 dark:text-violet-300",
  pink: "bg-pink-100 text-pink-800 dark:bg-pink-500/15 dark:text-pink-300",
  cyan: "bg-cyan-100 text-cyan-800 dark:bg-cyan-500/15 dark:text-cyan-300",
  amber: "bg-amber-100 text-amber-800 dark:bg-amber-500/15 dark:text-amber-300",
  red: "bg-red-100 text-red-800 dark:bg-red-500/15 dark:text-red-300",
  lime: "bg-lime-100 text-lime-800 dark:bg-lime-500/15 dark:text-lime-300",
  indigo: "bg-indigo-100 text-indigo-800 dark:bg-indigo-500/15 dark:text-indigo-300",
};

export const GROUP_STATUS_CLASS: Record<GroupStatusValue, string> = {
  open: "bg-zinc-100 text-zinc-700 dark:bg-zinc-800 dark:text-zinc-300",
  in_progress: "bg-violet-100 text-violet-800 dark:bg-violet-500/20 dark:text-violet-300",
  developed: "bg-cyan-100 text-cyan-800 dark:bg-cyan-500/15 dark:text-cyan-300",
  done: "bg-emerald-100 text-emerald-800 dark:bg-emerald-500/15 dark:text-emerald-300",
};

export interface GroupSummary {
  difficulty: number | null;
  difficulty_auto: boolean;
  priority: PriorityValue | null;
  priority_auto: boolean;
  done: number;
  total: number;
  status: GroupStatusValue;
}

const PRIORITY_RANK: Record<PriorityValue, number> = { critical: 0, high: 1, medium: 2, low: 3 };
const STARTED: StatusValue[] = ["in_progress", "developed", "done"];

/** The summary of a group from the loaded list: computed here (the list already has every
 * item; an item's change must update it without a query). Same rules as
 * `domain::group_summary`. */
export function groupSummary(group: ItemGroup, byId: Map<number, ItemView>): GroupSummary {
  const live = group.members.map((m) => byId.get(m.item_id)).filter((v): v is ItemView => !!v && !v.data.archived);
  const counted = live.filter((v) => v.data.status !== "discarded");
  const done = counted.filter((v) => v.data.status === "done").length;
  const total = counted.length;
  const status: GroupStatusValue =
    total && done === total
      ? "done"
      : total && counted.every((v) => v.data.status === "developed" || v.data.status === "done")
        ? "developed"
        : counted.some((v) => STARTED.includes(v.data.status))
          ? "in_progress"
          : "open";
  const autoDifficulty = live.length ? Math.max(...live.map((v) => v.data.difficulty)) : null;
  const autoPriority = live.length
    ? live.map((v) => v.data.priority).reduce((a, b) => (PRIORITY_RANK[b] < PRIORITY_RANK[a] ? b : a))
    : null;
  return {
    difficulty: group.difficulty ?? autoDifficulty,
    difficulty_auto: group.difficulty == null,
    priority: group.priority ?? autoPriority,
    priority_auto: group.priority == null,
    done,
    total,
    status,
  };
}

export function groupColorLabel(color: GroupColor): string {
  return store.meta?.group_colors.find((c) => c.value === color)?.label ?? color;
}

export function groupStatusLabel(status: GroupStatusValue): string {
  return store.meta?.group_statuses.find((c) => c.value === status)?.label ?? status;
}

function editable(): boolean {
  if (store.readOnly) {
    store.toast(
      store.pv && !store.pv.project.active ? "Projeto arquivado: somente leitura." : "Volte à última revisão para mudar os grupos.",
      "info",
    );
    return false;
  }
  return true;
}

/** Open the group's screen. */
export function openGroup(groupId: number) {
  store.groupId = groupId;
  store.view = "group";
}

/** Put items in a group. Items in another group: confirm "mover de X para Y" first. Returns
 * true when something changed. */
export async function addToGroup(items: ItemView[], group: ItemGroup): Promise<boolean> {
  if (!items.length || !editable()) return false;
  const archived = items.find((v) => v.data.archived);
  if (archived) {
    store.toast(`${archived.code} está arquivado: restaure-o antes de pô-lo num grupo.`, "info");
    return false;
  }
  const others = items
    .map((v) => ({ v, g: store.groupOf.get(v.item_id) }))
    .filter((x): x is { v: ItemView; g: ItemGroup } => !!x.g && x.g.id !== group.id);
  if (others.length) {
    const lines = others.map((x) => `${x.v.code}: de ${x.g.code} ${x.g.name}`).join("\n");
    const ok = await store.confirm(`Mover para ${group.code} ${group.name}?\n\n${lines}`, {
      title: others.length === 1 ? "Item em outro grupo" : "Itens em outros grupos",
      confirmLabel: "Mover",
    });
    if (!ok) return false;
  }
  try {
    const r = await api.addToGroup(group.id, items.map((v) => v.item_id), others.length > 0);
    store.toast(
      r.added.length
        ? `${r.added.length === 1 ? r.added[0].code : `${r.added.length} itens`} → ${group.code} ${group.name}.`
        : "Os itens já estavam no grupo.",
      r.added.length ? "success" : "info",
    );
    return r.added.length > 0;
  } catch (e) {
    store.toast(errorMessage(e), "error");
    return false;
  }
}

/** A new group with these items (none: an empty group). Items in another group: confirm
 * moving them. Returns the new group. */
export async function createGroupWith(name: string, items: ItemView[], description = ""): Promise<ItemGroup | null> {
  if (!store.pv || !editable()) return null;
  const others = items.filter((v) => store.groupOf.has(v.item_id));
  if (others.length) {
    const lines = others.map((v) => `${v.code}: de ${store.groupOf.get(v.item_id)!.code} ${store.groupOf.get(v.item_id)!.name}`).join("\n");
    const ok = await store.confirm(`Mover para o grupo novo "${name.trim()}"?\n\n${lines}`, {
      title: "Itens em outros grupos",
      confirmLabel: "Mover",
    });
    if (!ok) return null;
  }
  try {
    const r = await api.createGroup(store.pv.project.id, { name, description }, items.map((v) => v.item_id), others.length > 0);
    store.toast(`Grupo ${r.group.code} criado: ${r.group.name}${items.length ? ` (${items.length === 1 ? "1 item" : `${items.length} itens`})` : ""}.`);
    return r.group;
  } catch (e) {
    store.toast(errorMessage(e), "error");
    return null;
  }
}

/** Archive a group (GIANO-18.3: it leaves the sidebar, the "Grupo" filter and the grouped
 * list; its items stay in the list and in the group) or restore it. No revision. */
export async function setGroupArchived(group: ItemGroup, archived: boolean): Promise<boolean> {
  if (!editable()) return false;
  try {
    await api.setGroupArchived(group.id, archived);
    store.toast(archived ? `Grupo ${group.code} arquivado: os itens continuam na lista.` : `Grupo ${group.code} restaurado.`);
    return true;
  } catch (e) {
    store.toast(errorMessage(e), "error");
    return false;
  }
}

/** Export the items of a group (GIANO-18.3): the HTML dialog starts with them selected. */
export function exportGroupHtml(group: ItemGroup) {
  const live = group.members.map((m) => store.itemsById.get(m.item_id)).filter((v): v is ItemView => !!v && !v.data.archived);
  if (!live.length) {
    store.toast(`O grupo ${group.code} não tem itens para exportar.`, "info");
    return;
  }
  store.exportHtml = { itemIds: live.map((v) => v.item_id), quick: false, groupId: group.id };
}

/** Take items out of their group (they stay in the list). */
export async function removeFromGroup(items: ItemView[]): Promise<boolean> {
  if (!items.length || !store.pv || !editable()) return false;
  try {
    await api.removeFromGroup(store.pv.project.id, items.map((v) => v.item_id));
    store.toast(items.length === 1 ? `${items[0].code} saiu do grupo.` : `${items.length} itens saíram do grupo.`);
    return true;
  } catch (e) {
    store.toast(errorMessage(e), "error");
    return false;
  }
}

/** Right click on the color bar of a row: open the group, take the item out of it or develop
 * the whole group in a new chat (GIANO-18.2). */
export function groupBarMenu(e: MouseEvent, item: ItemView, group: ItemGroup) {
  store.showContextMenu(e, [
    { label: `Abrir grupo ${group.code} · ${group.name}`, run: () => openGroup(group.id) },
    ...(store.readOnly
      ? []
      : [
          { label: "Remover do grupo", run: () => void removeFromGroup([item]) },
          { label: "Desenvolver grupo em novo chat", run: () => void developGroupInChat(group) },
        ]),
  ]);
}

/** `Grupo: nome · 3/7` (the bar's tooltip). */
export function groupTooltip(group: ItemGroup): string {
  const s = groupSummary(group, store.itemsById);
  return `Grupo: ${group.name} · ${s.done}/${s.total}`;
}
