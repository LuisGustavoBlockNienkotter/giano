<script lang="ts">
  // "Gerar nova versão" (GIANO-19): commit "Versão X.Y.Z", tag vX.Y.Z and push of main + tag;
  // the release workflow of the repository publishes the GitHub release from the tag.
  // GIANO-31: then the workflow run is followed (`actions.watchRelease`, shown here while open).
  // GIANO-33: on another branch or behind origin/main, with a clean tree, "Voltar para a main e
  // atualizar" checks out main, pulls and checks everything again.
  import { onMount } from "svelte";
  import { CircleCheck, CircleX, ExternalLink, GitBranch, LoaderCircle, MessageSquarePlus, Rocket, TriangleAlert } from "@lucide/svelte";
  import Modal from "../lib/components/Modal.svelte";
  import { api, errorMessage } from "../lib/api";
  import { store } from "../lib/state.svelte";
  import { fixReleaseInChat, watchRelease } from "../lib/actions";
  import type { ReleasePlan, ReleaseResult } from "../lib/types";

  /** `project`: code of the project whose repository is the Giano's (its chat fixes the CI). */
  let { onclose, project = null }: { onclose: () => void; project?: string | null } = $props();

  type Kind = "patch" | "minor" | "major";
  const KINDS: { kind: Kind; label: string; hint: string }[] = [
    { kind: "patch", label: "Correção", hint: "só ajustes" },
    { kind: "minor", label: "Melhoria", hint: "recursos novos" },
    { kind: "major", label: "Grande", hint: "mudança grande" },
  ];

  let plan = $state<ReleasePlan | null>(null);
  let loadError = $state("");
  let loading = $state(true);
  let kind = $state<Kind>("minor");
  let version = $state("");
  let result = $state<ReleaseResult | null>(null);

  const VERSION_RE = /^\d+\.\d+\.\d+$/;
  let valid = $derived(VERSION_RE.test(version.trim()) && !!plan && greater(version.trim(), plan.current));

  function greater(a: string, b: string): boolean {
    const pa = a.split(".").map(Number);
    const pb = b.split(".").map(Number);
    for (let i = 0; i < 3; i++) if (pa[i] !== pb[i]) return pa[i] > pb[i];
    return false;
  }

  function choose(k: Kind) {
    kind = k;
    if (plan) version = plan[k];
  }

  async function load(run: () => Promise<ReleasePlan> = api.releasePlan) {
    loading = true;
    loadError = "";
    try {
      plan = await run();
      version = plan[kind];
    } catch (e) {
      loadError = errorMessage(e);
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    load();
  });

  async function create() {
    if (!plan || !valid) return;
    const v = version.trim();
    const ok = await store.confirm(
      `Atualizar a versão para ${v} nos arquivos do app, fazer o commit "Versão ${v}", criar a tag v${v} e enviar a main e a tag para ${plan.web_url ?? "o origin"}? O GitHub publica a release em alguns minutos.`,
      { title: "Gerar nova versão", confirmLabel: `Gerar v${v}` },
    );
    if (!ok) return;
    const r = await store.withBusy(`Gerando a versão ${v}…`, () => api.releaseCreate(v));
    if (r) {
      result = r;
      store.toast(`Versão ${r.version} enviada: o GitHub está gerando a release ${r.tag}.`);
      watchRelease(r, project);
    } else {
      await load(); // the error was shown; the dialog shows the repository as it is now
    }
  }

  /** "Voltar para a main e atualizar" (GIANO-33): checkout + pull, then the plan again. */
  async function toMain() {
    if (!plan) return;
    const what = plan.branch === "main" ? "Fazer o pull de origin/main" : `Sair da branch ${plan.branch}, voltar para a main e fazer o pull de origin/main`;
    const ok = await store.confirm(
      `${what}? Depois o repositório é conferido de novo antes de gerar a versão.`,
      { title: "Voltar para a main", confirmLabel: "Voltar e atualizar" },
    );
    if (ok) await load(api.releaseToMain);
  }

  /** The workflow of the version just generated (GIANO-31). */
  let watch = $derived(result && store.releaseWatch?.sha === result.sha ? store.releaseWatch : null);
  let projectId = $derived(store.projects.find((p) => p.code === project)?.id ?? null);

  async function fixInChat() {
    if (projectId == null) return;
    onclose();
    await fixReleaseInChat(projectId);
  }

  function open(url: string) {
    api.openUrl(url).catch((e) => store.toast(errorMessage(e), "error"));
  }
</script>

<Modal title="Gerar nova versão" subtitle={plan ? `Repositório ${plan.repo}` : "Repositório do Giano"} width="max-w-xl" {onclose}>
  <div class="space-y-4 px-5 py-4 text-[13px]">
    {#if result}
      <p>
        A versão <strong>{result.version}</strong> foi enviada (commit <span class="font-mono">{result.commit}</span>, tag
        <span class="font-mono">{result.tag}</span>). O workflow de release compila o app e publica a release em alguns minutos.
      </p>
      {#if watch}
        {@const run = watch.run}
        {#if run?.status === "completed" && run.conclusion === "success"}
          <p class="flex items-center gap-2 rounded-md bg-emerald-50 px-3 py-2 text-emerald-800 dark:bg-emerald-500/10 dark:text-emerald-300">
            <CircleCheck size={14} /> Release {watch.tag} publicada. O Giano oferece atualizar este app para a versão {watch.version}.
          </p>
        {:else if run?.status === "completed"}
          <div class="rounded-md bg-red-50 px-3 py-2 text-red-800 dark:bg-red-500/10 dark:text-red-300">
            <p class="flex items-center gap-2 font-medium"><CircleX size={14} /> O workflow falhou ({run.conclusion ?? "erro"}).</p>
            {#if run.failed.length}<p class="mt-1 text-[12.5px]">{run.failed.join("; ")}</p>{/if}
            {#if run.log}
              <pre class="mt-2 max-h-40 overflow-auto rounded bg-white/60 p-2 font-mono text-[11px] whitespace-pre-wrap select-text dark:bg-black/20">{run.log.split("\n").slice(-25).join("\n")}</pre>
            {/if}
            {#if projectId != null}
              <button class="btn-secondary mt-2" onclick={fixInChat}><MessageSquarePlus size={14} /> Corrigir num chat de {project}</button>
            {/if}
          </div>
        {:else if watch.done && watch.error}
          <p class="rounded-md bg-amber-50 px-3 py-2 text-amber-900 dark:bg-amber-500/10 dark:text-amber-200">{watch.error}</p>
        {:else}
          <p class="flex items-center gap-2 text-zinc-500">
            <LoaderCircle size={14} class="animate-spin" />
            {run ? (run.status === "queued" ? "Workflow na fila…" : "Workflow rodando…") : "Esperando o GitHub iniciar o workflow…"}
            {#if watch.error}<span class="text-amber-600">({watch.error})</span>{/if}
          </p>
          <p class="text-[11.5px] text-zinc-400">Pode fechar esta janela: o Giano continua acompanhando e avisa quando terminar.</p>
        {/if}
      {/if}
      <div class="flex flex-wrap gap-2">
        {#if watch?.run}
          <button class="btn-secondary" onclick={() => open(watch!.run!.url)}><ExternalLink size={14} /> Abrir o workflow</button>
        {:else if result.actions_url}
          <button class="btn-secondary" onclick={() => open(result!.actions_url!)}><ExternalLink size={14} /> Acompanhar o workflow</button>
        {/if}
        {#if result.release_url}
          <button class="btn-secondary" onclick={() => open(result!.release_url!)}><ExternalLink size={14} /> Abrir a release</button>
        {/if}
      </div>
    {:else if loading}
      <p class="flex items-center gap-2 text-zinc-500"><LoaderCircle size={14} class="animate-spin" /> Conferindo o repositório (git fetch)…</p>
    {:else if loadError}
      <p class="rounded-md bg-red-50 px-3 py-2 whitespace-pre-wrap text-red-800 select-text dark:bg-red-500/10 dark:text-red-300">{loadError}</p>
    {:else if plan}
      <dl class="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-[12.5px]">
        <dt class="text-zinc-400">Versão atual</dt>
        <dd class="font-mono">{plan.current}</dd>
        <dt class="text-zinc-400">Última tag</dt>
        <dd class="font-mono">{plan.last_tag ?? "nenhuma"}</dd>
        <dt class="text-zinc-400">Branch</dt>
        <dd class="font-mono">{plan.branch}</dd>
      </dl>

      {#if plan.problems.length}
        <div class="rounded-md border border-amber-200 bg-amber-50 px-3 py-2 text-amber-900 dark:border-amber-500/20 dark:bg-amber-500/10 dark:text-amber-200">
          <p class="flex items-center gap-1.5 font-medium"><TriangleAlert size={14} /> Antes de gerar a versão:</p>
          <ul class="mt-1 list-disc pl-5">
            {#each plan.problems as p (p)}<li>{p}</li>{/each}
          </ul>
          {#if plan.can_go_to_main}
            <button class="btn-secondary mt-2" onclick={toMain}>
              <GitBranch size={14} /> {plan.branch === "main" ? "Atualizar a main (git pull)" : "Voltar para a main e atualizar"}
            </button>
          {:else if plan.dirty > 0 && (plan.branch !== "main" || plan.behind > 0)}
            <p class="mt-2 text-[12px]">
              Com alterações locais o Giano não troca de branch nem faz o pull: faça o commit (ou descarte-as) e confira de novo.
            </p>
          {/if}
        </div>
      {/if}

      <div>
        <p class="field-label">Tipo da versão</p>
        <div class="grid grid-cols-3 gap-2">
          {#each KINDS as k (k.kind)}
            <button
              class="rounded-lg border px-3 py-2 text-left {kind === k.kind
                ? 'border-accent-500 bg-accent-50 dark:bg-accent-500/10'
                : 'border-zinc-200 hover:bg-zinc-50 dark:border-zinc-800 dark:hover:bg-zinc-800/50'}"
              onclick={() => choose(k.kind)}
            >
              <div class="font-medium">{k.label}</div>
              <div class="font-mono text-[12px] text-zinc-500">{plan[k.kind]} · {k.hint}</div>
            </button>
          {/each}
        </div>
      </div>

      <div>
        <label class="field-label" for="release-version">Versão nova</label>
        <input id="release-version" class="input font-mono" bind:value={version} />
        {#if version.trim() && !valid}
          <p class="mt-1 text-[11.5px] text-red-600">Use X.Y.Z, maior que {plan.current}.</p>
        {/if}
      </div>

      <div>
        <p class="field-label">
          {plan.commits.length}{plan.truncated ? "+" : ""} commit{plan.commits.length === 1 ? "" : "s"} desde {plan.last_tag ?? "o início"}
        </p>
        {#if plan.commits.length}
          <ul class="max-h-56 space-y-0.5 overflow-y-auto rounded-md border border-zinc-200 px-3 py-2 text-[12.5px] select-text dark:border-zinc-800">
            {#each plan.commits as c (c.sha)}
              <li class="truncate"><span class="font-mono text-zinc-400">{c.short}</span> {c.subject}</li>
            {/each}
          </ul>
        {/if}
      </div>
    {/if}
  </div>
  {#snippet footer()}
    {#if result}
      <button class="btn-primary" onclick={onclose}>Fechar</button>
    {:else}
      <button class="btn-secondary" onclick={onclose}>Cancelar</button>
      <button class="btn-primary" onclick={create} disabled={!plan || loading || plan.problems.length > 0 || !valid}>
        <Rocket size={14} /> Gerar v{version.trim() || "…"}
      </button>
    {/if}
  {/snippet}
</Modal>
