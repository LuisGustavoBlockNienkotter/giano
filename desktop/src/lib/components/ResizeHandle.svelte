<script lang="ts" module>
  /** Width saved for a resizable sidebar (per computer, `localStorage`), else `fallback`. */
  export function savedWidth(key: string, fallback: number): number {
    const v = Number(localStorage.getItem(key));
    return Number.isFinite(v) && v > 0 ? v : fallback;
  }

  /** Width of the item detail panel (GIANO-26), the same in the list and in a group. */
  export const DETAIL_WIDTH = { key: "giano.detailWidth", initial: 460, min: 340, max: 900, maxFraction: 0.6 } as const;
</script>

<script lang="ts">
  // Drag handle on the right edge of a sidebar (GIANO-20): the width follows the pointer,
  // double click goes back to the default, ←/→ adjust it from the keyboard. The width is kept
  // between `min` and `maxFraction` of the window (also when the window is resized) and saved
  // in `localStorage` under `storageKey`. `edge="left"` puts it on the left edge of a panel
  // docked on the right (the item detail, GIANO-26): dragging left widens it.
  import { onMount } from "svelte";

  let {
    width = $bindable(),
    min = 180,
    max = 480,
    maxFraction = 0.5,
    initial = 256,
    storageKey,
    label = "Redimensionar a barra lateral",
    edge = "right",
  }: {
    width: number;
    min?: number;
    max?: number;
    maxFraction?: number;
    initial?: number;
    storageKey: string;
    label?: string;
    edge?: "left" | "right";
  } = $props();

  // +1: the width grows to the right; -1: to the left.
  let dir = $derived(edge === "left" ? -1 : 1);

  let dragging = $state(false);
  let startX = 0;
  let startWidth = 0;
  let windowWidth = $state(window.innerWidth);

  let limit = $derived(Math.max(min, Math.min(max, Math.floor(windowWidth * maxFraction))));

  const clamp = (w: number) => Math.round(Math.max(min, Math.min(limit, w)));

  function set(w: number, save = true) {
    width = clamp(w);
    if (save) localStorage.setItem(storageKey, String(width));
  }

  onMount(() => {
    width = clamp(width);
    const onResize = () => {
      windowWidth = window.innerWidth;
      width = clamp(width);
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  });

  // No text selection anywhere while dragging.
  $effect(() => {
    if (!dragging) return;
    document.body.style.userSelect = "none";
    return () => (document.body.style.userSelect = "");
  });

  function down(e: PointerEvent) {
    if (e.button !== 0) return;
    e.preventDefault(); // no text selection while dragging
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    dragging = true;
    startX = e.clientX;
    startWidth = width;
  }

  function move(e: PointerEvent) {
    if (dragging) set(startWidth + dir * (e.clientX - startX), false);
  }

  function up(e: PointerEvent) {
    if (!dragging) return;
    dragging = false;
    (e.currentTarget as HTMLElement).releasePointerCapture(e.pointerId);
    set(width);
  }

  function keydown(e: KeyboardEvent) {
    const step = e.shiftKey ? 48 : 16;
    if (e.key === "ArrowLeft") set(width - dir * step);
    else if (e.key === "ArrowRight") set(width + dir * step);
    else if (e.key === "Home") set(min);
    else if (e.key === "End") set(limit);
    else if (e.key === "Enter") set(initial);
    else return;
    e.preventDefault();
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (a focusable separator is the ARIA pattern for a resizable splitter) -->
<div
  class="group absolute top-0 {edge === 'left' ? '-left-[3px]' : '-right-[3px]'} bottom-0 z-10 w-1.5 cursor-col-resize outline-none"
  role="separator"
  aria-orientation="vertical"
  aria-label={label}
  aria-valuenow={width}
  aria-valuemin={min}
  aria-valuemax={limit}
  tabindex="0"
  title="Arraste para mudar a largura · duplo clique volta ao padrão"
  onpointerdown={down}
  onpointermove={move}
  onpointerup={up}
  onpointercancel={up}
  ondblclick={() => set(initial)}
  onkeydown={keydown}
>
  <div
    class="mx-auto h-full w-0.5 transition-colors {dragging
      ? 'bg-accent-500'
      : 'bg-transparent group-hover:bg-accent-400/70 group-focus-visible:bg-accent-500'}"
  ></div>
</div>

{#if dragging}
  <!-- Keeps the resize cursor over the whole window (iframes/text don't steal it). -->
  <div class="fixed inset-0 z-50 cursor-col-resize"></div>
{/if}
