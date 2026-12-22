<script lang="ts" module>
  import type { ItemView } from "../lib/types";

  type SortColumn = "id" | "title" | "type" | "priority" | "control" | "status" | "tags";

  // Kept while switching views (the TUI keeps its filters too).
  const filters = $state({
    text: "",
    type: "",
    status: "",
    priority: "",
    tag: "",
    difficulty: "",
    hideClosed: true,
    // Items whose PRs were merged (GIANO-7) and are not done yet: candidates to close.
    prMerged: false,
    // The archive is mostly done/discarded items: don't hide them there by default.
    archiveHideClosed: false,
    // Group (GIANO-18.3): "" = any, "none" = items without a group, else the group's id.
    group: "",
    // The list grouped by group: foldable sections, items without a group last.
    byGroup: false,
  });
  // Folded sections of the grouped list (`g<id>` / `none`), kept while switching views.
  const folded = $state<Record<string, boolean>>({});
  const sort = $state<{ column: SortColumn; reverse: boolean }>({ column: "priority", reverse: false });
</script>

<script lang="ts">
  import { tick } from "svelte";
  import { SvelteSet } from "svelte/reactivity";
  import {
    Plus,
    FileCode2,
    Sparkles,
    Search,
    X,
    ChevronDown,
    ChevronUp,
    ChevronRight,
    History,
    GitCommitVertical,
    ListChecks,
    Archive,
    FolderOpen,
    GitMerge,
    CircleCheck,
    MessageSquareQuote,
    Bot,
    Layers,
    RefreshCw,
    LoaderCircle,
    MessageSquarePlus,
    ListFilter,
  } from "@lucide/svelte";
  import { store } from "../lib/state.svelte";
  import { api } from "../lib/api";
  import { parseRanges, CLOSED, plural } from "../lib/format";
  import { newItem, editItem, newAddendum, deleteItem, toggleArchive, setStatus, citeInChat, developInChat } from "../lib/actions";
  import { STATUS_DOT } from "../lib/components/Badges.svelte";
  import Menu from "../lib/components/Menu.svelte";
  import ItemDetail from "./ItemDetail.svelte";
  import ResizeHandle, { savedWidth, DETAIL_WIDTH } from "../lib/components/ResizeHandle.svelte";
  import ItemCells from "../lib/components/ItemCells.svelte";
  import { GROUP_BAR, groupSummary, groupTooltip, groupBarMenu, openGroup } from "../lib/groups";
  import type { ItemGroup, StatusValue } from "../lib/types";

  const PRIORITY_RANK = { critical: 0, high: 1, medium: 2, low: 3 } as const;
  const STATUS_RANK = { open: 0, analysis: 1, approved: 2, in_progress: 3, developed: 4, done: 5, discarded: 6 } as const;

  let marked = new SvelteSet<number>();
  let anchorId: number | null = null;
  let filterInput: HTMLInputElement | undefined = $state();
  let statusMenu: ReturnType<typeof Menu> | undefined = $state();
  let tableBody: HTMLTableSectionElement | undefined = $state();

  let pv = $derived(store.pv);
  // Archived groups leave the list (bar, filter, sections; GIANO-18.3): their items stay.
  let activeGroups = $derived((pv?.groups ?? []).filter((g) => !g.archived));
  let groupOf = $derived.by(() => {
    const out = new Map<number, ItemGroup>();
    for (const [id, g] of store.groupOf) if (!g.archived) out.set(id, g);
    return out;
  });
  // A group filter whose group is gone (deleted, archived, another project) is dropped.
  $effect(() => {
    if (filters.group && filters.group !== "none" && !activeGroups.some((g) => String(g.id) === filters.group)) filters.group = "";
  });
  let all = $derived(pv?.items ?? []);
  let list = $derived(all.filter((v) => v.data.archived === store.showArchive));
  let archivedCount = $derived(all.filter((v) => v.data.archived).length);
  let difficulty = $derived(filters.difficulty.trim() ? parseRanges(filters.difficulty) : null);
  let difficultyInvalid = $derived(!!filters.difficulty.trim() && !difficulty);
  let hideClosed = $derived(store.showArchive ? filters.archiveHideClosed : filters.hideClosed);
  let projectTags = $derived([...new Set(list.flatMap((v) => v.data.tags))].sort());

  function matches(v: ItemView): boolean {
    const d = v.data;
    if (filters.type && d.type !== filters.type) return false;
    if (filters.status && d.status !== filters.status) return false;
    if (filters.priority && d.priority !== filters.priority) return false;
    if (filters.tag && !d.tags.includes(filters.tag)) return false;
    if (difficulty && !difficulty.has(d.difficulty)) return false;
    if (hideClosed && !filters.status && CLOSED.includes(d.status)) return false;
    if (filters.prMerged && (pv?.pr_summary[v.item_id]?.kind !== "merged" || CLOSED.includes(d.status))) return false;
    const group = groupOf.get(v.item_id);
    if (filters.group === "none" ? !!group : filters.group && String(group?.id) !== filters.group) return false;
    const q = filters.text.trim().toLowerCase();
    if (q) {
      // The group's code and name too (GIANO-18.3).
      const hay = `${v.code} ${d.title} ${d.tags.join(" ")} ${group ? `${group.code} ${group.name}` : ""}`.toLowerCase();
      if (!q.split(/\s+/).every((w) => hay.includes(w))) return false;
    }
    return true;
  }

  function keyOf(v: ItemView): (string | number)[] {
    const d = v.data;
    switch (sort.column) {
      case "title":
        return [d.title.toLowerCase()];
      case "type":
        return [store.typeLabel(d.type), v.number, v.addendum];
      case "priority":
        return [PRIORITY_RANK[d.priority], v.number, v.addendum];
      case "control":
        // Items without a control date go last.
        return [v.control_date ?? "~", v.number, v.addendum];
      case "status":
        return [STATUS_RANK[d.status], v.number, v.addendum];
      case "tags":
        return [d.tags.join(", "), v.number, v.addendum];
      default:
        return [v.number, v.addendum];
    }
  }

  function cmp(a: ItemView, b: ItemView): number {
    const ka = keyOf(a);
    const kb = keyOf(b);
    for (let i = 0; i < ka.length; i++) {
      if (ka[i] < kb[i]) return sort.reverse ? 1 : -1;
      if (ka[i] > kb[i]) return sort.reverse ? -1 : 1;
    }
    return 0;
  }

  let visible = $derived(list.filter(matches).sort(cmp));

  /** The grouped list (GIANO-18.3): one section per group with visible items (by number),
   * then the items without a group. `null` = not grouped. */
  let sections = $derived.by(() => {
    if (!filters.byGroup) return null;
    const byGroup = new Map<number, ItemView[]>();
    const loose: ItemView[] = [];
    for (const v of visible) {
      const g = groupOf.get(v.item_id);
      if (!g) loose.push(v);
      else if (byGroup.has(g.id)) byGroup.get(g.id)!.push(v);
      else byGroup.set(g.id, [v]);
    }
    const out: { key: string; group: ItemGroup | null; items: ItemView[] }[] = activeGroups
      .filter((g) => byGroup.has(g.id))
      .map((g) => ({ key: `g${g.id}`, group: g, items: byGroup.get(g.id)! }));
    if (loose.length) out.push({ key: "none", group: null, items: loose });
    return out;
  });
  /** The rows on screen, in order (folded sections left out): keyboard and Shift+click. */
  let ordered = $derived(sections ? sections.flatMap((s) => (folded[s.key] ? [] : s.items)) : visible);
  // Candidates to close: PR merged on GitHub, item not done/discarded yet.
  let prMergedCount = $derived(
    list.filter((v) => pv?.pr_summary[v.item_id]?.kind === "merged" && !CLOSED.includes(v.data.status)).length,
  );

  /** "Concluir" from the "PR mergeado" filter: the user decides, nothing moves by itself. */
  async function concludeVisible() {
    const items = visible;
    const ok = await store.confirm(
      items.length === 1
        ? `Passar ${items[0].code} para ${store.statusLabel("done")}?`
        : `Passar os ${items.length} itens com PR mergeado para ${store.statusLabel("done")} (numa revisão só)?`,
      { title: "Concluir", confirmLabel: "Concluir" },
    );
    if (ok) await setStatus(items, "done");
  }
  let selected = $derived(all.find((v) => v.item_id === store.selectedItemId) ?? null);
  let markedItems = $derived(visible.filter((v) => marked.has(v.item_id)));
  let filtersActive = $derived(
    !!(filters.text || filters.type || filters.status || filters.priority || filters.tag || filters.difficulty || filters.prMerged || filters.group),
  );

  // Keep a valid selection. When the selected item leaves this view (deleted, or archived /
  // restored here or on another computer), select its neighbour in the list as it was, so the
  // next action (Z, Del...) never falls on the item that just left. Not reactive on purpose.
  let previousIds: number[] = [];
  $effect(() => {
    const ids = ordered.map((v) => v.item_id);
    const sel = store.selectedItemId;
    const current = sel == null ? undefined : all.find((v) => v.item_id === sel);
    if (!current || current.data.archived !== store.showArchive) {
      store.selectedItemId = neighbour(previousIds, sel, new Set(ids)) ?? ids[0] ?? null;
    }
    previousIds = ids;
  });

  /** The first item after `id` (else before it) in `order` that is still in `present`. */
  function neighbour(order: number[], id: number | null, present: Set<number>): number | undefined {
    const at = id == null ? -1 : order.indexOf(id);
    if (at < 0) return undefined;
    return order.slice(at + 1).find((x) => present.has(x)) ?? order.slice(0, at).reverse().find((x) => present.has(x));
  }

  // A different list (project, revision, archive): the multi-selection does not carry over.
  let context = $derived(`${pv?.project.id}:${pv?.rev}:${store.showArchive}`);
  $effect(() => {
    context;
    marked.clear();
  });

  function setSort(column: SortColumn) {
    if (sort.column === column) sort.reverse = !sort.reverse;
    else {
      sort.column = column;
      sort.reverse = false;
    }
  }

  // The filters popover (GIANO-26): closes on a click outside it.
  let filtersOpen = $state(false);
  let filtersBox: HTMLDivElement | undefined = $state();
  $effect(() => {
    if (!filtersOpen) return;
    const away = (e: PointerEvent) => {
      if (filtersBox && !filtersBox.contains(e.target as Node)) filtersOpen = false;
    };
    window.addEventListener("pointerdown", away, true);
    return () => window.removeEventListener("pointerdown", away, true);
  });
  // Filters set in the popover (the text field is outside it), for the icon's counter.
  let filterCount = $derived(
    [filters.type, filters.status, filters.priority, filters.tag, filters.difficulty.trim(), filters.group, filters.prMerged, filters.byGroup].filter(Boolean).length,
  );

  function clearFilters() {
    Object.assign(filters, { text: "", type: "", status: "", priority: "", tag: "", difficulty: "", prMerged: false, group: "" });
  }

  async function select(id: number, scroll = true) {
    store.selectedItemId = id;
    if (scroll) {
      await tick();
      tableBody?.querySelector(`[data-id="${id}"]`)?.scrollIntoView({ block: "nearest" });
    }
  }

  function clickRow(e: MouseEvent, v: ItemView) {
    if (e.ctrlKey || e.metaKey) {
      toggleMark(v.item_id);
      anchorId = v.item_id;
    } else if (e.shiftKey && anchorId != null) {
      const ids = ordered.map((x) => x.item_id);
      const [a, b] = [ids.indexOf(anchorId), ids.indexOf(v.item_id)].sort((x, y) => x - y);
      if (a >= 0) for (const id of ids.slice(a, b + 1)) marked.add(id);
    } else {
      anchorId = v.item_id;
    }
    select(v.item_id, false);
  }

  function toggleMark(id: number) {
    if (marked.has(id)) marked.delete(id);
    else marked.add(id);
  }

  function move(delta: number, extend = false) {
    if (!ordered.length) return;
    const idx = ordered.findIndex((v) => v.item_id === store.selectedItemId);
    const next = ordered[Math.max(0, Math.min(ordered.length - 1, (idx < 0 ? 0 : idx) + delta))];
    if (extend) {
      if (selected) marked.add(selected.item_id);
      marked.add(next.item_id);
    }
    select(next.item_id);
  }

  /** The items an action applies to: the marked ones, or the selected one. */
  function targets(): ItemView[] {
    if (markedItems.length) return markedItems;
    return selected ? [selected] : [];
  }

  async function applyStatus(value: string) {
    const items = targets();
    if (!items.length) return;
    if (await setStatus(items, value as StatusValue)) marked.clear();
  }

  /** "Adicionar ao grupo…" (G): the marked items, or the selected one. */
  function addTargetsToGroup() {
    const items = targets();
    if (!items.length || store.showArchive || store.readOnly) return;
    store.addToGroup = { itemIds: items.map((v) => v.item_id), onDone: () => marked.clear() };
  }

  async function archiveTargets() {
    if (await toggleArchive(targets())) marked.clear();
  }

  /** "Atualizar repositório" (GIANO-24): the repository screen's "Atualizar e verificar"
   * (pull + Claude, the check dialog opens at the end); without a folder on this computer it
   * opens the repository screen to link one. */
  async function updateRepo() {
    if (store.repoRun) return;
    if (store.repoInfo?.project_id !== store.projectId) await store.loadRepo();
    const info = store.repoInfo;
    if (!info?.path || !info.path_exists) {
      store.toast("Vincule a pasta do repositório deste projeto neste computador.", "info");
      store.view = "repo";
      return;
    }
    await store.runCheck(true);
  }

  /** "Novo chat": the chat screen with a new conversation (like its "+ Novo chat"). */
  function newChat() {
    const id = store.projectId;
    if (id == null) return;
    store.lastChat = { ...store.lastChat, [id]: null };
    store.view = "chat";
  }

  /**
   * HTML export. With items marked in the list, the dialog starts with only them; `quick`
   * skips the options and only generates the file of the marked items. The archive is never
   * exported (archived items are refused), so there the marks don't count.
   */
  function exportHtml(quick = false) {
    const itemIds = store.showArchive || !markedItems.length ? null : markedItems.map((v) => v.item_id);
    if (quick && !itemIds) return;
    store.exportHtml = { itemIds, quick };
  }

  function toggleArchiveView() {
    store.showArchive = !store.showArchive;
    store.selectedItemId = null;
  }

  function keydown(e: KeyboardEvent) {
    if (store.overlayOpen || e.altKey) return;
    const el = e.target as HTMLElement;
    const typing =
      (el.tagName === "INPUT" && !["checkbox", "radio", "button"].includes((el as HTMLInputElement).type)) ||
      el.tagName === "TEXTAREA" ||
      el.tagName === "SELECT" ||
      el.isContentEditable;
    if (typing) {
      if (e.key === "Escape") el.blur();
      if (e.key === "ArrowDown" && el === filterInput) {
        el.blur();
        move(0);
      }
      return;
    }
    const mod = e.ctrlKey || e.metaKey;
    const key = e.key.length === 1 ? e.key.toLowerCase() : e.key;
    if (mod && key === "a") {
      e.preventDefault();
      for (const v of visible) marked.add(v.item_id);
      return;
    }
    if (mod) return;
    const handlers: Record<string, () => void> = {
      ArrowDown: () => move(1, e.shiftKey),
      ArrowUp: () => move(-1, e.shiftKey),
      PageDown: () => move(15),
      PageUp: () => move(-15),
      Home: () => move(-1e6),
      End: () => move(1e6),
      " ": () => selected && toggleMark(selected.item_id),
      Escape: () => marked.clear(),
      Enter: () => selected && editItem(selected),
      e: () => selected && editItem(selected),
      n: () => newItem(),
      d: () => selected && newAddendum(selected),
      Delete: () => selected && deleteItem(selected),
      z: () => archiveTargets(),
      s: () => statusMenu?.show(),
      v: () => toggleArchiveView(),
      f: () => filterInput?.focus(),
      "/": () => (store.searchOpen = true),
      r: () => (store.view = "revisions"),
      l: () => store.showRevision(null),
      x: () => exportHtml(e.shiftKey),
      c: () => (store.exportClaude = { noteIds: null }),
      a: () => (store.view = "notes"),
      g: () => addTargetsToGroup(),
    };
    const h = handlers[key];
    if (h) {
      e.preventDefault();
      h();
    }
  }

  const columns: { key: SortColumn; label: string; class: string }[] = [
    { key: "id", label: "ID", class: "w-[88px]" },
    { key: "title", label: "Título", class: "" },
    { key: "type", label: "Tipo", class: "w-[84px]" },
    { key: "priority", label: "Prioridade", class: "w-[118px]" },
    { key: "control", label: "Controle", class: "w-[76px]" },
    { key: "status", label: "Status", class: "w-[144px]" },
  ];

  let statusItems = $derived(
    (store.meta?.statuses ?? []).map((s, i) => ({
      value: s.value,
      label: s.label,
      dot: STATUS_DOT[s.value as StatusValue],
      hint: String(i + 1),
      current: targets().length === 1 && targets()[0].data.status === s.value,
    })),
  );
  let statusHeading = $derived.by(() => {
    const t = targets();
    return t.length === 1 ? `Mudar status de ${t[0].code}` : `Mudar status de ${t.length} itens`;
  });

  // Width of the detail panel (GIANO-26): resizable, saved per computer, shared with the
  // list / the group screen.
  let detailWidth = $state(savedWidth(DETAIL_WIDTH.key, DETAIL_WIDTH.initial));
</script>

<svelte:window onkeydown={keydown} />

{#if !pv}
  <div class="flex h-full flex-col items-center justify-center gap-4 p-8 text-center">
    {#if store.projects.length === 0}
      <div class="flex h-12 w-12 items-center justify-center rounded-2xl bg-accent-100 text-accent-600 dark:bg-accent-500/15">
        <FolderOpen size={22} />
      </div>
      <div>
        <h1 class="font-display text-lg font-semibold">Bem-vindo ao Giano</h1>
        <p class="mt-1 max-w-sm text-[13px] text-zinc-500">
          Crie o primeiro projeto para começar a lista de melhorias, ou gere dados de exemplo para conhecer o app.
        </p>
      </div>
      <div class="flex gap-2">
        <button class="btn-primary" onclick={() => (store.projectDialog = { project: null })}><Plus size={14} /> Novo projeto</button>
        <button
          class="btn-secondary"
          onclick={() =>
            store.withBusy("Gerando dados de exemplo…", async () => {
              await api.createDemo();
              await store.loadProjects();
              store.toast("Projetos de exemplo LOJA e RH criados.");
            })}><Sparkles size={14} /> Dados de exemplo</button
        >
      </div>
    {:else}
      <p class="text-sm text-zinc-400">Selecione um projeto.</p>
    {/if}
  </div>
{:else}
  <div class="relative flex h-full min-h-0 flex-col">
    {#if pv.rev < pv.latest_rev}
      <div class="flex items-center gap-3 border-b border-amber-200 bg-amber-50 px-5 py-2 text-[13px] text-amber-900 dark:border-amber-500/20 dark:bg-amber-500/10 dark:text-amber-200">
        <History size={15} />
        <span class="flex-1"><strong>Rev. {pv.rev} de {pv.latest_rev}</strong> — somente leitura{pv.revision ? `: ${pv.revision.title}` : ""}</span>
        <button class="btn h-7 bg-amber-100 px-2.5 hover:bg-amber-200 dark:bg-amber-500/20 dark:hover:bg-amber-500/30" onclick={() => store.showRevision(null)}>
          Voltar à última <span class="kbd">L</span>
        </button>
      </div>
    {/if}

    {#if pv.rev === pv.latest_rev && pv.revision?.is_open}
      {@const n = pv.revision.changes.length}
      <div class="flex items-center gap-3 border-b border-sky-200 bg-sky-50 px-5 py-2 text-[13px] text-sky-900 dark:border-sky-500/20 dark:bg-sky-500/10 dark:text-sky-200">
        <GitCommitVertical size={15} />
        <span class="min-w-0 flex-1 truncate">
          <strong>Rev. {pv.revision.number} em aberto</strong>{pv.revision.summary ? ` — ${pv.revision.summary}` : ""}
          <span class="text-sky-700/80 dark:text-sky-300/80">· {plural(n, "alteração", "alterações")} · as mudanças do dia entram nesta revisão; ela fecha na virada do dia, numa exportação ou à mão</span>
        </span>
        <button class="btn h-7 bg-sky-100 px-2.5 hover:bg-sky-200 dark:bg-sky-500/20 dark:hover:bg-sky-500/30" onclick={() => (store.revisionDialog = "close")}>
          Fechar revisão
        </button>
      </div>
    {/if}

    <!-- toolbar -->
    <div class="flex flex-wrap items-center gap-2 border-b border-zinc-200/80 px-5 py-2 dark:border-zinc-800">
      <div class="flex rounded-lg bg-zinc-200/60 p-0.5 dark:bg-zinc-800">
        <button
          class="h-7 rounded-md px-3 text-[13px] font-medium {!store.showArchive ? 'bg-white shadow-xs dark:bg-zinc-700' : 'text-zinc-500'}"
          onclick={() => store.showArchive && toggleArchiveView()}>Lista</button
        >
        <button
          class="flex h-7 items-center gap-1.5 rounded-md px-3 text-[13px] font-medium {store.showArchive ? 'bg-white shadow-xs dark:bg-zinc-700' : 'text-zinc-500'}"
          onclick={() => !store.showArchive && toggleArchiveView()}
          title="Alternar lista / arquivo (V)"><Archive size={13} /> Arquivo {#if archivedCount}<span class="text-[11px] text-zinc-400">{archivedCount}</span>{/if}</button
        >
      </div>

      <div class="relative w-52">
        <Search size={14} class="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-zinc-400" />
        <input bind:this={filterInput} class="input h-7 pl-8" placeholder="Filtrar (F)" bind:value={filters.text} />
      </div>

      <!-- Filters in a popover (GIANO-26): the same `filters`, stacked with labels. -->
      <div class="relative" bind:this={filtersBox}>
        <button
          class="relative flex h-7 w-8 items-center justify-center rounded-md border {filterCount
            ? 'border-accent-300 bg-accent-50 text-accent-700 dark:border-accent-500/30 dark:bg-accent-500/10 dark:text-accent-300'
            : 'border-zinc-200 text-zinc-500 hover:bg-zinc-100 dark:border-zinc-700 dark:hover:bg-zinc-800'}"
          onclick={() => (filtersOpen = !filtersOpen)}
          title={filterCount ? `Filtros (${filterCount} ativo${filterCount === 1 ? "" : "s"})` : "Filtros"}
          aria-label="Filtros"
          aria-expanded={filtersOpen}
        >
          <ListFilter size={14} />
          {#if filterCount}
            <span class="absolute -top-1.5 -right-1.5 flex h-4 min-w-4 items-center justify-center rounded-full bg-accent-600 px-1 text-[10px] font-semibold text-white">{filterCount}</span>
          {/if}
        </button>
        {#if filtersOpen}
          <!-- svelte-ignore a11y_no_static_element_interactions -->
          <div
            class="absolute top-9 left-0 z-30 w-72 space-y-2.5 rounded-lg border border-zinc-200 bg-white p-3 text-[12.5px] shadow-lg dark:border-zinc-700 dark:bg-zinc-900"
            onkeydown={(e) => {
              if (e.key === "Escape") {
                e.stopPropagation();
                filtersOpen = false;
              }
            }}
          >
            <label class="block">
              <span class="field-label">Tipo</span>
              <select class="input h-7" bind:value={filters.type}>
                <option value="">Todos</option>
                {#each store.meta?.item_types ?? [] as t (t.value)}<option value={t.value}>{t.label}</option>{/each}
              </select>
            </label>
            <label class="block">
              <span class="field-label">Status</span>
              <select class="input h-7" bind:value={filters.status}>
                <option value="">Todos</option>
                {#each store.meta?.statuses ?? [] as st (st.value)}<option value={st.value}>{st.label}</option>{/each}
              </select>
            </label>
            <label class="block">
              <span class="field-label">Prioridade</span>
              <select class="input h-7" bind:value={filters.priority}>
                <option value="">Todas</option>
                {#each store.meta?.priorities ?? [] as pr (pr.value)}<option value={pr.value}>{pr.label}</option>{/each}
              </select>
            </label>
            <label class="block">
              <span class="field-label">Dificuldade</span>
              <input
                class="input h-7 {difficultyInvalid ? 'border-red-400 focus:border-red-500 focus:ring-red-500/15' : ''}"
                placeholder="Ex.: 1,3-5"
                bind:value={filters.difficulty}
              />
            </label>
            <label class="block">
              <span class="field-label">Tag</span>
              <select class="input h-7" bind:value={filters.tag}>
                <option value="">Todas</option>
                {#each projectTags as t (t)}<option value={t}>#{t}</option>{/each}
              </select>
            </label>
            {#if activeGroups.length}
              <label class="block">
                <span class="field-label">Grupo</span>
                <select class="input h-7" bind:value={filters.group}>
                  <option value="">Todos</option>
                  <option value="none">Sem grupo</option>
                  {#each activeGroups as g (g.id)}<option value={String(g.id)}>{g.code} · {g.name}</option>{/each}
                </select>
              </label>
            {/if}
            {#if !store.showArchive}
              <label class="flex items-center gap-2 text-zinc-700 dark:text-zinc-300" title="Só os itens com PR mergeado no GitHub que ainda não foram concluídos">
                <input type="checkbox" class="accent-accent-600" bind:checked={filters.prMerged} />
                <GitMerge size={13} class="text-zinc-400" /> PR mergeado
                {#if prMergedCount}<span class="text-[11px] text-zinc-400">{prMergedCount}</span>{/if}
              </label>
            {/if}
            <label class="flex items-center gap-2 text-zinc-700 dark:text-zinc-300">
              {#if store.showArchive}
                <input type="checkbox" class="accent-accent-600" bind:checked={filters.archiveHideClosed} />
              {:else}
                <input type="checkbox" class="accent-accent-600" bind:checked={filters.hideClosed} />
              {/if}
              Ocultar concluídos/descartados
            </label>
            {#if activeGroups.length}
              <label class="flex items-center gap-2 text-zinc-700 dark:text-zinc-300" title="Seções recolhíveis; itens sem grupo no fim">
                <input type="checkbox" class="accent-accent-600" bind:checked={filters.byGroup} />
                <Layers size={13} class="text-zinc-400" /> Agrupar por grupo (seções)
              </label>
            {/if}
            {#if filtersActive}
              <div class="border-t border-zinc-100 pt-2 dark:border-zinc-800">
                <button class="btn-ghost h-7 px-2" onclick={clearFilters}><X size={13} /> Limpar filtros</button>
              </div>
            {/if}
          </div>
        {/if}
      </div>
      {#if !store.showArchive && filters.prMerged && visible.length && !store.readOnly}
        <button class="btn-ghost h-7 px-2 text-emerald-700 dark:text-emerald-400" onclick={() => concludeVisible()} title="Passa para Concluído os itens filtrados (numa revisão só)">
          <CircleCheck size={13} /> Concluir {visible.length === 1 ? "o item" : `os ${visible.length}`}
        </button>
      {/if}
      {#if !store.showArchive && !store.readOnly}
        <button
          class="flex h-7 items-center gap-1.5 rounded-md border border-transparent px-2 text-[12.5px] text-zinc-600 hover:bg-zinc-100 dark:text-zinc-400 dark:hover:bg-zinc-800"
          onclick={() => (store.suggestGroups = true)}
          title="O Claude propõe grupos dos itens em aberto fora de grupos (por tema, tags e arquivos); você revisa e aceita cada um"
        >
          <Sparkles size={13} /> Sugerir grupos
        </button>
      {/if}
      {#if filtersActive}
        <button class="btn-ghost h-7 px-2" onclick={clearFilters} title="Limpar filtros"><X size={13} /> Limpar</button>
      {/if}
      <span class="ml-auto text-xs text-zinc-400">{visible.length} de {list.length}</span>
    </div>

    <div class="flex min-h-0 flex-1">
      <!-- table -->
      <div class="flex min-w-0 flex-1 flex-col">
        {#if markedItems.length}
          <div class="flex items-center gap-3 border-b border-accent-200 bg-accent-50 px-5 py-1.5 text-[13px] dark:border-accent-500/20 dark:bg-accent-500/10">
            <ListChecks size={15} class="text-accent-600" />
            <span class="font-medium">{plural(markedItems.length, "item selecionado", "itens selecionados")}</span>
            <span class="text-xs text-zinc-500">Ctrl+clique, Shift+clique, Espaço, Ctrl+A</span>
            <span class="flex-1"></span>
            {#if !store.showArchive}
              <button class="btn-ghost h-7 px-2" onclick={() => exportHtml(true)} title="Gera o HTML só com os itens selecionados, sem mudar status nem data de controle">
                <FileCode2 size={13} /> Gerar HTML <span class="kbd">Shift X</span>
              </button>
            {/if}
            {#if !store.showArchive && !store.readOnly}
              <button class="btn-ghost h-7 px-2" onclick={() => (store.addToGroup = { itemIds: markedItems.map((v) => v.item_id), onDone: () => marked.clear() })} title="Põe os itens selecionados num grupo (G)">
                <Layers size={13} /> Adicionar ao grupo… <span class="kbd">G</span>
              </button>
            {/if}
            <button class="btn-ghost h-7 px-2" onclick={() => citeInChat(markedItems)} title="Levar os itens para o chat do projeto">
              <MessageSquareQuote size={13} /> Citar no chat
            </button>
            {#if markedItems.length === 1 && !store.readOnly && !markedItems[0].data.archived}
              <button class="btn-ghost h-7 px-2" onclick={() => developInChat(markedItems[0])} title="Abre um chat novo do projeto que desenvolve o item numa branch nova">
                <Bot size={13} /> Desenvolver em novo chat
              </button>
            {/if}
            <button class="btn-ghost h-7 px-2" onclick={() => marked.clear()}>Limpar <span class="kbd">Esc</span></button>
          </div>
        {/if}
        <div class="min-h-0 flex-1 overflow-auto pb-16">
          <table class="w-full min-w-[600px] table-fixed border-separate border-spacing-0 text-[13px]">
            <thead class="sticky top-0 z-10 bg-zinc-50/95 backdrop-blur dark:bg-zinc-950/95">
              <tr>
                <th class="w-9 border-b border-zinc-200 pl-4 dark:border-zinc-800">
                  <input
                    type="checkbox"
                    class="accent-accent-600"
                    checked={visible.length > 0 && markedItems.length === visible.length}
                    onchange={(e) => {
                      if ((e.target as HTMLInputElement).checked) for (const v of visible) marked.add(v.item_id);
                      else marked.clear();
                    }}
                  />
                </th>
                {#each columns as c (c.key)}
                  <th class="{c.class} border-b border-zinc-200 px-2 py-2 text-left text-[11.5px] font-semibold text-zinc-500 dark:border-zinc-800">
                    <button class="inline-flex items-center gap-0.5 hover:text-zinc-900 dark:hover:text-zinc-100" onclick={() => setSort(c.key)}>
                      {c.label}
                      {#if sort.column === c.key}
                        {#if sort.reverse}<ChevronUp size={12} />{:else}<ChevronDown size={12} />{/if}
                      {/if}
                    </button>
                  </th>
                {/each}
              </tr>
            </thead>
            {#snippet itemRow(v: ItemView)}
              {@const isSel = v.item_id === store.selectedItemId}
              {@const isMarked = marked.has(v.item_id)}
              {@const group = groupOf.get(v.item_id)}
              <tr
                data-id={v.item_id}
                class="group cursor-default {isSel
                  ? 'bg-accent-50 dark:bg-accent-500/10'
                  : isMarked
                    ? 'bg-accent-50/50 dark:bg-accent-500/5'
                    : 'hover:bg-zinc-100/70 dark:hover:bg-zinc-900'}"
                onclick={(e) => clickRow(e, v)}
                ondblclick={() => editItem(v)}
              >
                <td class="relative border-b border-zinc-100 pl-4 dark:border-zinc-900 {isSel ? 'shadow-[inset_2px_0_0] shadow-accent-500' : ''}">
                  {#if group}
                    <button
                      class="group/bar absolute inset-y-0 left-0 flex w-2.5 cursor-pointer items-stretch py-0.5 pl-0.5"
                      title={groupTooltip(group)}
                      aria-label={groupTooltip(group)}
                      onclick={(e) => {
                        e.stopPropagation();
                        openGroup(group.id);
                      }}
                      ondblclick={(e) => e.stopPropagation()}
                      oncontextmenu={(e) => groupBarMenu(e, v, group)}
                    >
                      <span class="w-[3px] rounded-full transition-[width] group-hover/bar:w-[5px] {GROUP_BAR[group.color]}"></span>
                    </button>
                  {/if}
                  <input
                    type="checkbox"
                    class="accent-accent-600"
                    checked={isMarked}
                    onclick={(e) => e.stopPropagation()}
                    onchange={() => toggleMark(v.item_id)}
                  />
                </td>
                <ItemCells {v} />
              </tr>
            {/snippet}
            <tbody bind:this={tableBody}>
              {#if !visible.length}
                <tr>
                  <td colspan="7" class="px-5 py-16 text-center text-[13px] text-zinc-400">
                    {#if list.length}
                      Nenhum item com esses filtros.
                      <button class="text-accent-600 hover:underline" onclick={clearFilters}>Limpar filtros</button>
                    {:else if store.showArchive}
                      Nenhum item arquivado.
                    {:else}
                      A lista está vazia. Crie o primeiro item com <span class="kbd">N</span>.
                    {/if}
                  </td>
                </tr>
              {:else if sections}
                {#each sections as s (s.key)}
                  {@const open = !folded[s.key]}
                  {@const sum = s.group ? groupSummary(s.group, store.itemsById) : null}
                  <tr>
                    <td colspan="7" class="border-b border-zinc-200 bg-zinc-50/80 py-1 pr-4 pl-3 dark:border-zinc-800 dark:bg-zinc-900/50">
                      <div class="flex items-center gap-2 text-[12.5px]">
                        <button
                          class="flex min-w-0 items-center gap-2 rounded px-1 py-0.5 hover:bg-zinc-200/60 dark:hover:bg-zinc-800"
                          aria-expanded={open}
                          title={open ? "Recolher" : "Expandir"}
                          onclick={() => (folded[s.key] = open)}
                        >
                          <ChevronRight size={13} class="shrink-0 text-zinc-400 transition-transform {open ? 'rotate-90' : ''}" />
                          {#if s.group}
                            <span class="h-3.5 w-[4px] shrink-0 rounded-full {GROUP_BAR[s.group.color]}"></span>
                            <span class="code shrink-0 text-zinc-400">{s.group.code}</span>
                            <span class="truncate font-semibold">{s.group.name}</span>
                          {:else}
                            <span class="font-semibold text-zinc-500">Sem grupo</span>
                          {/if}
                          <span class="shrink-0 text-[11px] text-zinc-400">{s.items.length}</span>
                        </button>
                        {#if s.group && sum}
                          {@const g = s.group}
                          <span class="flex shrink-0 items-center gap-1.5 text-[11.5px] text-zinc-500" title="Itens concluídos do grupo (os descartados e os arquivados ficam de fora)">
                            <span class="h-1.5 w-16 overflow-hidden rounded-full bg-zinc-200 dark:bg-zinc-800">
                              <span class="block h-full rounded-full {GROUP_BAR[g.color]}" style="width: {sum.total ? (100 * sum.done) / sum.total : 0}%"></span>
                            </span>
                            <span class="tabular-nums">{sum.done}/{sum.total}</span>
                          </span>
                          <span class="flex-1"></span>
                          <button class="shrink-0 text-[11.5px] text-accent-600 hover:underline dark:text-accent-400" onclick={() => openGroup(g.id)}>Abrir grupo</button>
                        {/if}
                      </div>
                    </td>
                  </tr>
                  {#if open}
                    {#each s.items as v (v.item_id)}{@render itemRow(v)}{/each}
                  {/if}
                {/each}
              {:else}
                {#each visible as v (v.item_id)}{@render itemRow(v)}{/each}
              {/if}
            </tbody>
          </table>
        </div>
        <div class="flex items-center gap-3 border-t border-zinc-200/80 px-5 py-1.5 text-[11.5px] text-zinc-400 dark:border-zinc-800">
          <Menu bind:this={statusMenu} items={statusItems} onselect={applyStatus} centered heading={statusHeading} class="btn-ghost h-6 px-2 text-[11.5px]" disabled={store.readOnly || !targets().length} title="Mudar status (S)">
            {#snippet trigger()}Status{markedItems.length ? ` (${markedItems.length})` : ""} <span class="kbd">S</span>{/snippet}
          </Menu>
          <span><span class="kbd">N</span> novo</span>
          <span><span class="kbd">E</span> editar</span>
          <span><span class="kbd">D</span> adendo</span>
          <span><span class="kbd">Z</span> {store.showArchive ? "restaurar" : "arquivar"}{markedItems.length ? ` (${markedItems.length})` : ""}</span>
          <span><span class="kbd">V</span> arquivo</span>
          <span><span class="kbd">R</span> revisões</span>
          <span><span class="kbd">F5</span> atualizar</span>
        </div>
      </div>

      <!-- detail -->
      <section class="relative shrink-0 border-l border-zinc-200/80 bg-white dark:border-zinc-800 dark:bg-zinc-900/40" style="width: {detailWidth}px">
        <ResizeHandle
          bind:width={detailWidth}
          edge="left"
          storageKey={DETAIL_WIDTH.key}
          initial={DETAIL_WIDTH.initial}
          min={DETAIL_WIDTH.min}
          max={DETAIL_WIDTH.max}
          maxFraction={DETAIL_WIDTH.maxFraction}
          label="Largura do detalhe do item"
        />
        {#if selected}
          {#key selected.item_id}
            <ItemDetail item={selected} />
          {/key}
        {:else}
          <div class="flex h-full items-center justify-center text-[13px] text-zinc-400">Nenhum item selecionado.</div>
        {/if}
      </section>
    </div>

    <!-- floating actions (GIANO-24) -->
    <div class="pointer-events-none absolute right-5 bottom-11 z-20 flex items-center gap-2.5">
      <button
        class="fab pointer-events-auto"
        onclick={updateRepo}
        disabled={!!store.repoRun}
        title={store.repoRun ? store.repoRun.message : "Atualizar repositório: git pull e resumo do Claude"}
        aria-label="Atualizar repositório"
      >
        {#if store.repoRun}<LoaderCircle size={17} class="animate-spin" />{:else}<RefreshCw size={17} />{/if}
      </button>
      <button class="fab pointer-events-auto" onclick={newChat} title="Novo chat" aria-label="Novo chat">
        <MessageSquarePlus size={17} />
      </button>
      <button
        class="fab-primary pointer-events-auto"
        onclick={newItem}
        disabled={store.readOnly || store.showArchive}
        title="Novo item (N)"
        aria-label="Novo item"
      >
        <Plus size={22} />
      </button>
    </div>
  </div>
{/if}
