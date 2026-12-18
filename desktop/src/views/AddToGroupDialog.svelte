<script lang="ts">
  // "Adicionar ao grupo…" (GIANO-18): the items marked in the list go into a group chosen with
  // a search, or into a new one named after the search. Items already in another group:
  // `addToGroup` confirms "mover de X para Y".
  import { tick } from "svelte";
  import { Layers, Plus, Search } from "@lucide/svelte";
  import { store } from "../lib/state.svelte";
  import { GROUP_BAR, addToGroup, createGroupWith, groupSummary } from "../lib/groups";
  import type { ItemGroup, ItemView } from "../lib/types";

  let { itemIds }: { itemIds: number[] } = $props();

  let query = $state("");
  let active = $state(0);
  let busy = $state(false);
  let input: HTMLInputElement | undefined = $state();

  let byId = $derived(store.itemsById);
  let items = $derived(itemIds.map((id) => byId.get(id)).filter((v): v is ItemView => !!v));
  let groups = $derived((store.pv?.groups ?? []).filter((g) => !g.archived));
  let fold = (s: string) => s.normalize("NFKD").replace(/[̀-ͯ]/g, "").toLowerCase().trim();
  let matching = $derived(
    groups.filter((g) => {
      const q = fold(query);
      return !q || fold(`${g.code} ${g.name}`).includes(q);
    }),
  );
  /** "Novo grupo" with the typed name, unless a group already has exactly that name. */
  let newName = $derived(query.trim() && !groups.some((g) => fold(g.name) === fold(query)) ? query.trim() : "");
  let options = $derived<({ kind: "group"; group: ItemGroup } | { kind: "new" })[]>([
    ...matching.map((group) => ({ kind: "group" as const, group })),
    ...(newName ? [{ kind: "new" as const }] : []),
  ]);
  let heading = $derived(items.length === 1 ? `${items[0].code} — ${items[0].data.title}` : `${items.length} itens`);

  $effect(() => {
    tick().then(() => input?.focus());
  });
  $effect(() => {
    query;
    active = 0;
  });

  function close() {
    store.addToGroup = null;
  }

  async function pick(i: number) {
    const o = options[i];
    if (!o || busy) return;
    busy = true;
    try {
      const ok = o.kind === "group" ? await addToGroup(items, o.group) : !!(await createGroupWith(newName, items));
      if (ok) {
        store.addToGroup?.onDone?.();
        close();
      }
    } finally {
      busy = false;
    }
  }

  function keydown(e: KeyboardEvent) {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      close();
    } else if (e.key === "ArrowDown" && options.length) {
      e.preventDefault();
      active = (active + 1) % options.length;
    } else if (e.key === "ArrowUp" && options.length) {
      e.preventDefault();
      active = (active - 1 + options.length) % options.length;
    } else if (e.key === "Enter") {
      e.preventDefault();
      void pick(active);
    }
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="fixed inset-0 z-50 flex items-start justify-center bg-zinc-950/30 px-4 pt-[16vh] backdrop-blur-[1px] dark:bg-black/50"
  onmousedown={(e) => e.target === e.currentTarget && close()}
  onkeydown={keydown}
>
  <div class="card w-full max-w-sm overflow-hidden shadow-2xl" role="dialog" aria-modal="true" aria-label="Adicionar ao grupo">
    <div class="border-b border-zinc-100 px-3 pt-2.5 pb-2 dark:border-zinc-800">
      <div class="flex items-center gap-1.5 text-[11.5px] font-medium text-zinc-500 dark:text-zinc-400">
        <Layers size={13} /> Adicionar ao grupo <span class="truncate font-normal">· {heading}</span>
      </div>
      <div class="relative mt-2">
        <Search size={14} class="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-zinc-400" />
        <input bind:this={input} class="input h-8 pl-8" placeholder="Buscar grupo ou nome do grupo novo" bind:value={query} disabled={busy} />
      </div>
    </div>
    <div class="max-h-[50vh] overflow-y-auto py-1" role="listbox">
      {#each options as o, i (o.kind === "group" ? o.group.id : "new")}
        <button
          class="flex w-full items-center gap-2 px-3 py-1.5 text-left text-[13px] {i === active ? 'bg-zinc-100 dark:bg-zinc-800' : ''}"
          role="option"
          aria-selected={i === active}
          onmouseenter={() => (active = i)}
          onclick={() => pick(i)}
          disabled={busy}
        >
          {#if o.kind === "group"}
            {@const s = groupSummary(o.group, byId)}
            <span class="h-3 w-1 shrink-0 rounded-full {GROUP_BAR[o.group.color]}"></span>
            <span class="code text-[11.5px] text-zinc-400">{o.group.code}</span>
            <span class="min-w-0 flex-1 truncate">{o.group.name}</span>
            <span class="shrink-0 text-[11px] text-zinc-400 tabular-nums">{s.done}/{s.total}</span>
          {:else}
            <Plus size={13} class="shrink-0 text-accent-600" />
            <span class="min-w-0 flex-1 truncate">Novo grupo <strong>{newName}</strong></span>
          {/if}
        </button>
      {:else}
        <p class="px-3 py-3 text-[12.5px] text-zinc-400">
          {groups.length ? "Nenhum grupo com esse nome." : "Nenhum grupo ainda: digite o nome do grupo novo."}
        </p>
      {/each}
    </div>
  </div>
</div>
