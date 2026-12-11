<script lang="ts">
  // Confirm dialogs, toasts and the progress overlay (driven by `store`).
  import { CircleCheck, CircleAlert, Info, LoaderCircle } from "@lucide/svelte";
  import { store } from "../state.svelte";

  let confirmButtons: Record<number, HTMLButtonElement> = $state({});

  $effect(() => {
    const top = store.dialogs.at(-1);
    if (top) queueMicrotask(() => confirmButtons[top.id]?.focus());
  });

  // Context menu (GIANO-16): kept inside the window, closed by a click elsewhere, Esc,
  // scrolling or the window losing focus.
  let menuEl: HTMLDivElement | undefined = $state();
  let menuPos = $state({ x: 0, y: 0 });
  let menuActive = $state(0);

  $effect(() => {
    const m = store.contextMenu;
    if (!m || !menuEl) return;
    const r = menuEl.getBoundingClientRect();
    menuPos = {
      x: Math.max(4, Math.min(m.x, window.innerWidth - r.width - 4)),
      y: Math.max(4, Math.min(m.y, window.innerHeight - r.height - 4)),
    };
    menuActive = 0;
    menuEl.focus();
  });

  function closeMenu() {
    store.contextMenu = null;
  }

  function pickMenu(i: number) {
    const it = store.contextMenu?.items[i];
    closeMenu();
    void it?.run();
  }

  function menuKey(e: KeyboardEvent) {
    const n = store.contextMenu?.items.length ?? 0;
    if (!n) return;
    e.stopPropagation();
    if (e.key === "Escape") closeMenu();
    else if (e.key === "ArrowDown") menuActive = (menuActive + 1) % n;
    else if (e.key === "ArrowUp") menuActive = (menuActive - 1 + n) % n;
    else if (e.key === "Enter") pickMenu(menuActive);
    else return;
    e.preventDefault();
  }
</script>

<svelte:window
  onmousedown={(e) => {
    if (store.contextMenu && !menuEl?.contains(e.target as Node)) closeMenu();
  }}
  onblur={() => store.contextMenu && closeMenu()}
  onresize={() => store.contextMenu && closeMenu()}
  onwheel={() => store.contextMenu && closeMenu()}
/>

{#if store.contextMenu}
  <div
    bind:this={menuEl}
    class="card fixed z-[80] min-w-48 overflow-hidden py-1 shadow-xl outline-none"
    style="left: {menuPos.x || store.contextMenu.x}px; top: {menuPos.y || store.contextMenu.y}px"
    role="menu"
    tabindex="-1"
    onkeydown={menuKey}
    oncontextmenu={(e) => e.preventDefault()}
  >
    {#each store.contextMenu.items as it, i (i)}
      <button
        class="flex w-full items-center px-3 py-1.5 text-left text-[13px] {i === menuActive ? 'bg-zinc-100 dark:bg-zinc-800' : ''}"
        role="menuitem"
        onmouseenter={() => (menuActive = i)}
        onclick={() => pickMenu(i)}>{it.label}</button
      >
    {/each}
  </div>
{/if}

{#each store.dialogs as d (d.id)}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="fixed inset-0 z-50 flex items-center justify-center bg-zinc-950/40 px-4 backdrop-blur-[2px] dark:bg-black/60"
    onkeydown={(e) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        store.closeDialog(d.id, false);
      }
    }}
  >
    <div class="card w-full max-w-md p-5 shadow-2xl" role="alertdialog" aria-modal="true" aria-label={d.title}>
      <h2 class="font-display text-[15px] font-semibold">{d.title}</h2>
      <p class="mt-2 text-[13px] leading-relaxed whitespace-pre-line text-zinc-600 select-text dark:text-zinc-300">
        {d.message}
      </p>
      <div class="mt-5 flex justify-end gap-2">
        {#if d.cancelLabel}
          <button class="btn-secondary" onclick={() => store.closeDialog(d.id, false)}>{d.cancelLabel}</button>
        {/if}
        <button
          bind:this={confirmButtons[d.id]}
          class={d.danger ? "btn-danger" : "btn-primary"}
          onclick={() => store.closeDialog(d.id, true)}>{d.confirmLabel}</button
        >
      </div>
    </div>
  </div>
{/each}

{#if store.busy}
  <div class="fixed inset-0 z-[60] flex items-center justify-center bg-zinc-950/30 backdrop-blur-[1px] dark:bg-black/50">
    <div class="card w-80 p-5 shadow-2xl">
      <div class="flex items-center gap-2.5">
        <LoaderCircle size={18} class="animate-spin text-accent-600" />
        <span class="text-[13px] font-medium">{store.busy.title}</span>
      </div>
      {#if store.busy.total > 0}
        <div class="mt-4 h-1.5 overflow-hidden rounded-full bg-zinc-100 dark:bg-zinc-800">
          <div
            class="h-full rounded-full bg-accent-500 transition-[width] duration-200"
            style="width: {Math.round((store.busy.done / store.busy.total) * 100)}%"
          ></div>
        </div>
        <p class="mt-2 text-xs text-zinc-500">{store.busy.done} de {store.busy.total}</p>
      {/if}
    </div>
  </div>
{/if}

<div class="pointer-events-none fixed right-4 bottom-4 z-[70] flex w-96 flex-col items-end gap-2">
  {#each store.toasts as t (t.id)}
    <div
      class="card pointer-events-auto flex max-w-full items-start gap-2.5 px-3.5 py-2.5 text-[13px] shadow-lg select-text"
    >
      {#if t.kind === "error"}
        <CircleAlert size={16} class="mt-0.5 shrink-0 text-red-500" />
      {:else if t.kind === "success"}
        <CircleCheck size={16} class="mt-0.5 shrink-0 text-emerald-500" />
      {:else}
        <Info size={16} class="mt-0.5 shrink-0 text-accent-500" />
      {/if}
      <span class="min-w-0 break-words">{t.message}</span>
    </div>
  {/each}
</div>
