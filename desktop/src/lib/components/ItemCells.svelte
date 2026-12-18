<script lang="ts" module>
  export const PR_COLOR = {
    merged: "text-emerald-600 dark:text-emerald-400",
    partial: "text-emerald-600/80 dark:text-emerald-400/80",
    open: "text-cyan-600 dark:text-cyan-400",
    closed: "text-zinc-400 dark:text-zinc-500",
    unknown: "text-cyan-600/70 dark:text-cyan-400/70",
  } as const;
</script>

<script lang="ts">
  // The cells of an item's row (code, title, type, priority/difficulty, control date, status
  // and PRs): the same line in the list and in a group's screen (GIANO-18).
  import { CornerDownRight, GitPullRequest, GitMerge, GitPullRequestClosed } from "@lucide/svelte";
  import { store } from "../state.svelte";
  import { shortDate, formatDate } from "../format";
  import Badges, { PRIORITY_DOT } from "./Badges.svelte";
  import type { ItemView } from "../types";

  let { v }: { v: ItemView } = $props();
  let pv = $derived(store.pv);
</script>

<td class="border-b border-zinc-100 px-2 py-2 dark:border-zinc-900">
  <span class="code inline-flex items-center gap-1 whitespace-nowrap {v.is_addendum ? 'pl-2' : ''}">
    {#if v.is_addendum}<CornerDownRight size={11} class="text-orange-500" />{/if}{v.code}
  </span>
</td>
<td class="border-b border-zinc-100 px-2 py-1.5 dark:border-zinc-900" title={v.data.title}>
  <div class="truncate font-medium {v.data.status === 'discarded' ? 'text-zinc-400 line-through' : ''}">{v.data.title}</div>
  {#if v.data.tags.length}
    <div class="truncate text-[11.5px] text-zinc-400">{v.data.tags.map((t) => `#${t}`).join(" ")}</div>
  {/if}
</td>
<td class="truncate border-b border-zinc-100 px-2 py-2 text-zinc-500 dark:border-zinc-900">{store.typeLabel(v.data.type)}</td>
<td class="border-b border-zinc-100 px-2 py-2 dark:border-zinc-900">
  <span class="flex items-center gap-1.5 text-zinc-700 dark:text-zinc-300">
    <span class="h-2 w-2 shrink-0 rounded-full {PRIORITY_DOT[v.data.priority]}"></span>
    <span class="truncate">{store.priorityLabel(v.data.priority)}</span>
    <span class="ml-auto flex shrink-0 items-end gap-[2px] pl-1" title="Dificuldade {v.data.difficulty}/5">
      {#each [1, 2, 3, 4, 5] as n (n)}
        <span class="w-[2px] rounded-sm {n <= v.data.difficulty ? 'bg-zinc-500 dark:bg-zinc-400' : 'bg-zinc-200 dark:bg-zinc-700'}" style="height: {3 + n * 1.5}px"></span>
      {/each}
    </span>
  </span>
</td>
<td
  class="border-b border-zinc-100 px-2 py-2 text-zinc-500 tabular-nums dark:border-zinc-900"
  title={v.control_date ? `Data de controle: ${formatDate(v.control_date)}` : "Sem data de controle"}
>
  {#if v.control_date}{shortDate(v.control_date)}{:else}<span class="text-zinc-300 dark:text-zinc-700">—</span>{/if}
</td>
<td class="border-b border-zinc-100 px-2 py-2 dark:border-zinc-900">
  <span class="flex items-center gap-1">
    <Badges status={v.data.status} />
    {#if pv?.pr_summary[v.item_id]}
      {@const s = pv.pr_summary[v.item_id]}
      <span
        class="flex items-center gap-0.5 text-[10.5px] tabular-nums {PR_COLOR[s.kind]}"
        title="{s.label}: {(pv.prs[v.item_id] ?? []).map((p) => (p.state_label ? `${p.label} (${p.state_label.toLowerCase()})` : p.label)).join(', ')}"
      >
        {#if s.kind === "merged"}<GitMerge size={12} />{:else if s.kind === "closed"}<GitPullRequestClosed size={12} />{:else}<GitPullRequest size={12} />{/if}
        {#if s.kind === "partial"}{s.merged}/{s.total}{/if}
      </span>
    {/if}
  </span>
</td>
