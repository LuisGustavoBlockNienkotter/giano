<script lang="ts">
  // "Sugerir grupos" (GIANO-18.4): Claude Code (`claude -p`, read-only) proposes groups of the
  // open items not yet in a group. Nothing is created until the user accepts a proposal: its
  // name and items can be changed first; "Aceitar" creates the group (`createGroupWith`).
  import { onMount } from "svelte";
  import { Check, Layers, LoaderCircle, RotateCw, Sparkles, X } from "@lucide/svelte";
  import { api, errorMessage } from "../lib/api";
  import { store } from "../lib/state.svelte";
  import { GROUP_BAR, createGroupWith, openGroup } from "../lib/groups";
  import type { ItemGroup, ItemView } from "../lib/types";

  /** A proposal being reviewed: what the user may change, and what became of it. */
  interface Proposal {
    name: string;
    description: string;
    reason: string;
    itemIds: number[];
    /** Items unticked by the user (left out of the group). */
    off: number[];
    created: ItemGroup | null;
    dismissed: boolean;
  }

  let running = $state(false);
  let error = $state<string | null>(null);
  let summary = $state("");
  let cost = $state<number | null>(null);
  let proposals = $state<Proposal[]>([]);
  let saving = $state<number | null>(null);

  let byId = $derived(store.itemsById);
  let pending = $derived(proposals.filter((p) => !p.created && !p.dismissed).length);

  onMount(() => {
    void run();
    return () => {
      if (running) void api.cancelSuggestGroups();
    };
  });

  async function run() {
    const pid = store.pv?.project.id;
    if (pid == null || running) return;
    running = true;
    error = null;
    proposals = [];
    summary = "";
    cost = null;
    try {
      const r = await api.suggestGroups(pid);
      summary = r.summary;
      cost = r.cost_usd;
      proposals = r.groups.map((g) => ({
        name: g.name,
        description: g.description,
        reason: g.reason,
        itemIds: g.item_ids,
        off: [],
        created: null,
        dismissed: false,
      }));
    } catch (e) {
      error = errorMessage(e);
    } finally {
      running = false;
    }
  }

  function close() {
    if (running) void api.cancelSuggestGroups();
    store.suggestGroups = false;
  }

  function items(p: Proposal): ItemView[] {
    return p.itemIds.map((id) => byId.get(id)).filter((v): v is ItemView => !!v);
  }

  function toggle(p: Proposal, id: number) {
    p.off = p.off.includes(id) ? p.off.filter((x) => x !== id) : [...p.off, id];
  }

  async function accept(i: number) {
    const p = proposals[i];
    const chosen = items(p).filter((v) => !p.off.includes(v.item_id));
    if (!p.name.trim()) return store.toast("Informe o nome do grupo.", "info");
    if (!chosen.length) return store.toast("Marque ao menos um item.", "info");
    saving = i;
    try {
      const group = await createGroupWith(p.name, chosen, p.description);
      if (group) p.created = group;
    } finally {
      saving = null;
    }
  }

  function keydown(e: KeyboardEvent) {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      close();
    }
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="fixed inset-0 z-50 flex items-start justify-center bg-zinc-950/30 px-4 pt-[8vh] backdrop-blur-[1px] dark:bg-black/50"
  onmousedown={(e) => e.target === e.currentTarget && !running && close()}
  onkeydown={keydown}
>
  <div class="card flex max-h-[84vh] w-full max-w-2xl flex-col overflow-hidden shadow-2xl" role="dialog" aria-modal="true" aria-label="Sugerir grupos" tabindex="-1">
    <div class="flex items-center gap-2 border-b border-zinc-100 px-4 py-3 dark:border-zinc-800">
      <Sparkles size={15} class="text-accent-600" />
      <h2 class="flex-1 text-[14px] font-semibold">Grupos sugeridos pelo Claude</h2>
      <button class="rounded p-1 text-zinc-400 hover:bg-zinc-100 hover:text-zinc-700 dark:hover:bg-zinc-800" title="Fechar (Esc)" onclick={close}><X size={15} /></button>
    </div>

    <div class="min-h-0 flex-1 space-y-3 overflow-y-auto px-4 py-3">
      {#if running}
        <div class="flex items-center gap-2 py-6 text-[13px] text-zinc-500">
          <LoaderCircle size={15} class="animate-spin" />
          O Claude está lendo os itens em aberto fora de grupos{store.pv ? ` de ${store.pv.project.code}` : ""}… (pode levar alguns minutos)
        </div>
      {:else if error}
        <div class="rounded-lg bg-red-50 px-3 py-2 text-[12.5px] whitespace-pre-wrap text-red-800 dark:bg-red-500/10 dark:text-red-300">{error}</div>
      {:else}
        {#if summary}<p class="text-[13px] text-zinc-600 dark:text-zinc-300">{summary}</p>{/if}
        {#if !proposals.length}
          <p class="py-4 text-[13px] text-zinc-500">O Claude não encontrou agrupamentos para propor.</p>
        {/if}
        {#each proposals as p, i (i)}
          {#if !p.dismissed}
            <div class="rounded-lg border border-zinc-200 p-3 dark:border-zinc-800 {p.created ? 'opacity-70' : ''}">
              {#if p.created}
                {@const g = p.created}
                <div class="flex items-center gap-2 text-[13px]">
                  <Check size={14} class="text-emerald-600" />
                  <span class="h-3 w-1 shrink-0 rounded-full {GROUP_BAR[g.color]}"></span>
                  <span>Grupo <span class="code">{g.code}</span> criado: <strong>{g.name}</strong></span>
                  <button
                    class="ml-auto text-[12px] text-accent-600 hover:underline dark:text-accent-400"
                    onclick={() => {
                      openGroup(g.id);
                      close();
                    }}>Abrir o grupo</button
                  >
                </div>
              {:else}
                <div class="flex items-center gap-2">
                  <Layers size={14} class="shrink-0 text-zinc-400" />
                  <input class="input h-8 flex-1 font-medium" bind:value={p.name} aria-label="Nome do grupo" disabled={saving === i} />
                </div>
                {#if p.description}<p class="mt-2 text-[12.5px] text-zinc-600 dark:text-zinc-300">{p.description}</p>{/if}
                {#if p.reason}<p class="mt-1 text-[12px] text-zinc-400 italic">{p.reason}</p>{/if}
                <div class="mt-2 space-y-0.5">
                  {#each items(p) as v (v.item_id)}
                    {@const other = store.groupOf.get(v.item_id)}
                    <label class="flex items-center gap-2 rounded px-1 py-0.5 text-[12.5px] hover:bg-zinc-50 dark:hover:bg-zinc-800/60">
                      <input type="checkbox" class="accent-accent-600" checked={!p.off.includes(v.item_id)} onchange={() => toggle(p, v.item_id)} disabled={saving === i} />
                      <span class="code w-20 shrink-0 text-zinc-500">{v.code}</span>
                      <span class="min-w-0 flex-1 truncate {p.off.includes(v.item_id) ? 'text-zinc-400 line-through' : ''}">{v.data.title}</span>
                      {#if other}<span class="shrink-0 text-[11px] text-amber-600 dark:text-amber-400" title="Entrou em outro grupo depois da sugestão: aceitar pergunta se deve movê-lo">em {other.code}</span>{/if}
                    </label>
                  {/each}
                </div>
                <div class="mt-2.5 flex justify-end gap-2">
                  <button class="btn-ghost h-7 px-2 text-[12.5px]" onclick={() => (p.dismissed = true)} disabled={saving === i}>Descartar</button>
                  <button class="btn-primary h-7 px-3 text-[12.5px]" onclick={() => accept(i)} disabled={saving != null || store.readOnly}>
                    {#if saving === i}<LoaderCircle size={13} class="animate-spin" />{:else}<Check size={13} />{/if}
                    Aceitar ({items(p).filter((v) => !p.off.includes(v.item_id)).length})
                  </button>
                </div>
              {/if}
            </div>
          {/if}
        {/each}
      {/if}
    </div>

    <div class="flex items-center gap-2 border-t border-zinc-100 px-4 py-2.5 text-[12px] text-zinc-400 dark:border-zinc-800">
      <span class="flex-1">
        {#if cost != null}US$ {cost.toFixed(cost < 0.1 ? 3 : 2).replace(".", ",")}{/if}
        {#if !running && proposals.length}{cost != null ? " · " : ""}{pending === 0 ? "nenhuma pendente" : pending === 1 ? "1 sugestão pendente" : `${pending} sugestões pendentes`}{/if}
      </span>
      {#if running}
        <button class="btn-secondary h-7" onclick={close}>Cancelar</button>
      {:else}
        <button class="btn-ghost h-7 px-2" onclick={run} title="Pede ao Claude uma sugestão nova (os itens agrupados agora ficam de fora)"><RotateCw size={13} /> Sugerir de novo</button>
        <button class="btn-secondary h-7" onclick={close}>Fechar</button>
      {/if}
    </div>
  </div>
</div>
