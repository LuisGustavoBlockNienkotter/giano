<script lang="ts">
  // Claude's questions (AskUserQuestion, GIANO-28), in place of a permission card: one or
  // more questions with options, a single choice (radio) or several (checkboxes), and
  // "Outro" with free text (added to the choices of a multiple one). "Responder" is enabled
  // once every question has an answer; "Dispensar" tells Claude to go on without them.
  // Keys (outside a text field): 1-9 pick an option of the current question (the last one
  // touched, else the first without an answer), Enter answers.
  import { MessageCircleQuestionMark } from "@lucide/svelte";
  import { untrack } from "svelte";
  import type { PermissionRequest, Question } from "../types";

  let {
    request,
    onanswer,
    ondismiss,
  }: { request: PermissionRequest; onanswer: (answers: string[]) => void; ondismiss: () => void } = $props();

  // One card per request (the list is keyed by request id): its questions never change.
  const questions: Question[] = untrack(() => request.questions ?? []);
  const picks = $state(questions.map(() => ({ chosen: [] as string[], other: false, text: "" })));
  let current = $state(0);
  let sent = $state(false);

  /** The answer of a question: the chosen labels (in the options' order) and the free text,
   * joined with ", " (Claude Code's format for several answers). */
  function answerOf(i: number): string {
    const q = questions[i];
    const p = picks[i];
    const labels = q.options.map((o) => o.label).filter((l) => p.chosen.includes(l));
    const text = p.other ? p.text.trim() : "";
    return [...labels, ...(text ? [text] : [])].join(", ");
  }

  let answers = $derived(questions.map((_, i) => answerOf(i)));
  let complete = $derived(answers.every((a) => a !== ""));

  function pick(i: number, label: string) {
    current = i;
    const p = picks[i];
    if (questions[i].multi) {
      p.chosen = p.chosen.includes(label) ? p.chosen.filter((l) => l !== label) : [...p.chosen, label];
    } else {
      p.chosen = [label];
      p.other = false;
    }
  }

  function toggleOther(i: number) {
    current = i;
    const p = picks[i];
    if (questions[i].multi) p.other = !p.other;
    else {
      p.other = true;
      p.chosen = [];
    }
    if (p.other) requestAnimationFrame(() => document.getElementById(`${request.request_id}-other-${i}`)?.focus());
  }

  function submit() {
    if (!complete || sent) return;
    sent = true;
    onanswer(answers);
  }

  function dismiss() {
    if (sent) return;
    sent = true;
    ondismiss();
  }

  function keydown(e: KeyboardEvent) {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const el = e.target as HTMLElement | null;
    const typing = !!el && (el.tagName === "TEXTAREA" || (el.tagName === "INPUT" && (el as HTMLInputElement).type === "text") || el.isContentEditable);
    const ours = !!el?.closest(`[data-question="${request.request_id}"]`);
    if (e.key === "Enter" && !e.shiftKey && (!typing || ours) && complete) {
      e.preventDefault();
      submit();
      return;
    }
    if (typing || !/^[1-9]$/.test(e.key)) return;
    const i = current;
    const q = questions[i];
    const n = Number(e.key) - 1;
    if (n < q.options.length) pick(i, q.options[n].label);
    else if (n === q.options.length) toggleOther(i);
    else return;
    e.preventDefault();
  }

  // After a single choice, the next question without an answer becomes the current one.
  $effect(() => {
    const first = answers.findIndex((a) => a === "");
    if (first >= 0 && answers[current] !== "" && !questions[current].multi) current = first;
  });
</script>

<svelte:window onkeydown={keydown} />

<div class="card border-accent-300 p-3.5 dark:border-accent-500/40" data-question={request.request_id}>
  <p class="mb-2.5 flex items-center gap-1.5 text-[13px] font-semibold">
    <MessageCircleQuestionMark size={15} class="text-accent-600" />
    {questions.length === 1 ? "O Claude tem uma pergunta" : `O Claude tem ${questions.length} perguntas`}
  </p>
  <div class="space-y-3.5">
    {#each questions as q, i (i)}
      {@const p = picks[i]}
      <fieldset class="rounded-lg {current === i && questions.length > 1 ? 'bg-zinc-50 dark:bg-zinc-900/60' : ''} -mx-1.5 px-1.5 py-1">
        <legend class="contents">
          <span class="mb-1 flex flex-wrap items-center gap-1.5">
            {#if q.header}<span class="chip bg-accent-50 text-accent-800 dark:bg-accent-500/10 dark:text-accent-300">{q.header}</span>{/if}
            <span class="text-[13px] font-medium">{q.question}</span>
            {#if q.multi}<span class="text-[11.5px] text-zinc-400">(escolha uma ou mais)</span>{/if}
          </span>
        </legend>
        <div class="mt-1 space-y-0.5">
          {#each q.options as o, k (k)}
            <label class="flex cursor-pointer items-start gap-2 rounded-md px-1.5 py-1 text-[13px] hover:bg-zinc-100 dark:hover:bg-zinc-800">
              <input
                type={q.multi ? "checkbox" : "radio"}
                name="{request.request_id}-{i}"
                class="mt-0.5 accent-accent-600"
                checked={p.chosen.includes(o.label)}
                onchange={() => pick(i, o.label)}
              />
              <span class="min-w-0">
                <span class="font-medium">{o.label}</span>
                {#if o.description}<span class="block text-[12px] text-zinc-500">{o.description}</span>{/if}
              </span>
              {#if k < 9}<span class="kbd ml-auto shrink-0">{k + 1}</span>{/if}
            </label>
          {/each}
          <div class="flex items-start gap-2 rounded-md px-1.5 py-1 text-[13px]">
            <input
              type={q.multi ? "checkbox" : "radio"}
              name="{request.request_id}-{i}"
              class="mt-1.5 accent-accent-600"
              checked={p.other}
              onchange={() => toggleOther(i)}
              aria-label="Outro"
            />
            <div class="min-w-0 flex-1">
              <input
                id="{request.request_id}-other-{i}"
                class="input h-7 text-[13px]"
                placeholder="Outro: escreva a sua resposta"
                bind:value={p.text}
                onfocus={() => {
                  current = i;
                  if (!p.other) toggleOther(i);
                }}
              />
            </div>
            {#if q.options.length < 9}<span class="kbd mt-1 shrink-0">{q.options.length + 1}</span>{/if}
          </div>
        </div>
      </fieldset>
    {/each}
  </div>
  <div class="mt-3 flex items-center gap-2">
    <button class="btn-primary" onclick={submit} disabled={!complete || sent}>
      Responder <span class="kbd border-white/20 bg-white/15 text-white/80">Enter</span>
    </button>
    <button class="btn-secondary" onclick={dismiss} disabled={sent} title="O Claude continua sem essas respostas (ou pergunta no texto)">Dispensar</button>
    {#if !complete}<span class="text-[12px] text-zinc-400">Responda {questions.length === 1 ? "a pergunta" : "todas as perguntas"} para enviar.</span>{/if}
  </div>
</div>
