<script lang="ts">
  // Popover of the running chats of the project (GIANO-34), in the bottom left corner of the
  // window: each chat answering, waiting for the user (a question or a permission) or done
  // and not seen yet. The last two stand out; a click opens the chat.
  import { LoaderCircle, MessageCircleQuestionMark, CircleCheck, ChevronDown, MessagesSquare } from "@lucide/svelte";
  import { store, type ChatRunState } from "../state.svelte";

  const LABEL: Record<ChatRunState, string> = {
    running: "Executando",
    waiting: "Aguardando resposta",
    done: "Terminou",
  };
  /** Needing the user first, then done, then running. */
  const ORDER: Record<ChatRunState, number> = { waiting: 0, done: 1, running: 2 };

  let collapsed = $state(false);

  let runs = $derived(
    Object.entries(store.chatRuns)
      .filter(([, r]) => r.projectId === store.projectId)
      .map(([id, r]) => ({ id: Number(id), ...r, title: store.chatTitles[Number(id)] ?? "Chat" }))
      .sort((a, b) => ORDER[a.state] - ORDER[b.state] || a.title.localeCompare(b.title)),
  );
  let attention = $derived(runs.filter((r) => r.state !== "running").length);
</script>

{#if runs.length}
  <div class="card fixed bottom-[84px] left-2 z-30 w-60 overflow-hidden shadow-lg" role="region" aria-label="Chats em execução">
    <button
      class="flex h-8 w-full items-center gap-2 px-3 text-[12px] font-semibold text-zinc-600 hover:bg-zinc-100 dark:text-zinc-300 dark:hover:bg-zinc-800"
      title={collapsed ? "Mostrar os chats" : "Recolher"}
      onclick={() => (collapsed = !collapsed)}
    >
      <MessagesSquare size={13} class="shrink-0" />
      <span class="min-w-0 flex-1 truncate text-left">Chats em execução</span>
      {#if attention}
        <span class="rounded-full bg-amber-500 px-1.5 text-[10px] leading-4 font-bold text-white">{attention}</span>
      {:else}
        <span class="text-[11px] font-normal text-zinc-400">{runs.length}</span>
      {/if}
      <ChevronDown size={13} class="shrink-0 transition-transform {collapsed ? 'rotate-180' : ''}" />
    </button>
    {#if !collapsed}
      <div class="max-h-60 overflow-y-auto border-t border-zinc-200/80 p-1 dark:border-zinc-800">
        {#each runs as r (r.id)}
          <button
            class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-[12px] {r.state === 'waiting'
              ? 'bg-amber-50 text-amber-900 ring-1 ring-amber-300 hover:bg-amber-100 dark:bg-amber-950/40 dark:text-amber-200 dark:ring-amber-800'
              : r.state === 'done'
                ? 'bg-emerald-50 text-emerald-900 ring-1 ring-emerald-300 hover:bg-emerald-100 dark:bg-emerald-950/40 dark:text-emerald-200 dark:ring-emerald-800'
                : 'text-zinc-700 hover:bg-zinc-100 dark:text-zinc-300 dark:hover:bg-zinc-800'} {r.state !== 'running' ? 'my-0.5' : ''}"
            title="Abrir o chat"
            onclick={() => store.openChat(r.id)}
          >
            {#if r.state === "waiting"}
              <MessageCircleQuestionMark size={14} class="shrink-0 text-amber-600 dark:text-amber-400" />
            {:else if r.state === "done"}
              <CircleCheck size={14} class="shrink-0 text-emerald-600 dark:text-emerald-400" />
            {:else}
              <LoaderCircle size={14} class="shrink-0 animate-spin text-accent-500" />
            {/if}
            <span class="min-w-0 flex-1">
              <span class="block truncate {r.state !== 'running' ? 'font-medium' : ''}">{r.title}</span>
              <span class="block text-[10.5px] {r.state === 'running' ? 'text-zinc-400' : 'font-semibold'}">{LABEL[r.state]}</span>
            </span>
          </button>
        {/each}
      </div>
    {/if}
  </div>
{/if}
