<script lang="ts">
  // Timeline of an item (GIANO-12): each revision in which it changed (no diff, only what in
  // short) and the PRs linked to it. Since GIANO-23 a revision is a milestone (a day, an
  // export...) and each step of the item (status, archived, edited) is an event with its time
  // and source. Loaded only while expanded.
  import {
    History,
    ChevronRight,
    ChevronDown,
    CirclePlus,
    PenLine,
    Archive,
    ArchiveRestore,
    Trash2,
    GitPullRequest,
    LoaderCircle,
    Layers,
  } from "@lucide/svelte";
  import { store } from "../lib/state.svelte";
  import { api, errorMessage } from "../lib/api";
  import { prContextMenu } from "../lib/actions";
  import { openGroup } from "../lib/groups";
  import { formatDate } from "../lib/format";
  import type { ItemView, TimelineEntry } from "../lib/types";

  let { item }: { item: ItemView } = $props();

  let entries = $state<TimelineEntry[] | null>(null);
  let error = $state<string | null>(null);
  let loadedKey = "";

  // Reload when the item, its content (new version) or its PRs change.
  let prCount = $derived(store.pv?.prs[item.item_id]?.length ?? 0);
  // Joining a group is not versioned either: its date is part of the key.
  let groupNow = $derived(store.pv?.groups.find((g) => g.members.some((m) => m.item_id === item.item_id)) ?? null);
  let joined = $derived(groupNow?.members.find((m) => m.item_id === item.item_id)?.added_at ?? "");
  let key = $derived(`${item.item_id}:${item.version_id}:${store.pv?.latest_rev}:${prCount}:${joined}`);

  $effect(() => {
    if (!store.itemTimelineOpen) return;
    const k = key;
    if (k === loadedKey) return;
    loadedKey = k;
    entries = null;
    error = null;
    api
      .itemTimeline(item.item_id)
      .then((list) => {
        if (loadedKey === k) entries = list.slice().reverse();
      })
      .catch((e) => {
        if (loadedKey === k) error = errorMessage(e);
      });
  });

  let viewed = $derived(store.pv?.rev ?? null);
  let latest = $derived(store.pv?.latest_rev ?? null);
  /** The revision of the version shown now (the latest change at or before the viewed one). */
  let current = $derived(
    entries?.find((e) => e.revision != null && viewed != null && e.revision <= viewed)?.revision ?? null,
  );

  const ICON = {
    created: CirclePlus,
    changed: PenLine,
    archived: Archive,
    restored: ArchiveRestore,
    deleted: Trash2,
    pr: GitPullRequest,
    group: Layers,
  } as const;

  function openRevision(e: TimelineEntry) {
    if (e.revision == null) return;
    store.showArchive = e.archived;
    store.selectedItemId = item.item_id;
    void store.showRevision(e.revision === latest ? null : e.revision);
  }

  function openPr(url: string) {
    api.openUrl(url).catch((err) => store.toast(errorMessage(err), "error"));
  }
</script>

<div class="mt-8 border-t border-zinc-200/80 pt-4 dark:border-zinc-800">
  <button
    class="flex items-center gap-1.5 text-[11px] font-semibold tracking-wider text-zinc-400 uppercase hover:text-zinc-600 dark:hover:text-zinc-300"
    onclick={() => (store.itemTimelineOpen = !store.itemTimelineOpen)}
    title="Cada passo do item (status, edição, arquivo), as revisões, os PRs vinculados e quando entrou no grupo"
  >
    {#if store.itemTimelineOpen}<ChevronDown size={13} />{:else}<ChevronRight size={13} />{/if}
    <History size={12} /> Linha do tempo
  </button>

  {#if store.itemTimelineOpen}
    {#if error}
      <p class="mt-2 text-[12.5px] text-red-600">{error}</p>
    {:else if !entries}
      <p class="mt-2 flex items-center gap-1.5 text-[12.5px] text-zinc-400"><LoaderCircle size={13} class="animate-spin" /> Carregando…</p>
    {:else}
      <ol class="mt-3 ml-1.5 border-l border-zinc-200 dark:border-zinc-800">
        {#each entries as e, i (i)}
          {@const Icon = ICON[e.kind]}
          {@const future = e.revision != null && viewed != null && e.revision > viewed}
          <li class="relative pb-3 pl-5 {future ? 'opacity-50' : ''}">
            <span
              class="absolute top-0.5 -left-[9px] flex size-[17px] items-center justify-center rounded-full bg-white ring-1 ring-zinc-200 dark:bg-zinc-900 dark:ring-zinc-700
                {e.revision != null && e.revision === current ? 'text-accent-600 ring-accent-400 dark:text-accent-400' : 'text-zinc-400'}"
            >
              <Icon size={10} />
            </span>
            <div class="flex flex-wrap items-baseline gap-x-2 text-[11.5px] text-zinc-400">
              {#if e.revision != null}
                <button
                  class="font-mono font-semibold text-accent-600 hover:underline dark:text-accent-400"
                  title="Abrir a lista nesta revisão"
                  onclick={() => openRevision(e)}
                >
                  Rev. {e.revision}
                </button>
              {:else}
                <span class="font-semibold">Sem revisão</span>
              {/if}
              <span>{formatDate(e.at)}</span>
              {#if e.source}<span class="italic">{e.source}</span>{/if}
              {#if e.revision_open}
                <span class="chip h-4 bg-sky-100 px-1.5 text-[10px] text-sky-800 dark:bg-sky-500/20 dark:text-sky-300">em aberto</span>
              {/if}
              {#if e.revision != null && e.revision === current && viewed !== latest}
                <span class="chip h-4 bg-amber-100 px-1.5 text-[10px] text-amber-800">versão exibida</span>
              {/if}
            </div>
            <ul class="mt-0.5 text-[13px] leading-snug text-zinc-700 select-text dark:text-zinc-300">
              {#each e.events as ev, j (j)}
                <li>
                  {#if e.url}
                    <button class="text-left hover:underline" title={e.url} onclick={() => openPr(e.url!)} oncontextmenu={(ev) => prContextMenu(ev, e.url!)}>{ev}</button>
                  {:else if e.kind === "group" && groupNow}
                    <button class="text-left hover:underline" title="Abrir o grupo" onclick={() => openGroup(groupNow!.id)}>{ev}</button>
                  {:else}
                    {ev}
                  {/if}
                </li>
              {/each}
            </ul>
            <!-- The summary of a revision of its own repeats the change ("MERC-3: ..."): only blocks. -->
            {#if e.revision_title && !e.revision_title.startsWith(`${item.code}:`)}
              <p class="mt-0.5 truncate text-[11.5px] text-zinc-400" title={e.revision_title}>{e.revision_title}</p>
            {/if}
          </li>
        {/each}
      </ol>
      <p class="text-[11px] text-zinc-400">A data de controle não gera revisão e não aparece aqui.</p>
    {/if}
  {/if}
</div>
