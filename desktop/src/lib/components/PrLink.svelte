<script lang="ts" module>
  export const PR_STATE_CLASS = {
    merged: "bg-emerald-100 text-emerald-800 dark:bg-emerald-500/15 dark:text-emerald-300",
    open: "bg-cyan-100 text-cyan-800 dark:bg-cyan-500/15 dark:text-cyan-300",
    closed: "bg-zinc-100 text-zinc-500 dark:bg-zinc-800 dark:text-zinc-400",
  } as const;
</script>

<script lang="ts">
  // A pull request of an item: its label (opens the PR) and its GitHub status (GIANO-7).
  // Shared by the item detail and the item editor (GIANO-25).
  import { GitPullRequest, GitMerge, GitPullRequestClosed } from "@lucide/svelte";
  import { store } from "../state.svelte";
  import { api, errorMessage } from "../api";
  import { prContextMenu } from "../actions";
  import { formatDate } from "../format";
  import type { ItemPr } from "../types";

  let { pr }: { pr: ItemPr } = $props();

  let title = $derived.by(() => {
    if (!pr.checked_at) return "Status ainda não lido do GitHub";
    const merged = pr.merged_at ? `Mergeado em ${formatDate(pr.merged_at)}. ` : "";
    return `${merged}Lido do GitHub em ${formatDate(pr.checked_at)}`;
  });
</script>

<button
  class="code min-w-0 truncate text-left text-accent-600 hover:underline dark:text-accent-400"
  title={pr.url}
  onclick={() => api.openUrl(pr.url).catch((e) => store.toast(errorMessage(e), "error"))}
  oncontextmenu={(e) => prContextMenu(e, pr.url)}
>
  {pr.label}
</button>
{#if pr.state}
  <span class="inline-flex shrink-0 items-center gap-1 rounded px-1.5 py-px text-[11px] font-medium {PR_STATE_CLASS[pr.state]}" {title}>
    {#if pr.state === "merged"}<GitMerge size={11} />{:else if pr.state === "closed"}<GitPullRequestClosed size={11} />{:else}<GitPullRequest size={11} />{/if}
    {pr.state_label}
  </span>
{/if}
