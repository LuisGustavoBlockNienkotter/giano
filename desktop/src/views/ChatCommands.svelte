<script lang="ts">
  // Side panel of the chat (GIANO-8): the commands Claude runs in the open chat. Running ones
  // on top, open (command, description, elapsed time, output when there is one); finished
  // ones below, one line each (expand for the command and output). Background commands stay
  // in "Em execução" until Claude Code says they ended, even after the answer. Shell commands
  // by default; a filter shows every tool. Open/closed and the filter are remembered.
  import { Terminal, ChevronRight, LoaderCircle, Check, X, CircleHelp, CircleSlash, PanelRightClose, PanelRightOpen, CornerDownLeft } from "@lucide/svelte";
  import TaskOutput from "../lib/components/TaskOutput.svelte";
  import type { ChatEntry } from "../lib/types";

  type Tool = Extract<ChatEntry, { kind: "tool" }>;
  type State = "running" | "ok" | "error" | "stopped" | "unknown";

  let {
    entries,
    busy,
    onjump,
  }: {
    /** The shown conversation (tool entries are picked by `kind`). */
    entries: { kind: string }[];
    /** The chat is answering (a call without result is still running). */
    busy: boolean;
    /** Show the call in the conversation (index in `entries`). */
    onjump: (index: number) => void;
  } = $props();

  const SHELL = new Set(["Bash", "PowerShell"]);
  const GIANO = "mcp__giano__";
  const OPEN_KEY = "giano.chat.commands.open";
  const ALL_KEY = "giano.chat.commands.all";

  let shown = $state(localStorage.getItem(OPEN_KEY) !== "0");
  let all = $state(localStorage.getItem(ALL_KEY) === "1");
  /** Cards the user opened or closed (otherwise: running = open, finished = closed). */
  let override = $state<Record<string, boolean>>({});
  let now = $state(Date.now());

  function setShown(v: boolean) {
    shown = v;
    localStorage.setItem(OPEN_KEY, v ? "1" : "0");
  }

  function setAll(v: boolean) {
    all = v;
    localStorage.setItem(ALL_KEY, v ? "1" : "0");
  }

  function stateOf(e: Tool): State {
    if (e.task) {
      switch (e.task.status) {
        case "running":
          return "running";
        case "completed":
          return "ok";
        case "failed":
          return "error";
        case "unknown":
          return "unknown";
        default:
          return "stopped"; // killed / stopped
      }
    }
    if (e.result == null) return busy ? "running" : "unknown";
    return e.is_error ? "error" : "ok";
  }

  /** The tool calls of the conversation, most recent first, split by state. */
  let calls = $derived.by(() => {
    const list: { e: Tool; i: number; state: State }[] = [];
    for (let i = entries.length - 1; i >= 0; i--) {
      const x = entries[i];
      if (x.kind !== "tool") continue;
      const e = x as Tool;
      if (!all && !SHELL.has(e.name)) continue;
      list.push({ e, i, state: stateOf(e) });
    }
    return { running: list.filter((c) => c.state === "running"), done: list.filter((c) => c.state !== "running") };
  });

  // The clock of the running ones.
  $effect(() => {
    if (!calls.running.length) return;
    now = Date.now();
    const timer = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(timer);
  });

  function elapsed(e: Tool, state: State): number | null {
    if (e.started_at == null) return null;
    if (state === "running") return Math.max(0, now - e.started_at);
    if (e.task) return e.task.duration_ms ?? (e.task.ended_at != null ? e.task.ended_at - e.started_at : null);
    return e.ended_at != null ? e.ended_at - e.started_at : null;
  }

  function duration(ms: number | null): string {
    if (ms == null) return "";
    if (ms < 1000) return `${(ms / 1000).toFixed(1).replace(".", ",")} s`;
    const s = Math.round(ms / 1000);
    if (s < 60) return `${s} s`;
    const m = Math.floor(s / 60);
    if (m < 60) return `${m} min ${String(s % 60).padStart(2, "0")} s`;
    return `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, "0")} min`;
  }

  /** The line that names the call: its description, else the command / summary. */
  function title(e: Tool): string {
    return e.description || e.summary || e.name;
  }

  function toolLabel(name: string): string {
    return name.startsWith(GIANO) ? `Giano · ${name.slice(GIANO.length).replace(/_/g, " ")}` : name;
  }

  /** The whole command (the input is JSON, maybe cut when very long). */
  function command(e: Tool): string {
    try {
      const input = JSON.parse(e.input);
      if (typeof input.command === "string") return input.command;
    } catch {
      // cut JSON: show it as it is
    }
    return SHELL.has(e.name) ? e.summary : e.input;
  }

  const isOpen = (e: Tool, state: State) => override[e.id] ?? state === "running";
  const toggle = (e: Tool, state: State) => (override[e.id] = !isOpen(e, state));

  const STATE_HINT: Record<State, string> = {
    running: "Em execução",
    ok: "Terminou bem",
    error: "Terminou com erro",
    stopped: "Interrompido",
    unknown: "Sem aviso de término (o Claude Code foi encerrado antes ou a resposta foi interrompida)",
  };
</script>

{#snippet icon(state: State)}
  <span class="shrink-0" title={STATE_HINT[state]}>
    {#if state === "running"}<LoaderCircle size={13} class="animate-spin text-accent-500" />
    {:else if state === "ok"}<Check size={13} class="text-emerald-500" />
    {:else if state === "error"}<X size={13} class="text-red-500" />
    {:else if state === "stopped"}<CircleSlash size={13} class="text-amber-500" />
    {:else}<CircleHelp size={13} class="text-zinc-400" />{/if}
  </span>
{/snippet}

{#snippet card(c: { e: Tool; i: number; state: State })}
  {@const e = c.e}
  {@const open = isOpen(e, c.state)}
  <div class="rounded-lg border {c.state === 'running' ? 'border-accent-200 bg-white dark:border-accent-500/30 dark:bg-zinc-900' : 'border-zinc-200/80 dark:border-zinc-800'}">
    <button class="flex w-full items-center gap-1.5 px-2 py-1.5 text-left text-[12px]" onclick={() => toggle(e, c.state)} title={title(e)}>
      <ChevronRight size={12} class="shrink-0 text-zinc-400 transition-transform {open ? 'rotate-90' : ''}" />
      {@render icon(c.state)}
      <span class="min-w-0 flex-1 truncate {c.state === 'running' ? 'font-medium' : ''}">{title(e)}</span>
      {#if e.background}<span class="shrink-0 rounded bg-zinc-100 px-1 text-[10px] text-zinc-500 dark:bg-zinc-800" title="Roda em segundo plano">2º plano</span>{/if}
      <span class="shrink-0 text-[11px] text-zinc-400 tabular-nums">{duration(elapsed(e, c.state))}</span>
    </button>
    {#if open}
      <div class="space-y-1.5 border-t border-zinc-100 px-2 py-2 dark:border-zinc-800">
        {#if all || !SHELL.has(e.name)}<p class="text-[11px] font-medium text-zinc-500">{toolLabel(e.name)}</p>{/if}
        <pre class="max-h-40 overflow-auto rounded bg-zinc-50 p-2 font-mono text-[11px] break-all whitespace-pre-wrap select-text dark:bg-zinc-900">{command(e)}</pre>
        {#if e.task && c.state !== "running" && e.task.summary}
          <p class="text-[11px] text-zinc-500">{e.task.summary}</p>
        {/if}
        {#if e.task?.output_file}
          <TaskOutput path={e.task.output_file} running={c.state === "running"} fallback={e.task.summary} />
        {:else if e.result != null}
          <pre class="max-h-72 overflow-auto rounded p-2 font-mono text-[11px] break-all whitespace-pre-wrap select-text {e.is_error
              ? 'bg-red-50 text-red-800 dark:bg-red-500/10 dark:text-red-300'
              : 'bg-zinc-50 dark:bg-zinc-900'}">{e.result || "(sem saída)"}</pre>
        {:else if c.state === "running"}
          <p class="text-[11px] text-zinc-400 italic">A saída aparece quando o comando termina.</p>
        {/if}
        <button class="flex items-center gap-1 text-[11px] text-accent-600 hover:underline dark:text-accent-400" onclick={() => onjump(c.i)}>
          <CornerDownLeft size={11} /> Ver na conversa
        </button>
      </div>
    {/if}
  </div>
{/snippet}

{#if shown}
  <aside class="flex w-80 shrink-0 flex-col border-l border-zinc-200/80 dark:border-zinc-800">
    <div class="flex h-12 shrink-0 items-center gap-2 border-b border-zinc-200/80 px-3 dark:border-zinc-800">
      <Terminal size={15} class="text-zinc-400" />
      <h2 class="flex-1 text-[13px] font-semibold">{all ? "Ferramentas" : "Comandos"}</h2>
      <div class="flex rounded-md bg-zinc-100 p-0.5 text-[11px] dark:bg-zinc-800" role="group" aria-label="Mostrar">
        <button class="rounded px-1.5 py-0.5 {!all ? 'bg-white shadow-xs dark:bg-zinc-700' : 'text-zinc-500'}" onclick={() => setAll(false)} title="Só comandos de shell (Bash, PowerShell)">Shell</button>
        <button class="rounded px-1.5 py-0.5 {all ? 'bg-white shadow-xs dark:bg-zinc-700' : 'text-zinc-500'}" onclick={() => setAll(true)} title="Todas as ferramentas (arquivos, buscas, Giano...)">Todas</button>
      </div>
      <button class="btn-icon h-7 w-7" title="Recolher o painel" onclick={() => setShown(false)}><PanelRightClose size={15} /></button>
    </div>
    <div class="min-h-0 flex-1 space-y-3 overflow-y-auto p-3">
      {#if calls.running.length}
        <section class="space-y-1.5">
          <h3 class="text-[11px] font-semibold tracking-wide text-zinc-500 uppercase">Em execução · {calls.running.length}</h3>
          {#each calls.running as c (c.e.id)}{@render card(c)}{/each}
        </section>
      {/if}
      {#if calls.done.length}
        <section class="space-y-1">
          <h3 class="text-[11px] font-semibold tracking-wide text-zinc-500 uppercase">Finalizados · {calls.done.length}</h3>
          {#each calls.done as c (c.e.id)}{@render card(c)}{/each}
        </section>
      {/if}
      {#if !calls.running.length && !calls.done.length}
        <p class="px-1 text-[12px] text-zinc-400">{all ? "Nenhuma ferramenta usada nesta conversa ainda." : "Nenhum comando nesta conversa ainda."}</p>
      {/if}
    </div>
  </aside>
{:else}
  <aside class="flex w-10 shrink-0 flex-col items-center border-l border-zinc-200/80 pt-2.5 dark:border-zinc-800">
    <button class="btn-icon relative h-7 w-7" title="Mostrar os comandos" onclick={() => setShown(true)}>
      <PanelRightOpen size={15} />
      {#if calls.running.length}
        <span class="absolute -top-1 -right-1 flex h-4 min-w-4 items-center justify-center rounded-full bg-accent-500 px-1 text-[10px] font-semibold text-white">{calls.running.length}</span>
      {/if}
    </button>
  </aside>
{/if}
