<script lang="ts">
  // The screen of a group (GIANO-18): its items with the same line as the list, in the
  // group's order (drag to reorder), and the header with color, name, description,
  // difficulty/priority ("auto" = the highest among the items) and progress. Groups are not
  // versioned: every change here is saved at once, with no revision.
  import { tick } from "svelte";
  import {
    ArrowLeft,
    Bot,
    CircleCheck,
    GitMerge,
    GitPullRequest,
    GitPullRequestClosed,
    GripVertical,
    MessagesSquare,
    Plus,
    Search,
    Trash2,
    X,
    RotateCcw,
    Pencil,
    Layers,
    Check,
    Archive,
    ArchiveRestore,
    FileCode2,
  } from "@lucide/svelte";
  import { store } from "../lib/state.svelte";
  import { api, errorMessage } from "../lib/api";
  import {
    concludeItemsOfPr,
    developGroupInChat,
    editItem,
    itemsToConcludeByPr,
    linkGroupPr,
    newItemInGroup,
    openChat,
    prContextMenu,
    unlinkGroupPr,
  } from "../lib/actions";
  import {
    GROUP_BAR,
    GROUP_STATUS_CLASS,
    addToGroup,
    exportGroupHtml,
    setGroupArchived,
    groupColorLabel,
    groupStatusLabel,
    groupSummary,
    removeFromGroup,
  } from "../lib/groups";
  import Menu from "../lib/components/Menu.svelte";
  import Markdown from "../lib/components/Markdown.svelte";
  import ItemCells from "../lib/components/ItemCells.svelte";
  import ItemDetail from "./ItemDetail.svelte";
  import ResizeHandle, { savedWidth, DETAIL_WIDTH } from "../lib/components/ResizeHandle.svelte";
  import type { GroupColor, GroupData, ItemView, PriorityValue, ProjectChat } from "../lib/types";

  let { groupId }: { groupId: number } = $props();

  let group = $derived(store.pv?.groups.find((g) => g.id === groupId) ?? null);
  let byId = $derived(store.itemsById);
  let groupOf = $derived(store.groupOf);
  let members = $derived(
    (group?.members ?? []).map((m) => byId.get(m.item_id)).filter((v): v is ItemView => !!v),
  );
  let summary = $derived(group ? groupSummary(group, byId) : null);
  let readOnly = $derived(store.readOnly);

  let selectedId = $state<number | null>(null);
  let selected = $derived(members.find((v) => v.item_id === selectedId) ?? null);
  $effect(() => {
    if (selectedId == null || !members.some((v) => v.item_id === selectedId)) selectedId = members[0]?.item_id ?? null;
  });

  // -- header -----------------------------------------------------------------

  let name = $state("");
  let editingName = $state(false);
  let editingDescription = $state(false);
  let description = $state("");
  let nameInput: HTMLInputElement | undefined = $state();

  function data(): GroupData {
    const g = group!;
    return { name: g.name, color: g.color, description: g.description, difficulty: g.difficulty, priority: g.priority };
  }

  async function save(patch: Partial<GroupData>): Promise<boolean> {
    if (!group || readOnly) return false;
    try {
      await api.updateGroup(group.id, { ...data(), ...patch });
      return true;
    } catch (e) {
      store.toast(errorMessage(e), "error");
      return false;
    }
  }

  async function startName() {
    if (readOnly || !group) return;
    name = group.name;
    editingName = true;
    await tick();
    nameInput?.select();
  }

  async function saveName() {
    if (!editingName || !group) return;
    editingName = false;
    if (name.trim() && name.trim() !== group.name) await save({ name });
  }

  function startDescription() {
    description = group?.description ?? "";
    editingDescription = true;
  }

  async function saveDescription() {
    if (await save({ description })) editingDescription = false;
  }

  let colorItems = $derived(
    (store.meta?.group_colors ?? []).map((c) => ({
      value: c.value,
      label: c.label,
      dot: GROUP_BAR[c.value as GroupColor],
      current: c.value === group?.color,
    })),
  );

  async function deleteGroup() {
    if (!group) return;
    const n = group.members.length;
    const ok = await store.confirm(
      `Excluir o grupo ${group.code} — ${group.name}?\n\n${n ? `Os ${n === 1 ? "1 item continua" : `${n} itens continuam`} na lista, sem grupo.` : "O grupo está vazio."} Grupos não geram revisão: a exclusão não pode ser desfeita.`,
      { title: "Excluir grupo", confirmLabel: "Excluir", danger: true },
    );
    if (!ok) return;
    try {
      const g = await api.deleteGroup(group.id);
      store.toast(`Grupo ${g.code} excluído.`);
      store.view = "items";
    } catch (e) {
      store.toast(errorMessage(e), "error");
    }
  }

  // -- development: chat and pull requests of the group (GIANO-18.2) ----------------

  let groupPrs = $derived(store.pv?.group_prs[groupId] ?? []);
  /** Merged PRs of the group: how many items with each are still to conclude (GIANO-32). */
  let toConclude = $derived(new Map(groupPrs.filter((p) => p.state === "merged").map((p) => [p.url, itemsToConcludeByPr(p.url).length])));
  const PR_STATE_CLASS = {
    merged: "bg-emerald-100 text-emerald-800 dark:bg-emerald-500/15 dark:text-emerald-300",
    open: "bg-cyan-100 text-cyan-800 dark:bg-cyan-500/15 dark:text-cyan-300",
    closed: "bg-zinc-100 text-zinc-500 dark:bg-zinc-800 dark:text-zinc-400",
  } as const;

  /** The chats that develop this group (most recent first). */
  let chats = $state<ProjectChat[]>([]);
  $effect(() => {
    const pid = store.pv?.project.id;
    if (pid == null) return;
    api
      .listChats(pid)
      .then((list) => (chats = list.filter((c) => c.group_id === groupId)))
      .catch(() => (chats = []));
  });

  let linkingPr = $state(false);
  let prUrl = $state("");
  let prBusy = $state(false);
  let prInput: HTMLInputElement | undefined = $state();

  async function startPr() {
    linkingPr = !linkingPr;
    prUrl = "";
    await tick();
    prInput?.focus();
  }

  async function addPr(e: SubmitEvent) {
    e.preventDefault();
    if (!group || !prUrl.trim() || prBusy) return;
    prBusy = true;
    if (await linkGroupPr(group, prUrl.trim())) {
      prUrl = "";
      linkingPr = false;
    }
    prBusy = false;
  }

  async function removePr(url: string, label: string) {
    if (!group) return;
    const ok = await store.confirm(`Desvincular o PR ${label} do grupo ${group.code}? O status dos itens não muda.`, {
      title: "Desvincular PR",
      confirmLabel: "Desvincular",
    });
    if (ok) await unlinkGroupPr(group, url);
  }

  // -- adding items -------------------------------------------------------------

  let adding = $state(false);
  let addQuery = $state("");
  let addInput: HTMLInputElement | undefined = $state();
  let addRoot: HTMLDivElement | undefined = $state();
  let candidates = $derived.by(() => {
    const q = addQuery.trim().toLowerCase();
    return (store.pv?.items ?? [])
      .filter((v) => !v.data.archived && !group?.members.some((m) => m.item_id === v.item_id))
      .filter((v) => !q || q.split(/\s+/).every((w) => `${v.code} ${v.data.title} ${v.data.tags.join(" ")}`.toLowerCase().includes(w)))
      .slice(0, 60);
  });

  async function openAdd() {
    adding = !adding;
    addQuery = "";
    await tick();
    addInput?.focus();
  }

  async function add(v: ItemView) {
    if (group && (await addToGroup([v], group))) selectedId = v.item_id;
  }

  // -- order (drag and drop) --------------------------------------------------------

  let dragId = $state<number | null>(null);
  let overId = $state<number | null>(null);
  let overAfter = $state(false);

  function dragOver(e: DragEvent, v: ItemView) {
    if (dragId == null) return;
    e.preventDefault();
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    overId = v.item_id;
    overAfter = e.clientY > r.top + r.height / 2;
  }

  async function drop(e: DragEvent) {
    e.preventDefault();
    const from = dragId;
    const to = overId;
    const after = overAfter;
    dragId = overId = null;
    if (!group || from == null || to == null || from === to) return;
    const ids = group.members.map((m) => m.item_id).filter((id) => id !== from);
    const at = ids.indexOf(to) + (after ? 1 : 0);
    ids.splice(at, 0, from);
    if (ids.every((id, i) => id === group!.members[i].item_id)) return;
    try {
      await api.reorderGroup(group.id, ids);
    } catch (err) {
      store.toast(errorMessage(err), "error");
    }
  }

  function keydown(e: KeyboardEvent) {
    if (store.overlayOpen || e.altKey || e.ctrlKey || e.metaKey) return;
    const el = e.target as HTMLElement;
    if (el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.tagName === "SELECT" || el.isContentEditable) return;
    const idx = members.findIndex((v) => v.item_id === selectedId);
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const next = members[Math.max(0, Math.min(members.length - 1, idx + (e.key === "ArrowDown" ? 1 : -1)))];
      if (next) selectedId = next.item_id;
    } else if ((e.key === "Enter" || e.key === "e") && selected) {
      e.preventDefault();
      editItem(selected);
    } else if (e.key === "Escape" && !adding) {
      store.view = "items";
    } else if (e.key === "n" && !readOnly) {
      e.preventDefault();
      if (group) newItemInGroup(group.id);
    } else if (e.key === "Delete" && selected && !readOnly) {
      e.preventDefault();
      void removeFromGroup([selected]);
    }
  }

  const columns = [
    { label: "ID", class: "w-[88px]" },
    { label: "Título", class: "" },
    { label: "Tipo", class: "w-[84px]" },
    { label: "Prioridade", class: "w-[118px]" },
    { label: "Controle", class: "w-[76px]" },
    { label: "Status", class: "w-[144px]" },
  ];

  // Width of the detail panel (GIANO-26): resizable, saved per computer, shared with the
  // list / the group screen.
  let detailWidth = $state(savedWidth(DETAIL_WIDTH.key, DETAIL_WIDTH.initial));
</script>

<svelte:window
  onkeydown={keydown}
  onmousedown={(e) => {
    if (adding && addRoot && !addRoot.contains(e.target as Node)) adding = false;
  }}
/>

{#if !group || !summary}
  <div class="flex h-full flex-col items-center justify-center gap-3 text-[13px] text-zinc-400">
    Grupo não encontrado.
    <button class="btn-secondary" onclick={() => (store.view = "items")}><ArrowLeft size={14} /> Voltar aos itens</button>
  </div>
{:else}
  <div class="flex h-full min-h-0 flex-col">
    <!-- header -->
    <div class="border-b border-zinc-200/80 px-5 pt-3 pb-3 dark:border-zinc-800">
      <div class="flex items-center gap-2">
        <button class="btn-icon h-7 w-7" title="Voltar aos itens (Esc)" onclick={() => (store.view = "items")}><ArrowLeft size={15} /></button>
        <Menu
          items={colorItems}
          onselect={(c) => save({ color: c as GroupColor })}
          disabled={readOnly}
          title="Cor do grupo: {groupColorLabel(group.color)}"
          class="flex h-7 w-7 items-center justify-center rounded-md hover:bg-zinc-100 disabled:hover:bg-transparent dark:hover:bg-zinc-800"
        >
          {#snippet trigger()}<span class="h-4 w-4 rounded-full ring-2 ring-white dark:ring-zinc-900 {GROUP_BAR[group!.color]}"></span>{/snippet}
        </Menu>
        <span class="code text-[12.5px] text-zinc-400">{group.code}</span>
        {#if editingName}
          <input
            bind:this={nameInput}
            class="input h-8 max-w-md flex-1 font-display text-[17px] font-semibold"
            bind:value={name}
            onblur={saveName}
            onkeydown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                saveName();
              } else if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                editingName = false;
              }
            }}
          />
        {:else}
          <button
            class="min-w-0 truncate rounded px-1 text-left font-display text-[17px] font-semibold {readOnly ? 'cursor-default' : 'hover:bg-zinc-100 dark:hover:bg-zinc-800'}"
            title={readOnly ? group.name : "Clique para renomear"}
            onclick={startName}>{group.name}</button
          >
        {/if}
        <span class="chip {GROUP_STATUS_CLASS[summary.status]}">{groupStatusLabel(summary.status)}</span>
        {#if group.archived}
          <span class="chip bg-zinc-100 text-zinc-500 dark:bg-zinc-800 dark:text-zinc-400" title="Fora da barra lateral, do filtro e da lista agrupada; os itens continuam na lista">
            <Archive size={11} /> Arquivado
          </span>
        {/if}
        <span class="flex-1"></span>
        <span class="flex items-center gap-2 text-[12px] text-zinc-500" title="Itens concluídos (os descartados e os arquivados ficam de fora)">
          <span class="h-1.5 w-28 overflow-hidden rounded-full bg-zinc-200 dark:bg-zinc-800">
            <span class="block h-full rounded-full {GROUP_BAR[group.color]}" style="width: {summary.total ? (100 * summary.done) / summary.total : 0}%"></span>
          </span>
          <span class="tabular-nums">{summary.done}/{summary.total} concluídos</span>
        </span>
        <button class="btn-ghost h-7 px-2" title="Exportar HTML dos itens do grupo" onclick={() => exportGroupHtml(group!)}>
          <FileCode2 size={13} />
        </button>
        {#if !readOnly && group.archived}
          <button class="btn-secondary h-7 px-2.5 text-[12.5px]" title="Volta o grupo para a barra lateral, o filtro e a lista agrupada" onclick={() => setGroupArchived(group!, false)}>
            <ArchiveRestore size={13} /> Restaurar grupo
          </button>
        {:else if !readOnly}
          <button
            class="btn-ghost h-7 px-2"
            title="Arquivar o grupo: sai da barra lateral, do filtro e da lista agrupada; os itens continuam na lista"
            onclick={() => setGroupArchived(group!, true)}
          >
            <Archive size={13} />
          </button>
          <button
            class="btn-secondary h-7 px-2.5 text-[12.5px]"
            title="Abre um chat novo, com o nome do grupo, que desenvolve os itens ainda por fazer na ordem do grupo, numa branch nova e com um PR só"
            onclick={() => developGroupInChat(group!)}
          >
            <Bot size={13} /> Desenvolver grupo
          </button>
          <button class="btn-ghost h-7 px-2 hover:text-red-600" title="Excluir o grupo (os itens continuam na lista)" onclick={deleteGroup}>
            <Trash2 size={13} />
          </button>
        {/if}
      </div>

      <div class="mt-2.5 flex flex-wrap items-center gap-x-5 gap-y-2 pl-9 text-[12.5px] text-zinc-500">
        <label class="flex items-center gap-1.5">
          Prioridade
          <select
            class="input h-7 w-auto"
            disabled={readOnly}
            value={group.priority ?? ""}
            onchange={(e) => save({ priority: ((e.target as HTMLSelectElement).value || null) as PriorityValue | null })}
          >
            <option value="">Auto{summary.priority_auto && summary.priority ? ` (${store.priorityLabel(summary.priority)})` : ""}</option>
            {#each store.meta?.priorities ?? [] as p (p.value)}<option value={p.value}>{p.label}</option>{/each}
          </select>
          {#if group.priority && !readOnly}
            <button class="btn-icon h-6 w-6" title="Voltar ao automático (a maior prioridade entre os itens)" onclick={() => save({ priority: null })}>
              <RotateCcw size={12} />
            </button>
          {/if}
        </label>
        <label class="flex items-center gap-1.5">
          Dificuldade
          <select
            class="input h-7 w-auto"
            disabled={readOnly}
            value={group.difficulty == null ? "" : String(group.difficulty)}
            onchange={(e) => {
              const v = (e.target as HTMLSelectElement).value;
              save({ difficulty: v ? Number(v) : null });
            }}
          >
            <option value="">Auto{summary.difficulty_auto && summary.difficulty ? ` (${summary.difficulty}/5)` : ""}</option>
            {#each [1, 2, 3, 4, 5] as d (d)}<option value={String(d)}>{d}/5</option>{/each}
          </select>
          {#if group.difficulty != null && !readOnly}
            <button class="btn-icon h-6 w-6" title="Voltar ao automático (a maior dificuldade entre os itens)" onclick={() => save({ difficulty: null })}>
              <RotateCcw size={12} />
            </button>
          {/if}
        </label>
        <span class="text-[11.5px] text-zinc-400">Grupos não geram revisão.</span>
      </div>

      <!-- pull requests and chats of the group (GIANO-18.2) -->
      {#if groupPrs.length || chats.length || !readOnly}
        <div class="mt-2 flex flex-wrap items-center gap-x-4 gap-y-1.5 pl-9 text-[12.5px] text-zinc-500">
          <span class="flex flex-wrap items-center gap-1.5" title="PRs do grupo: valem para todos os itens dele (indicador, filtro e linha do tempo)">
            <GitPullRequest size={13} class="text-zinc-400" />
            {#each groupPrs as p (p.id)}
              <span class="group/pr inline-flex items-center gap-1">
                <button
                  class="code text-accent-600 hover:underline dark:text-accent-400"
                  title={p.url}
                  onclick={() => api.openUrl(p.url).catch((e) => store.toast(errorMessage(e), "error"))}
                  oncontextmenu={(e) => prContextMenu(e, p.url)}>{p.label}</button
                >
                {#if p.state}
                  <span class="inline-flex items-center gap-1 rounded px-1.5 py-px text-[11px] font-medium {PR_STATE_CLASS[p.state]}">
                    {#if p.state === "merged"}<GitMerge size={11} />{:else if p.state === "closed"}<GitPullRequestClosed size={11} />{:else}<GitPullRequest size={11} />{/if}
                    {p.state_label}
                  </span>
                {/if}
                {#if !readOnly && (toConclude.get(p.url) ?? 0) > 0}
                  {@const n = toConclude.get(p.url) ?? 0}
                  <button
                    class="btn-ghost h-6 px-1.5 text-[12px] text-emerald-700 dark:text-emerald-400"
                    title="O merge foi feito: concluir de uma vez os itens que têm este PR vinculado (uma revisão só)"
                    onclick={() => concludeItemsOfPr(p.url, p.label)}><CircleCheck size={12} /> Concluir {n === 1 ? "1 item" : `${n} itens`}</button
                  >
                {/if}
                {#if !readOnly}
                  <button class="btn-icon invisible h-5 w-5 group-hover/pr:visible hover:text-red-600" title="Desvincular do grupo" onclick={() => removePr(p.url, p.label)}>
                    <X size={11} />
                  </button>
                {/if}
              </span>
            {:else}
              <span class="text-zinc-400">Nenhum PR do grupo</span>
            {/each}
            {#if !readOnly}
              {#if linkingPr}
                <form class="flex items-center gap-1" onsubmit={addPr}>
                  <input
                    bind:this={prInput}
                    class="input h-7 w-72 text-[12.5px]"
                    placeholder="https://github.com/.../pull/12"
                    bind:value={prUrl}
                    disabled={prBusy}
                    onkeydown={(e) => {
                      if (e.key === "Escape") {
                        e.stopPropagation();
                        linkingPr = false;
                      }
                    }}
                  />
                  <button class="btn-secondary h-7 px-2" type="submit" disabled={prBusy || !prUrl.trim()}>Vincular</button>
                </form>
              {:else}
                <button
                  class="btn-ghost h-6 px-1.5 text-[12px]"
                  title="Vincular um PR ao grupo: os itens ainda não feitos passam para Desenvolvido"
                  onclick={startPr}><Plus size={12} /> Vincular PR</button
                >
              {/if}
            {/if}
          </span>
          {#if chats.length}
            <span class="flex flex-wrap items-center gap-1.5">
              <MessagesSquare size={13} class="text-zinc-400" />
              {#each chats as c (c.id)}
                <button
                  class="max-w-64 truncate rounded px-1 hover:bg-zinc-100 hover:text-zinc-800 disabled:opacity-60 dark:hover:bg-zinc-800 dark:hover:text-zinc-200"
                  title={c.local ? `Abrir o chat do grupo: ${c.title}` : `Chat do computador ${c.computer}: a conversa só existe lá.`}
                  onclick={() => openChat(c)}>{c.title}</button
                >
              {/each}
            </span>
          {/if}
        </div>
      {/if}

      <div class="mt-3 pl-9">
        {#if editingDescription}
          <textarea
            class="input min-h-24 w-full max-w-3xl py-1.5 font-mono text-[12.5px]"
            placeholder="Objetivo e contexto do grupo (Markdown)"
            bind:value={description}
            onkeydown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                editingDescription = false;
              } else if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
                e.preventDefault();
                saveDescription();
              }
            }}
          ></textarea>
          <div class="mt-1.5 flex gap-1.5">
            <button class="btn-primary h-7 px-2.5" onclick={saveDescription}><Check size={13} /> Salvar <span class="kbd ml-0.5 border-white/20 bg-white/15 text-white/80">Ctrl Enter</span></button>
            <button class="btn-ghost h-7 px-2.5" onclick={() => (editingDescription = false)}>Cancelar</button>
          </div>
        {:else}
          <div class="flex max-w-3xl items-start gap-2">
            <div class="min-w-0 flex-1 text-[13px]">
              <Markdown source={group.description} empty="Sem descrição: o objetivo e o contexto do grupo." />
            </div>
            {#if !readOnly}
              <button class="btn-ghost h-6 shrink-0 px-1.5 text-[12px]" title="Editar a descrição" onclick={startDescription}><Pencil size={12} /> Editar</button>
            {/if}
          </div>
        {/if}
      </div>
    </div>

    <div class="flex min-h-0 flex-1">
      <div class="flex min-w-0 flex-1 flex-col">
        <div class="min-h-0 flex-1 overflow-auto pb-6">
          <table class="w-full min-w-[600px] table-fixed border-separate border-spacing-0 text-[13px]">
            <thead class="sticky top-0 z-10 bg-zinc-50/95 backdrop-blur dark:bg-zinc-950/95">
              <tr>
                <th class="w-9 border-b border-zinc-200 dark:border-zinc-800"></th>
                {#each columns as c (c.label)}
                  <th class="{c.class} border-b border-zinc-200 px-2 py-2 text-left text-[11.5px] font-semibold text-zinc-500 dark:border-zinc-800">{c.label}</th>
                {/each}
                <th class="w-9 border-b border-zinc-200 dark:border-zinc-800"></th>
              </tr>
            </thead>
            <tbody>
              {#each members as v (v.item_id)}
                {@const isSel = v.item_id === selectedId}
                <tr
                  class="group cursor-default {isSel ? 'bg-accent-50 dark:bg-accent-500/10' : 'hover:bg-zinc-100/70 dark:hover:bg-zinc-900'} {v.data.archived
                    ? 'opacity-55'
                    : ''} {dragId === v.item_id ? 'opacity-40' : ''} {overId === v.item_id && dragId !== v.item_id
                    ? overAfter
                      ? 'shadow-[inset_0_-2px_0] shadow-accent-500'
                      : 'shadow-[inset_0_2px_0] shadow-accent-500'
                    : ''}"
                  title={v.data.archived ? "Arquivado: continua no grupo, fora do progresso" : undefined}
                  draggable={!readOnly}
                  ondragstart={(e) => {
                    dragId = v.item_id;
                    e.dataTransfer?.setData("text/plain", v.code);
                    if (e.dataTransfer) e.dataTransfer.effectAllowed = "move";
                  }}
                  ondragend={() => (dragId = overId = null)}
                  ondragover={(e) => dragOver(e, v)}
                  ondrop={drop}
                  onclick={() => (selectedId = v.item_id)}
                  ondblclick={() => editItem(v)}
                >
                  <td class="relative border-b border-zinc-100 pl-2 text-zinc-300 dark:border-zinc-900 dark:text-zinc-600 {isSel ? 'shadow-[inset_2px_0_0] shadow-accent-500' : ''}">
                    <span class="absolute inset-y-0.5 left-0.5 w-[3px] rounded-full {GROUP_BAR[group.color]}"></span>
                    {#if !readOnly}<span class="flex cursor-grab items-center pl-1 group-hover:text-zinc-500" title="Arraste para mudar a ordem"><GripVertical size={14} /></span>{/if}
                  </td>
                  <ItemCells {v} />
                  <td class="border-b border-zinc-100 pr-2 text-right dark:border-zinc-900">
                    {#if !readOnly}
                      <button
                        class="btn-icon invisible h-6 w-6 group-hover:visible hover:text-red-600"
                        title="Remover do grupo (o item continua na lista)"
                        onclick={(e) => {
                          e.stopPropagation();
                          removeFromGroup([v]);
                        }}><X size={13} /></button
                      >
                    {/if}
                  </td>
                </tr>
              {:else}
                <tr>
                  <td colspan="8" class="px-5 py-14 text-center text-[13px] text-zinc-400">
                    Nenhum item no grupo.
                    {#if !readOnly}Use <strong>Adicionar itens</strong> ou crie um <strong>Novo item</strong> já dentro dele.{/if}
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>

        <div class="flex items-center gap-2 border-t border-zinc-200/80 px-5 py-1.5 text-[11.5px] text-zinc-400 dark:border-zinc-800">
          {#if !readOnly}
            <div class="relative" bind:this={addRoot}>
              <button class="btn-secondary h-7 px-2.5 text-[12.5px]" onclick={openAdd}><Layers size={13} /> Adicionar itens</button>
              {#if adding}
                <div class="card absolute bottom-full left-0 z-30 mb-1 w-[420px] overflow-hidden shadow-xl">
                  <div class="relative border-b border-zinc-100 p-2 dark:border-zinc-800">
                    <Search size={14} class="pointer-events-none absolute top-1/2 left-4.5 -translate-y-1/2 text-zinc-400" />
                    <input
                      bind:this={addInput}
                      class="input h-8 pl-8"
                      placeholder="Buscar item (código, título, tag)"
                      bind:value={addQuery}
                      onkeydown={(e) => {
                        if (e.key === "Escape") {
                          e.stopPropagation();
                          adding = false;
                        } else if (e.key === "Enter" && candidates[0]) {
                          e.preventDefault();
                          add(candidates[0]);
                        }
                      }}
                    />
                  </div>
                  <div class="max-h-72 overflow-y-auto py-1">
                    {#each candidates as v (v.item_id)}
                      {@const other = groupOf.get(v.item_id)}
                      <button class="flex w-full items-center gap-2 px-3 py-1.5 text-left text-[13px] hover:bg-zinc-100 dark:hover:bg-zinc-800" onclick={() => add(v)}>
                        <span class="code w-16 shrink-0 text-[11.5px] text-zinc-400">{v.code}</span>
                        <span class="min-w-0 flex-1 truncate">{v.data.title}</span>
                        {#if other}
                          <span class="flex shrink-0 items-center gap-1 text-[11px] text-zinc-400" title="Já está no grupo {other.code} {other.name}: será movido">
                            <span class="h-2.5 w-1 rounded-full {GROUP_BAR[other.color]}"></span>{other.code}
                          </span>
                        {/if}
                        <span class="shrink-0 text-[11px] text-zinc-400">{store.statusLabel(v.data.status)}</span>
                      </button>
                    {:else}
                      <p class="px-3 py-3 text-[12.5px] text-zinc-400">Nenhum item para adicionar.</p>
                    {/each}
                  </div>
                </div>
              {/if}
            </div>
            <button class="btn-secondary h-7 px-2.5 text-[12.5px]" onclick={() => newItemInGroup(group!.id)} title="Novo item já dentro do grupo (N)">
              <Plus size={13} /> Novo item
            </button>
          {/if}
          <span class="ml-2"><span class="kbd">↑↓</span> navegar</span>
          <span><span class="kbd">E</span> editar</span>
          {#if !readOnly}<span><span class="kbd">Del</span> remover do grupo</span>{/if}
          <span><span class="kbd">Esc</span> voltar</span>
          <span class="ml-auto">{members.length === 1 ? "1 item" : `${members.length} itens`}</span>
        </div>
      </div>

      <section class="relative shrink-0 border-l border-zinc-200/80 bg-white dark:border-zinc-800 dark:bg-zinc-900/40" style="width: {detailWidth}px">
        <ResizeHandle
          bind:width={detailWidth}
          edge="left"
          storageKey={DETAIL_WIDTH.key}
          initial={DETAIL_WIDTH.initial}
          min={DETAIL_WIDTH.min}
          max={DETAIL_WIDTH.max}
          maxFraction={DETAIL_WIDTH.maxFraction}
          label="Largura do detalhe do item"
        />
        {#if selected}
          {#key selected.item_id}
            <ItemDetail item={selected} />
          {/key}
        {:else}
          <div class="flex h-full items-center justify-center text-[13px] text-zinc-400">Nenhum item selecionado.</div>
        {/if}
      </section>
    </div>
  </div>
{/if}
