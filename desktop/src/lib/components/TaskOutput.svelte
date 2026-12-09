<script lang="ts">
  // The end of a background task's output file: read again every 2 s while the task runs,
  // once more when it ends. Scrolls with the output unless the user scrolled up.
  import { tick } from "svelte";
  import { api, errorMessage } from "../api";

  let { path, running, fallback = "" }: { path: string; running: boolean; fallback?: string } = $props();

  let text = $state<string | null>(null);
  let gone = $state(false);
  let error = $state("");
  let box: HTMLPreElement | undefined = $state();

  async function read() {
    try {
      const out = await api.chatTaskOutput(path);
      const follow = !box || box.scrollHeight - box.scrollTop - box.clientHeight < 24;
      gone = out == null;
      text = out;
      error = "";
      await tick();
      if (follow && box) box.scrollTop = box.scrollHeight;
    } catch (e) {
      error = errorMessage(e);
    }
  }

  $effect(() => {
    void path;
    const live = running;
    read();
    if (!live) return;
    const timer = setInterval(read, 2000);
    return () => clearInterval(timer);
  });
</script>

{#if error}
  <p class="text-[11.5px] text-red-600 dark:text-red-400">{error}</p>
{:else if gone}
  <p class="text-[11.5px] text-zinc-400 italic">{fallback || "O arquivo de saída não existe mais."}</p>
{:else if text != null}
  <pre
    bind:this={box}
    class="max-h-72 overflow-auto rounded bg-zinc-50 p-2 font-mono text-[11px] break-all whitespace-pre-wrap select-text dark:bg-zinc-900">{text || "(sem saída ainda)"}</pre>
{/if}
