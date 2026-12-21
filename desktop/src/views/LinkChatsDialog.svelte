<script lang="ts">
  // Link existing Claude Code sessions to the project (SPEC "Chat do Claude por projeto",
  // etapa 2): the sessions of the repository folder (and the folders inside it, like a
  // worktree) are suggested; "Outras pastas…" lists the sessions of every folder.
  import { onMount } from "svelte";
  import { SvelteSet } from "svelte/reactivity";
  import { Search, LoaderCircle, FolderOpen } from "@lucide/svelte";
  import Modal from "../lib/components/Modal.svelte";
  import { api, errorMessage } from "../lib/api";
  import { store } from "../lib/state.svelte";
  import { relativeTime, plural } from "../lib/format";
  import type { ProjectChat, SessionChoice } from "../lib/types";

  let {
    projectId,
    repoPath = null,
    onclose,
    onlinked,
  }: {
    projectId: number;
    repoPath?: string | null;
    onclose: () => void;
    onlinked: (chats: ProjectChat[]) => void;
  } = $props();

  let allFolders = $state(false);
  let sessions = $state<SessionChoice[]>([]);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let filter = $state("");
  let saving = $state(false);
  let selected = new SvelteSet<string>();

  const code = $derived(store.project?.code ?? "");
  const shown = $derived.by(() => {
    const q = filter.trim().toLowerCase();
    if (!q) return sessions;
    return sessions.filter((s) => `${s.title}\n${s.first_message}\n${s.cwd}`.toLowerCase().includes(q));
  });
  const free = $derived(sessions.filter((s) => !s.linked_to).length);

  async function load() {
    loading = true;
    error = null;
    try {
      sessions = await api.chatSessions(projectId, allFolders);
    } catch (e) {
      sessions = [];
      error = errorMessage(e);
    }
    loading = false;
  }

  function setFolders(all: boolean) {
    if (all === allFolders) return;
    allFolders = all;
    load();
  }

  function toggle(s: SessionChoice) {
    if (s.linked_to) return;
    if (selected.has(s.session_id)) selected.delete(s.session_id);
    else selected.add(s.session_id);
  }

  async function add() {
    if (!selected.size || saving) return;
    saving = true;
    try {
      const chats = await api.linkChats(projectId, [...selected]);
      store.toast(chats.length === 1 ? `Chat “${chats[0].title}” adicionado ao projeto.` : `${chats.length} chats adicionados ao projeto.`);
      onlinked(chats);
    } catch (e) {
      store.toast(errorMessage(e), "error");
    }
    saving = false;
  }

  /** A session already in this project but archived (GIANO-21): offered to unarchive. */
  async function unarchive(s: SessionChoice) {
    if (s.chat_id == null) return;
    try {
      const chats = await api.archiveChats([s.chat_id], false);
      store.toast(`Chat “${chats[0]?.title ?? s.title}” desarquivado.`);
      onlinked(chats);
    } catch (e) {
      store.toast(errorMessage(e), "error");
    }
  }

  /** The folder, shown when it is not the repository itself. */
  function folderOf(s: SessionChoice): string | null {
    if (!repoPath) return s.cwd;
    return s.cwd.toLowerCase() === repoPath.toLowerCase() ? null : s.cwd;
  }


  onMount(load);
</script>

<Modal
  title="Adicionar chats ao projeto"
  subtitle="Marque as conversas do Claude Code deste computador que entram no projeto. Uma conversa fica num projeto só."
  width="max-w-2xl"
  {onclose}
>
  {#snippet header()}
    <div class="flex rounded-lg bg-zinc-100 p-0.5 text-[12px] dark:bg-zinc-800">
      <button
        class="rounded-md px-2.5 py-1 {!allFolders ? 'bg-white font-medium shadow-xs dark:bg-zinc-700' : 'text-zinc-500'}"
        onclick={() => setFolders(false)}>Do repositório</button
      >
      <button
        class="rounded-md px-2.5 py-1 {allFolders ? 'bg-white font-medium shadow-xs dark:bg-zinc-700' : 'text-zinc-500'}"
        onclick={() => setFolders(true)}>Outras pastas…</button
      >
    </div>
  {/snippet}

  <div class="sticky top-0 z-10 border-b border-zinc-100 bg-white px-5 py-2.5 dark:border-zinc-800 dark:bg-zinc-900">
    <label class="relative block">
      <Search size={14} class="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-zinc-400" />
      <!-- svelte-ignore a11y_autofocus -->
      <input class="input h-8 pl-8" placeholder="Filtrar por título, mensagem ou pasta" bind:value={filter} autofocus />
    </label>
  </div>

  {#if loading}
    <p class="flex items-center justify-center gap-2 px-5 py-12 text-sm text-zinc-400">
      <LoaderCircle size={15} class="animate-spin" /> Procurando as conversas…
    </p>
  {:else if error}
    <div class="px-5 py-10 text-center text-[13px] text-zinc-500">
      <p>{error}</p>
      {#if !allFolders}
        <button class="btn-secondary mt-3" onclick={() => setFolders(true)}><FolderOpen size={14} /> Ver as de todas as pastas</button>
      {/if}
    </div>
  {:else if !shown.length}
    <div class="px-5 py-10 text-center text-[13px] text-zinc-400">
      {#if sessions.length}
        Nenhuma conversa com esse filtro.
      {:else if allFolders}
        Nenhuma conversa do Claude Code neste computador.
      {:else}
        Nenhuma conversa do Claude Code na pasta do repositório.
        <div class="mt-3">
          <button class="btn-secondary" onclick={() => setFolders(true)}><FolderOpen size={14} /> Outras pastas…</button>
        </div>
      {/if}
    </div>
  {:else}
    <ul class="divide-y divide-zinc-100 dark:divide-zinc-800">
      {#each shown as s (s.session_id)}
        {@const folder = folderOf(s)}
        <li>
          <label
            class="flex gap-3 px-5 py-2.5 {s.linked_to
              ? s.archived && s.linked_to === code ? 'cursor-default text-zinc-500' : 'cursor-default opacity-50'
              : 'cursor-pointer hover:bg-zinc-50 dark:hover:bg-zinc-800/50'}"
            title={s.linked_to ? `Já está no projeto ${s.linked_to}` : s.session_id}
          >
            <input
              type="checkbox"
              class="mt-1 accent-accent-600"
              checked={selected.has(s.session_id)}
              disabled={!!s.linked_to}
              onchange={() => toggle(s)}
            />
            <span class="min-w-0 flex-1">
              <span class="flex items-baseline gap-2">
                <span class="min-w-0 flex-1 truncate text-[13.5px] font-medium">{s.title}</span>
                {#if s.linked_to === code && s.archived}
                  <span class="chip shrink-0 bg-zinc-100 text-zinc-500 dark:bg-zinc-800">arquivado neste projeto</span>
                  <button class="btn-ghost h-6 shrink-0 px-2 text-[12px]" onclick={(e) => (e.preventDefault(), unarchive(s))}>Desarquivar</button>
                {:else if s.linked_to}
                  <span class="chip shrink-0 bg-zinc-100 text-zinc-500 dark:bg-zinc-800">{s.linked_to === code ? "já neste projeto" : `no projeto ${s.linked_to}`}</span>
                {/if}
                <span class="shrink-0 text-[11px] text-zinc-400 tabular-nums">{relativeTime(s.last_activity_at)}</span>
              </span>
              {#if s.first_message !== s.title}
                <span class="line-clamp-2 text-[12px] text-zinc-500">{s.first_message}</span>
              {/if}
              {#if folder}
                <span class="block truncate font-mono text-[11px] text-zinc-400">{folder}</span>
              {/if}
            </span>
          </label>
        </li>
      {/each}
    </ul>
  {/if}

  {#snippet footer()}
    <span class="mr-auto text-[12px] text-zinc-400">
      {#if !loading && !error}{plural(free, "conversa disponível", "conversas disponíveis")}{/if}
    </span>
    <button class="btn-secondary" onclick={onclose}>Cancelar</button>
    <button class="btn-primary" onclick={add} disabled={!selected.size || saving}>
      {selected.size ? `Adicionar ${selected.size}` : "Adicionar"}
    </button>
  {/snippet}
</Modal>
