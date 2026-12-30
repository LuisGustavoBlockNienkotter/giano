<script lang="ts">
  // Chats of the project with Claude Code (SPEC "Chat do Claude por projeto"): the list of
  // chats and the conversation. A chat runs in the project's repository; the answers arrive
  // as `chat` events of the Claude Code process the Rust side keeps open while the chat is
  // shown (released when another chat is opened or the screen is left).
  import { onMount, tick, untrack } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { open as openDialog } from "@tauri-apps/plugin-dialog";
  import {
    ArrowUp,
    Square,
    Plus,
    LoaderCircle,
    Wrench,
    ChevronRight,
    CircleAlert,
    FolderGit2,
    Pencil,
    Unlink,
    MessagesSquare,
    Monitor,
    Check,
    X,
    ListPlus,
    AtSign,
    RotateCw,
    Archive,
    ArchiveRestore,
    CornerDownRight,
    MessageCircleQuestionMark,
    FileText,
    Folder,
    Paperclip,
  } from "@lucide/svelte";
  import LinkChatsDialog from "./LinkChatsDialog.svelte";
  import ChatCommands from "./ChatCommands.svelte";
  import { api, errorMessage, isConflict } from "../lib/api";
  import { store } from "../lib/state.svelte";
  import { buildLabel, CLOSED, formatDate, modelLabel, relativeTime } from "../lib/format";
  import Markdown from "../lib/components/Markdown.svelte";
  import Menu from "../lib/components/Menu.svelte";
  import ResizeHandle, { savedWidth } from "../lib/components/ResizeHandle.svelte";
  import QuestionCard from "../lib/components/QuestionCard.svelte";
  import { editItem } from "../lib/actions";
  import { developGroupPrompt, developGroupTitle, developPrompt, developTitle, groupItemsToDevelop } from "../lib/develop";
  import { listBreak } from "../lib/lists";
  import Badges from "../lib/components/Badges.svelte";
  import { GROUP_BAR, GROUP_CHIP } from "../lib/groups";
  import type { BackgroundTask, ChatEntry, ChatEvent, ChatMode, CitedGroup, CitedPath, ItemGroup, ItemView, ModelChoice, PermissionRequest, ProjectChat, RepoInfo } from "../lib/types";

  /** Shown entries: the conversation plus what this screen adds (turn info, errors). */
  type Shown = ChatEntry | { kind: "turn"; text: string } | { kind: "error"; text: string };

  const MODES: { value: ChatMode; label: string; hint: string }[] = [
    { value: "auto", label: "Auto", hint: "O Claude Code decide sozinho o que é seguro e não pergunta a cada ação" },
    { value: "default", label: "Perguntar", hint: "Pede permissão antes de editar ou rodar comandos" },
    { value: "acceptEdits", label: "Aceitar edições", hint: "Edita arquivos sem perguntar; comandos ainda perguntam" },
    { value: "plan", label: "Planejar", hint: "Só lê e propõe um plano para você aprovar" },
  ];

  let chats = $state<ProjectChat[]>([]);
  /** null = a new chat (nothing sent yet). */
  let currentId = $state<number | null>(null);
  let entries = $state<Shown[]>([]);
  let streaming = $state("");
  let pending = $state<PermissionRequest[]>([]);
  let loading = $state(false);
  let draft = $state("");
  let sending = $state(false);
  let repo = $state<RepoInfo | null>(null);
  let open = $state<Record<string, boolean>>({});
  /** Entry shown from the commands panel (highlighted for a moment). */
  let flash = $state<number | null>(null);
  let renaming = $state<string | null>(null);
  let linking = $state(false);
  /** Items cited in the message being written (chips); their content goes along. */
  let cited = $state<ItemView[]>([]);
  /** Groups cited with `@G1` (GIANO-18.4): their items not archived go along. */
  let citedGroups = $state<ItemGroup[]>([]);
  /** Folders/files given as reference (GIANO-35): their paths go along, Claude reads them. */
  let refs = $state<CitedPath[]>([]);
  /** Group chips opened to show their items (`<entry index>:<code>`, `composer:<code>`). */
  let openGroups = $state<Record<string, boolean>>({});
  /** The `@...` being typed (autocomplete of items). */
  let mention = $state<{ start: number; query: string } | null>(null);
  let mentionIndex = $state(0);
  /** "Mostrar todos" in this opening of the suggestions (done, discarded and archived too). */
  let mentionAll = $state(false);

  /** Width of the chats sidebar (GIANO-20: dragged by its edge, kept per computer). */
  const SIDEBAR_KEY = "giano.chatSidebarWidth";
  let sidebarWidth = $state(savedWidth(SIDEBAR_KEY, 256));

  /** Archived chats (GIANO-21): shown at the end of the sidebar only when opened. */
  const ARCHIVED_KEY = "giano.chatArchivedOpen";
  let showArchived = $state(localStorage.getItem(ARCHIVED_KEY) === "1");
  /** Chats selected with Ctrl/Shift+click (archived together); `anchor` = start of a Shift range. */
  let selected = $state<number[]>([]);
  let anchor: number | null = null;

  let scroller: HTMLDivElement | undefined = $state();
  let textarea: HTMLTextAreaElement | undefined = $state();

  /** Events of a chat being created arrive before its id is known: kept, then replayed. */
  let creating = false;
  let early: { chat_id: number; event: ChatEvent }[] = [];

  let projectId = $derived(store.projectId);
  let current = $derived(chats.find((c) => c.id === currentId) ?? null);
  let activeChats = $derived(chats.filter((c) => !c.archived_at));
  let archivedChats = $derived(chats.filter((c) => c.archived_at));
  /** The chats in the order they are on screen (for Shift+click ranges). */
  let shownChats = $derived(showArchived ? [...activeChats, ...archivedChats] : activeChats);
  let busy = $derived(currentId != null && !!store.chatBusy[currentId]);
  let modeKey = $derived(currentId == null ? "new" : String(currentId));
  let mode = $derived<ChatMode>(store.chatModes[modeKey] ?? "auto");

  // Model (GIANO-29): chosen per chat (kept with it, `--model`), changed at any time out of
  // an answer; the one in use comes from Claude Code (`init`, `set_model`).
  /** The model chosen for a new chat (before its first message); null = the default. */
  let newModel = $state<string | null>(null);
  /** The model in use by the chat's process (resolved id), when known. */
  let liveModel = $state<string | null>(null);
  let chosenModel = $derived(currentId == null ? newModel : (current?.model ?? null));
  /** Claude Code's list (from a running process), else its aliases; "default" = Padrão. */
  let modelChoices = $derived.by(() => {
    const list: ModelChoice[] = store.chatModels.length
      ? store.chatModels.map((m) => (m.value === "default" ? { ...m, label: "Padrão" } : m))
      : [
          { value: "default", label: "Padrão", description: "O modelo padrão do Claude Code" },
          { value: "opus", label: "Opus", description: "" },
          { value: "sonnet", label: "Sonnet", description: "" },
          { value: "haiku", label: "Haiku", description: "" },
        ];
    if (chosenModel && !list.some((m) => m.value === chosenModel)) list.push({ value: chosenModel, label: modelLabel(chosenModel), description: "" });
    return list;
  });
  let modelTrigger = $derived(
    liveModel ? modelLabel(liveModel) : (modelChoices.find((m) => m.value === (chosenModel ?? "default"))?.label ?? "Padrão"),
  );
  let canWrite = $derived(current ? current.local : !!repo?.path && repo.path_exists && !!repo.claude);
  /** Claude built the Giano in this chat and asked to restart into the new build. */
  let restart = $derived(store.restartOffer && store.restartOffer.chatId === currentId ? store.restartOffer.request : null);

  onMount(() => {
    const unlisten = [
      listen<{ chat_id: number; event: ChatEvent }>("chat", (e) => {
        if (e.payload.chat_id === currentId) apply(e.payload.event);
        else if (creating) early.push(e.payload);
      }),
      listen<{ chat_id: number; code: number | null; error: string | null }>("chat_exit", (e) => {
        if (e.payload.chat_id !== currentId) return;
        streaming = "";
        pending = [];
        // The process is gone: no notice will come for a background task still "running".
        for (const t of entries) if (t.kind === "tool" && t.task?.status === "running") t.task.status = "unknown";
        if (e.payload.error) entries.push({ kind: "error", text: `O Claude Code foi encerrado com erro:\n${e.payload.error}` });
      }),
    ];
    const off = store.onRefresh(() => loadChats());
    return () => {
      off();
      unlisten.forEach((u) => u.then((f) => f()));
      if (currentId != null) api.chatRelease(currentId);
      store.seeChat(null);
    };
  });

  // The names of the chats, for the popover of running chats (GIANO-34).
  $effect(() => {
    const list = $state.snapshot(chats);
    untrack(() => store.noteChats(list));
  });

  // A chat clicked in the popover of running chats.
  $effect(() => {
    const id = store.openChatRequest;
    if (id == null) return;
    untrack(() => {
      store.openChatRequest = null;
      openChat(id);
    });
  });

  // Another project: its chats (the chat open here is released).
  $effect(() => {
    const id = projectId;
    untrack(() => {
      if (currentId != null) api.chatRelease(currentId);
      currentId = null;
      entries = [];
      pending = [];
      streaming = "";
      chats = [];
      selected = [];
      repo = null;
      cited = [];
      citedGroups = [];
      refs = [];
      mention = null;
      if (id == null) return;
      loadChats(true);
      api.repoInfo(id).then((r) => (repo = id === store.projectId ? r : repo)).catch(() => (repo = null));
    });
  });

  async function loadChats(openFirst = false) {
    const id = projectId;
    if (id == null) return;
    try {
      const list = await api.listChats(id);
      if (id !== store.projectId) return;
      chats = list;
      selected = selected.filter((s) => list.some((c) => c.id === s));
      if (openFirst) {
        const last = store.lastChat[id];
        if (last === null) return focusComposer(); // a new chat was being written
        const first = list.find((c) => c.id === last && c.local) ?? list.find((c) => c.local && !c.archived_at);
        if (first) await openChat(first.id);
        else focusComposer();
      }
    } catch (e) {
      store.toast(errorMessage(e), "error");
    }
  }

  async function linked(added: ProjectChat[]) {
    linking = false;
    await loadChats();
    if (added.length) await openChat(added[0].id);
  }

  async function openChat(id: number | null) {
    if (id === currentId && id != null) return;
    if (projectId != null) store.lastChat = { ...store.lastChat, [projectId]: id };
    if (currentId != null) api.chatRelease(currentId);
    currentId = id;
    store.seeChat(id);
    liveModel = null;
    entries = [];
    pending = [];
    streaming = "";
    open = {};
    renaming = null;
    if (id == null) return focusComposer();
    await reload(id);
  }

  async function reload(id: number) {
    loading = true;
    try {
      const h = await api.chatHistory(id);
      if (id !== currentId) return;
      entries = h.entries;
      pending = h.pending;
      store.chatBusy = { ...store.chatBusy, [id]: h.busy };
      if (h.busy && projectId != null)
        store.setChatRun(id, { projectId, state: h.pending.length ? "waiting" : "running", pending: h.pending.length });
      const i = chats.findIndex((c) => c.id === id);
      if (i >= 0) chats[i] = h.chat;
      await scrollToEnd(true);
      focusComposer();
      // Back from a Giano update: the message Claude left goes now.
      const auto = store.chatSendOnOpen;
      if (auto?.chatId === id && !h.busy) {
        store.chatSendOnOpen = null;
        draft = auto.text;
        await send();
      }
    } catch (e) {
      store.toast(errorMessage(e), "error");
    } finally {
      loading = false;
    }
  }

  function apply(ev: ChatEvent) {
    switch (ev.type) {
      case "init":
        if (ev.model) liveModel = ev.model;
        break;
      case "model":
        liveModel = ev.model;
        break;
      case "models":
        store.chatModels = ev.models;
        break;
      case "delta":
        streaming += ev.text;
        break;
      case "entry":
        if (ev.entry.kind === "text") streaming = "";
        if (ev.entry.kind === "tool") ev.entry.started_at ??= Date.now();
        entries.push(ev.entry);
        break;
      case "tool_result": {
        const q = entries.find((x) => x.kind === "question" && x.id === ev.id);
        if (q?.kind === "question") {
          q.answers = ev.answers;
          q.dismissed = !ev.answers;
          break;
        }
        const t = toolEntry(ev.id);
        if (t) {
          t.result = ev.result;
          t.is_error = ev.is_error;
          t.ended_at = Date.now();
          if (ev.task) t.task = mergeTask(t.task, ev.task);
        }
        break;
      }
      case "task": {
        const t = toolEntry(ev.tool_id);
        if (t) {
          const task = { ...ev.task };
          if (task.status !== "running") task.ended_at ??= Date.now();
          t.task = mergeTask(t.task, task);
        }
        break;
      }
      case "permission":
        pending.push(ev.request);
        break;
      case "mode":
        setModeLocal(ev.mode);
        break;
      case "result":
        streaming = "";
        pending = [];
        if (ev.message && ev.message === "Resposta interrompida.") entries.push({ kind: "note", text: ev.message });
        else if (ev.is_error) entries.push({ kind: "error", text: ev.message || "O Claude Code devolveu um erro." });
        else entries.push({ kind: "turn", text: turnInfo(ev) });
        break;
    }
    scrollToEnd();
  }

  function toolEntry(id: string): Extract<ChatEntry, { kind: "tool" }> | undefined {
    for (let i = entries.length - 1; i >= 0; i--) {
      const x = entries[i];
      if (x.kind === "tool" && x.id === id) return x;
    }
  }

  /** Newer information about a background task (an end notice keeps the output file). */
  function mergeTask(old: BackgroundTask | null, newer: BackgroundTask): BackgroundTask {
    if (!old) return newer;
    return { ...newer, output_file: newer.output_file ?? old.output_file, summary: newer.summary || old.summary };
  }

  /** From the commands panel: the call in the conversation, open and highlighted. */
  async function jumpTo(index: number) {
    const e = entries[index];
    if (e?.kind === "tool") open[`${index}:${e.id}`] = true;
    flash = index;
    atEnd = false; // the reader is going to that call: content that grows must not pull back
    await tick();
    scroller?.querySelector(`[data-entry="${index}"]`)?.scrollIntoView({ block: "center", behavior: "smooth" });
    setTimeout(() => {
      if (flash === index) flash = null;
    }, 1600);
  }

  /** Tools of the Giano MCP server (`mcp__giano__criar_item`). */
  const GIANO = "mcp__giano__";

  /** What a Giano tool did ("MERC-12 criado."), from its JSON result. */
  function gianoMessage(e: Extract<ChatEntry, { kind: "tool" }>): string | null {
    if (!e.result) return null;
    try {
      const r = JSON.parse(e.result);
      return r.mensagem ?? r.erro ?? null;
    } catch {
      return null;
    }
  }

  function turnInfo(ev: Extract<ChatEvent, { type: "result" }>): string {
    const parts: string[] = [];
    if (ev.chat_revision != null) parts.push(`alterações na Rev. ${ev.chat_revision}`);
    if (ev.duration_ms) parts.push(`${Math.max(1, Math.round(ev.duration_ms / 1000))} s`);
    if (ev.output_tokens) parts.push(`${ev.output_tokens.toLocaleString("pt-BR")} tokens de saída`);
    if (ev.cost_usd != null) parts.push(`US$ ${ev.cost_usd.toFixed(ev.cost_usd < 0.1 ? 3 : 2).replace(".", ",")}`);
    if (ev.used_giano) parts.push("lista recarregada");
    return parts.join(" · ");
  }

  /** `title`: name of a new chat (else it comes from the message); `groupId`: the group a new
   * chat develops (linked to it). */
  async function send(title: string | null = null, groupId: number | null = null) {
    const text = draft.trim();
    const items = cited;
    const groups = citedGroups;
    const paths = refs;
    if ((!text && !items.length && !groups.length && !paths.length) || busy || sending || projectId == null) return;
    const pid = projectId;
    const id = currentId;
    sending = true;
    // Shown at once like the transcript will show it: the groups' items among the cited ones.
    const shownGroups: CitedGroup[] = groups.map((g) => ({ code: g.code, name: g.name, items: groupItems(g).map((v) => v.code) }));
    const codes = [...new Set([...items.map((v) => v.code), ...shownGroups.flatMap((g) => g.items)])];
    entries.push({ kind: "user", text, cited: codes, groups: shownGroups, paths });
    draft = "";
    cited = [];
    citedGroups = [];
    refs = [];
    mention = null;
    if (id != null) store.chatBusy = { ...store.chatBusy, [id]: true };
    if (id == null) {
      creating = true;
      early = [];
    }
    await scrollToEnd(true);
    try {
      const chat = await api.chatSend(
        pid,
        id,
        text,
        items.map((v) => v.item_id),
        mode,
        id == null ? title : null,
        id == null ? groupId : null,
        groups.map((g) => g.id),
        id == null ? newModel : null,
        paths.map((p) => p.path),
      );
      if (id == null) {
        store.chatModes = { ...store.chatModes, [String(chat.id)]: mode };
        store.chatBusy = { ...store.chatBusy, [chat.id]: true };
        currentId = chat.id;
        store.seeChat(chat.id);
        newModel = null; // kept with the chat now (chat.model)
        store.lastChat = { ...store.lastChat, [pid]: chat.id };
        for (const e of early.filter((x) => x.chat_id === chat.id)) apply(e.event);
      }
      await loadChats();
    } catch (e) {
      if (id != null) store.chatBusy = { ...store.chatBusy, [id]: false };
      entries.pop();
      draft = text;
      cited = items;
      citedGroups = groups;
      refs = paths;
      store.toast(errorMessage(e), "error");
      if (isConflict(e) && id != null) await reload(id);
    } finally {
      creating = false;
      early = [];
      sending = false;
    }
  }

  async function stop() {
    if (currentId == null) return;
    try {
      await api.chatInterrupt(currentId);
    } catch (e) {
      store.toast(errorMessage(e), "error");
    }
  }

  async function answer(p: PermissionRequest, decision: "allow" | "always" | "deny" | "answers", answers: string[] | null = null) {
    if (currentId == null) return;
    const id = currentId;
    try {
      const newMode = await api.chatPermission(id, p.request_id, decision, answers);
      pending = pending.filter((x) => x.request_id !== p.request_id);
      store.chatAnswered(id);
      if (newMode) setModeLocal(newMode);
    } catch (e) {
      pending = pending.filter((x) => x.request_id !== p.request_id);
      store.chatAnswered(id);
      store.toast(errorMessage(e), "error");
    }
  }

  function setModeLocal(m: ChatMode) {
    store.chatModes = { ...store.chatModes, [modeKey]: m };
  }

  async function chooseModel(value: string) {
    const model = value === "default" ? null : value;
    if (currentId == null) {
      newModel = model;
      return;
    }
    const id = currentId;
    try {
      const chat = await api.chatSetModel(id, model);
      chats = chats.map((c) => (c.id === chat.id ? chat : c));
    } catch (e) {
      store.toast(errorMessage(e), "error");
    }
  }

  async function chooseMode(value: string) {
    const m = value as ChatMode;
    setModeLocal(m);
    if (currentId != null) {
      try {
        await api.chatSetMode(currentId, m);
      } catch (e) {
        store.toast(errorMessage(e), "error");
      }
    }
  }

  async function saveTitle() {
    if (renaming == null || !current) return;
    const title = renaming;
    renaming = null;
    if (title.trim() === current.title) return;
    try {
      const chat = await api.renameChat(current.id, title);
      const i = chats.findIndex((c) => c.id === chat.id);
      if (i >= 0) chats[i] = chat;
    } catch (e) {
      store.toast(errorMessage(e), "error");
    }
  }

  // -- archiving (GIANO-21) ----------------------------------------------------

  /** The chat is still working: answering, or a background task of its process running. */
  function isRunning(c: ProjectChat): boolean {
    if (store.chatBusy[c.id]) return true;
    return c.id === currentId && entries.some((e) => e.kind === "tool" && e.task?.status === "running");
  }

  /** Archive or unarchive chats: only the Giano's sidebar (the Claude Code session and its
   *  process are not touched). A chat still working asks first. */
  async function setArchived(list: ProjectChat[], archived: boolean) {
    const targets = list.filter((c) => !!c.archived_at !== archived);
    if (!targets.length) return;
    const running = archived ? targets.filter(isRunning) : [];
    if (running.length) {
      const names = running.map((c) => `“${c.title}”`).join(", ");
      const ok = await store.confirm(
        `${running.length === 1 ? `O chat ${names} ainda está` : `Os chats ${names} ainda estão`} trabalhando. Arquivar não interrompe nada: só tira da lista.`,
        { title: "Arquivar chat", confirmLabel: "Arquivar" },
      );
      if (!ok) return;
    }
    try {
      const updated = await api.archiveChats(
        targets.map((c) => c.id),
        archived,
      );
      for (const u of updated) {
        const i = chats.findIndex((c) => c.id === u.id);
        if (i >= 0) chats[i] = u;
      }
      selected = [];
      const what = updated.length === 1 ? `Chat “${updated[0].title}”` : `${updated.length} chats`;
      store.toast(`${what} ${archived ? (updated.length === 1 ? "arquivado" : "arquivados") : updated.length === 1 ? "desarquivado" : "desarquivados"}.`);
    } catch (e) {
      store.toast(errorMessage(e), "error");
    }
  }

  function toggleArchived() {
    showArchived = !showArchived;
    localStorage.setItem(ARCHIVED_KEY, showArchived ? "1" : "0");
    if (!showArchived) selected = selected.filter((id) => activeChats.some((c) => c.id === id));
  }

  /** Click on a chat: opens it; Ctrl+click adds/removes it from the selection; Shift+click
   *  selects the range from the last one clicked. */
  function clickChat(e: MouseEvent, c: ProjectChat) {
    if (e.ctrlKey || e.metaKey) {
      if (!selected.length && currentId != null && currentId !== c.id && shownChats.some((x) => x.id === currentId)) selected = [currentId];
      selected = selected.includes(c.id) ? selected.filter((id) => id !== c.id) : [...selected, c.id];
      anchor = c.id;
      return;
    }
    if (e.shiftKey) {
      const from = shownChats.findIndex((x) => x.id === (anchor ?? currentId));
      const to = shownChats.findIndex((x) => x.id === c.id);
      if (from >= 0 && to >= 0) {
        selected = shownChats.slice(Math.min(from, to), Math.max(from, to) + 1).map((x) => x.id);
        return;
      }
    }
    selected = [];
    anchor = c.id;
    openChat(c.id);
  }

  function chatMenu(e: MouseEvent, c: ProjectChat) {
    const group = selected.length > 1 && selected.includes(c.id) ? chats.filter((x) => selected.includes(x.id)) : [c];
    const items: { label: string; run: () => void | Promise<void> }[] = [];
    if (group.length === 1 && c.id !== currentId) items.push({ label: "Abrir", run: () => openChat(c.id) });
    const toArchive = group.filter((x) => !x.archived_at);
    const toRestore = group.filter((x) => x.archived_at);
    const n = (k: number) => (group.length > 1 ? ` ${k} chats` : "");
    if (toArchive.length) items.push({ label: `Arquivar${n(toArchive.length)}`, run: () => setArchived(toArchive, true) });
    if (toRestore.length) items.push({ label: `Desarquivar${n(toRestore.length)}`, run: () => setArchived(toRestore, false) });
    if (group.length === 1) items.push({ label: "Desvincular do projeto…", run: () => unlink(c) });
    store.showContextMenu(e, items);
  }

  async function unlink(chat: ProjectChat | null = current) {
    if (!chat) return;
    const ok = await store.confirm(
      `Tirar o chat "${chat.title}" do projeto? A conversa continua no Claude Code (dá para retomá-la por lá).`,
      { title: "Desvincular chat", confirmLabel: "Desvincular" },
    );
    if (!ok) return;
    try {
      await api.unlinkChat(chat.id);
      store.setChatRun(chat.id, null);
      if (chat.id === currentId) {
        currentId = null;
        entries = [];
        pending = [];
      }
      await loadChats();
    } catch (e) {
      store.toast(errorMessage(e), "error");
    }
  }

  function openItem(code: string) {
    const item = store.pv?.items.find((i) => i.code === code);
    if (item) editItem(item);
    else store.toast(`${code} não está na lista (excluído ou de outro projeto).`, "info");
  }

  // -- folders and files as reference (GIANO-35) -------------------------------

  const REF_KINDS = [
    { value: "files", label: "Arquivos…", description: "Um ou mais arquivos: o Claude lê antes de agir" },
    { value: "folder", label: "Pasta…", description: "Uma pasta: o Claude olha o que tem nela antes de agir" },
  ];

  /** Windows paths compare without case. */
  const samePath = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

  async function addRefs(kind: string) {
    const folder = kind === "folder";
    const chosen = await openDialog({
      directory: folder,
      multiple: !folder,
      defaultPath: (current?.cwd ?? repo?.path) || undefined,
      title: folder ? "Pasta de referência para o Claude" : "Arquivos de referência para o Claude",
    });
    const picked = chosen == null ? [] : Array.isArray(chosen) ? chosen : [chosen];
    const fresh = picked.filter((p) => !refs.some((r) => samePath(r.path, p)));
    refs = [...refs, ...fresh.map((path) => ({ path, folder }))];
    textarea?.focus();
  }

  /** The last part of a path (the chip's label; the whole path is in its title). */
  function baseName(path: string): string {
    const parts = path.split(/[\\/]+/).filter(Boolean);
    return parts[parts.length - 1] ?? path;
  }

  // -- items cited with @ ------------------------------------------------------

  /** Lowercase without accents, for matching titles. */
  const fold = (s: string) => s.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase();

  /** Still to be done: not done, not discarded, not archived. */
  const isOpenItem = (v: ItemView) => !v.data.archived && !CLOSED.includes(v.data.status);

  /** Every item matching the `@` being typed: by number (`@33`, `@33.1`), code or title. */
  let mentionMatches = $derived.by(() => {
    if (!mention) return [];
    const all = (store.pv?.items ?? []).filter((v) => !cited.some((c) => c.item_id === v.item_id));
    const q = fold(mention.query.trim());
    const key = (v: ItemView) => (v.addendum ? `${v.number}.${v.addendum}` : `${v.number}`);
    const rank = (v: ItemView): number => {
      if (!q) return 3;
      const code = fold(v.code);
      if (key(v) === q || code === q) return 0;
      if (key(v).startsWith(q) || code.startsWith(q)) return 1;
      if (fold(v.data.title).includes(q)) return 2;
      return -1;
    };
    return all
      .map((v) => ({ v, r: rank(v) }))
      .filter((x) => x.r >= 0)
      .sort((a, b) => a.r - b.r || Number(a.v.data.archived) - Number(b.v.data.archived) || b.v.number - a.v.number || a.v.addendum - b.v.addendum)
      .map((x) => x.v);
  });

  /** The items of a group that go along when it is cited: not archived, in the group's order. */
  function groupItems(g: ItemGroup): ItemView[] {
    return g.members.map((m) => store.itemsById.get(m.item_id)).filter((v): v is ItemView => !!v && !v.data.archived);
  }

  /** Groups matching the `@` (GIANO-18.4): by code (`@g2`, `@2`) or name; archived ones only
   * with "Mostrar todos". Shown before the items. */
  let mentionGroups = $derived.by(() => {
    if (!mention) return [];
    const q = fold(mention.query.trim());
    const rank = (g: ItemGroup): number => {
      if (!q) return 2;
      const code = fold(g.code);
      if (code === q || code === `g${q}`) return 0;
      if (code.startsWith(q)) return 1;
      if (fold(g.name).includes(q)) return 2;
      return -1;
    };
    return (store.pv?.groups ?? [])
      .filter((g) => (mentionAll || !g.archived) && !citedGroups.some((c) => c.id === g.id))
      .map((g) => ({ g, r: rank(g) }))
      .filter((x) => x.r >= 0)
      .sort((a, b) => a.r - b.r || Number(a.g.archived) - Number(b.g.archived) || b.g.number - a.g.number)
      .map((x) => x.g)
      .slice(0, q ? 4 : 3);
  });

  /** Items offered: only the open ones, unless "Mostrar todos" was chosen. */
  let mentionItems = $derived((mentionAll ? mentionMatches : mentionMatches.filter(isOpenItem)).slice(0, 8));

  /** Matches hidden by the open-only filter (offers "Mostrar todos"). */
  let mentionHidden = $derived(mentionAll ? 0 : mentionMatches.filter((v) => !isOpenItem(v)).length);

  /** Options reachable by the keyboard: the items, then "Mostrar todos" when something is hidden. */
  let mentionOptions = $derived(mentionGroups.length + mentionItems.length + (mentionHidden ? 1 : 0));

  function showAllMentions() {
    mentionAll = true;
    mentionIndex = 0;
  }

  /** Is the caret right after an `@...`? */
  function updateMention() {
    if (!textarea || !canWrite) return (mention = null);
    const caret = textarea.selectionStart ?? draft.length;
    const m = /(^|\s)@([^\s@]*)$/.exec(draft.slice(0, caret));
    const next = m ? { start: caret - m[2].length - 1, query: m[2] } : null;
    if (next?.start !== mention?.start || next?.query !== mention?.query) mentionIndex = 0;
    // A new `@` (or the suggestions reopened) starts again with the open items only.
    if (!next || next.start !== mention?.start) mentionAll = false;
    mention = next;
  }

  /** The `@...` becomes the item's code and the item a chip. */
  function pick(v: ItemView) {
    if (!mention || !textarea) return;
    const caret = textarea.selectionStart ?? draft.length;
    const before = draft.slice(0, mention.start);
    const after = draft.slice(caret);
    const insert = `${v.code}${after.startsWith(" ") ? "" : " "}`;
    draft = before + insert + after;
    cite([v]);
    mention = null;
    const pos = before.length + insert.length;
    tick().then(() => {
      textarea?.focus();
      textarea?.setSelectionRange(pos, pos);
    });
  }

  /** The `@...` becomes the group's code and the group a chip (its items go when sent). */
  function pickGroup(g: ItemGroup) {
    if (!mention || !textarea) return;
    const caret = textarea.selectionStart ?? draft.length;
    const before = draft.slice(0, mention.start);
    const after = draft.slice(caret);
    const insert = `${g.code}${after.startsWith(" ") ? "" : " "}`;
    draft = before + insert + after;
    if (!citedGroups.some((c) => c.id === g.id)) citedGroups = [...citedGroups, g];
    mention = null;
    const pos = before.length + insert.length;
    tick().then(() => {
      textarea?.focus();
      textarea?.setSelectionRange(pos, pos);
    });
  }

  function cite(items: ItemView[]) {
    cited = [...cited, ...items.filter((v) => !cited.some((c) => c.item_id === v.item_id))];
  }

  // "Citar no chat" (item detail / selection): the items come as chips.
  $effect(() => {
    const ids = store.chatCite;
    const items = store.pv?.items;
    if (!ids.length || !items || store.pv?.project.id !== projectId) return;
    untrack(() => {
      cite(ids.map((id) => items.find((v) => v.item_id === id)).filter((v): v is ItemView => !!v));
      store.chatCite = [];
      focusComposer();
    });
  });

  // "Desenvolver em novo chat": a new chat, sent at once with the item and the prompt.
  $effect(() => {
    const req = store.chatDevelop;
    const items = store.pv?.items;
    if (!req || !items || req.projectId !== projectId || store.pv?.project.id !== projectId) return;
    untrack(async () => {
      store.chatDevelop = null;
      let prompt: string;
      let items_: ItemView[];
      let title: string;
      if (req.prompt != null) {
        // A prompt of its own (GIANO-31: fix the release workflow), nothing cited.
        items_ = [];
        prompt = req.prompt;
        title = req.title ?? "";
      } else if (req.groupId != null) {
        // "Desenvolver grupo": its items still to do, in the group's order, in a chat named
        // after the group and linked to it.
        const group = store.pv?.groups.find((g) => g.id === req.groupId);
        if (!group) return store.toast("O grupo não existe mais.", "error");
        items_ = groupItemsToDevelop(group, store.itemsById);
        if (!items_.length) return store.toast(`Nenhum item a desenvolver em ${group.code}.`, "info");
        prompt = developGroupPrompt(group, store.pv!.project.code, items_);
        title = developGroupTitle(group);
      } else {
        const item = items.find((v) => v.item_id === req.itemId);
        if (!item) return store.toast("O item não está mais na lista.", "error");
        items_ = [item];
        prompt = developPrompt(item);
        title = developTitle(item);
      }
      if (sending) return store.toast("Aguarde a mensagem anterior ser enviada.", "info");
      // What was being written stays in the composer after the new chat starts.
      const kept = { draft, cited, citedGroups, refs };
      await openChat(null);
      draft = prompt;
      cited = items_;
      citedGroups = [];
      refs = [];
      await send(title, req.groupId);
      if (!draft && !cited.length) ({ draft, cited, citedGroups, refs } = kept);
    });
  });

  function keydown(e: KeyboardEvent) {
    if (mention && mentionOptions) {
      const n = mentionOptions;
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        mentionIndex = (mentionIndex + (e.key === "ArrowDown" ? 1 : n - 1)) % n;
        return;
      }
      if ((e.key === "Enter" || e.key === "Tab") && !e.shiftKey && !e.isComposing) {
        e.preventDefault();
        const i = Math.min(mentionIndex, n - 1);
        const ng = mentionGroups.length;
        if (i < ng) pickGroup(mentionGroups[i]);
        else if (i - ng < mentionItems.length) pick(mentionItems[i - ng]);
        else showAllMentions();
        return;
      }
    }
    if (mention && e.key === "Escape") {
      e.preventDefault();
      mention = null;
      return;
    }
    if (e.key === "Enter" && e.ctrlKey && !e.shiftKey && !e.altKey && !e.isComposing) {
      e.preventDefault();
      breakLine();
    } else if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      send();
    } else if (e.key === "Escape" && busy) {
      e.preventDefault();
      stop();
    }
  }

  // Ctrl+Enter: a line break that continues numbered/bulleted lists (GIANO-11). Goes through
  // execCommand so the edit stays in the textarea's undo history (Ctrl+Z).
  function breakLine() {
    if (!textarea) return;
    const { start, end, insert } = listBreak(textarea.value, textarea.selectionStart, textarea.selectionEnd);
    textarea.setSelectionRange(start, end);
    const done = insert ? document.execCommand("insertText", false, insert) : start === end || document.execCommand("delete");
    if (!done) {
      textarea.setRangeText(insert, start, end, "end");
      textarea.dispatchEvent(new Event("input", { bubbles: true }));
    }
  }

  // Collapsing the height to "auto" to measure resets the textarea's scroll, which threw away
  // the scroll the browser had just made to keep the caret visible (GIANO-17): keep it, and
  // with the caret at the end of the text show the end.
  function autosize() {
    if (!textarea) return;
    const scrollTop = textarea.scrollTop;
    textarea.style.height = "auto";
    textarea.style.height = `${Math.min(textarea.scrollHeight, 240)}px`;
    textarea.style.overflowY = textarea.scrollHeight > 240 ? "auto" : "hidden";
    const caretAtEnd = textarea.selectionEnd === textarea.value.length;
    textarea.scrollTop = caretAtEnd && document.activeElement === textarea ? textarea.scrollHeight : scrollTop;
  }

  $effect(() => {
    void draft;
    tick().then(autosize);
  });

  function focusComposer() {
    tick().then(() => textarea?.focus());
  }

  /** The conversation is kept at its end: content that grows keeps it there. Only the
   *  reader leaves it (wheel, keys, scrollbar, touch): a scroll event can arrive after the
   *  content grew again (Markdown rendered one by one), and must not unpin it by itself. */
  let atEnd = true;
  let userScrollAt = 0;
  const isNearEnd = (el: HTMLElement) => el.scrollHeight - el.scrollTop - el.clientHeight < 160;

  function onUserScroll() {
    userScrollAt = Date.now();
  }

  function onScroll() {
    if (!scroller) return;
    if (isNearEnd(scroller)) atEnd = true;
    else if (Date.now() - userScrollAt < 1000) atEnd = false;
  }

  async function scrollToEnd(force = false) {
    if (!scroller) return;
    if (force) atEnd = true;
    await tick();
    if (atEnd && scroller) scroller.scrollTop = scroller.scrollHeight;
  }

  // Content that changes height after it is shown (Markdown rendered later, code blocks,
  // images) keeps the conversation at its end, unless the reader scrolled up: opening a
  // chat shows the last message even when the transcript finishes rendering afterwards.
  let content: HTMLDivElement | undefined = $state();
  $effect(() => {
    if (!content) return;
    const observer = new ResizeObserver(() => {
      if (atEnd && scroller) scroller.scrollTop = scroller.scrollHeight;
    });
    observer.observe(content);
    // The composer growing makes the visible area shorter.
    if (scroller) observer.observe(scroller);
    return () => observer.disconnect();
  });

  /** The tool entry is still running (no result while the chat answers, or a background
   *  task without its end notice). */
  const running = (e: Shown) => e.kind === "tool" && ((e.result == null && busy) || e.task?.status === "running");
</script>

{#snippet chatRow(c: ProjectChat)}
  {@const sel = selected.includes(c.id)}
  <button
    class="flex w-full flex-col items-start rounded-md px-2 py-1.5 text-left {c.id === currentId
      ? 'bg-white shadow-xs ring-1 ring-zinc-200/80 dark:bg-zinc-800 dark:ring-zinc-700'
      : sel
        ? 'bg-accent-50 ring-1 ring-accent-200 dark:bg-accent-500/15 dark:ring-accent-500/30'
        : 'hover:bg-zinc-200/60 dark:hover:bg-zinc-800/70'} {c.local ? '' : 'opacity-60'} {c.archived_at ? 'text-zinc-500 dark:text-zinc-400' : ''}"
    onclick={(e) => clickChat(e, c)}
    oncontextmenu={(e) => chatMenu(e, c)}
    aria-pressed={sel}
    title={c.local ? c.cwd : `Chat do computador ${c.computer}: a conversa só existe lá.`}
  >
    <span class="flex w-full items-center gap-1.5">
      <span class="min-w-0 flex-1 truncate text-[13px] {c.id === currentId ? 'font-medium' : ''}">{c.title}</span>
      {#if store.chatBusy[c.id]}<LoaderCircle size={12} class="shrink-0 animate-spin text-accent-500" />{/if}
    </span>
    <span class="flex items-center gap-1 text-[11px] text-zinc-400">
      {relativeTime(c.last_activity_at)}
      {#if !c.local}<Monitor size={11} class="ml-1" /> {c.computer}{/if}
    </span>
  </button>
{/snippet}

<div class="flex h-full min-h-0">
  <!-- Chats of the project -->
  <aside class="relative flex shrink-0 flex-col border-r border-zinc-200/80 dark:border-zinc-800" style="width: {sidebarWidth}px">
    <ResizeHandle bind:width={sidebarWidth} storageKey={SIDEBAR_KEY} label="Largura da lista de chats" />
    <div class="flex items-center gap-2 px-3 pt-4 pb-2">
      <MessagesSquare size={16} class="text-zinc-400" />
      <h1 class="font-display flex-1 text-[15px] font-semibold">Chat {store.project ? `de ${store.project.code}` : ""}</h1>
      <button class="btn-icon h-7 w-7" title="Adicionar chats que já existem" onclick={() => (linking = true)}><ListPlus size={15} /></button>
      <button class="btn-icon h-7 w-7" title="Novo chat" onclick={() => openChat(null)}><Plus size={15} /></button>
    </div>
    <div class="min-h-0 flex-1 overflow-y-auto px-2 pb-2">
      <button
        class="mb-1 flex h-8 w-full items-center gap-2 rounded-md px-2 text-[13px] {currentId == null
          ? 'bg-white font-medium shadow-xs ring-1 ring-zinc-200/80 dark:bg-zinc-800 dark:ring-zinc-700'
          : 'text-zinc-500 hover:bg-zinc-200/60 dark:hover:bg-zinc-800/70'}"
        onclick={() => openChat(null)}
      >
        <Plus size={14} /> Novo chat
      </button>
      {#each activeChats as c (c.id)}
        {@render chatRow(c)}
      {:else}
        <p class="px-2 py-2 text-xs text-zinc-400">
          {#if archivedChats.length}
            Nenhum chat ativo.
          {:else}
            Nenhum chat ainda.
            <button class="text-accent-600 hover:underline dark:text-accent-400" onclick={() => (linking = true)}>Adicionar um que já existe</button>
          {/if}
        </p>
      {/each}
      {#if archivedChats.length}
        <button
          class="mt-2 flex h-7 w-full items-center gap-1.5 rounded-md px-2 text-[12px] text-zinc-500 hover:bg-zinc-200/60 dark:hover:bg-zinc-800/70"
          aria-expanded={showArchived}
          onclick={toggleArchived}
        >
          <ChevronRight size={13} class="transition-transform {showArchived ? 'rotate-90' : ''}" />
          <Archive size={12} /> Arquivados ({archivedChats.length})
        </button>
        {#if showArchived}
          {#each archivedChats as c (c.id)}
            {@render chatRow(c)}
          {/each}
        {/if}
      {/if}
      {#if selected.length > 1}
        <div class="sticky bottom-0 mt-2 flex items-center gap-1 rounded-md bg-white px-2 py-1.5 text-[12px] shadow-sm ring-1 ring-zinc-200/80 dark:bg-zinc-800 dark:ring-zinc-700">
          <span class="flex-1">{selected.length} selecionados</span>
          {#if chats.some((c) => selected.includes(c.id) && !c.archived_at)}
            <button class="btn-icon h-6 w-6" title="Arquivar os selecionados" onclick={() => setArchived(chats.filter((c) => selected.includes(c.id)), true)}><Archive size={13} /></button>
          {/if}
          {#if chats.some((c) => selected.includes(c.id) && c.archived_at)}
            <button class="btn-icon h-6 w-6" title="Desarquivar os selecionados" onclick={() => setArchived(chats.filter((c) => selected.includes(c.id)), false)}><ArchiveRestore size={13} /></button>
          {/if}
          <button class="btn-icon h-6 w-6" title="Limpar a seleção" onclick={() => (selected = [])}><X size={13} /></button>
        </div>
      {/if}
    </div>
  </aside>

  <!-- Conversation -->
  <section class="flex min-w-0 flex-1 flex-col">
    <header class="flex h-12 shrink-0 items-center gap-2 border-b border-zinc-200/80 px-4 dark:border-zinc-800">
      {#if current}
        {#if renaming != null}
          <!-- svelte-ignore a11y_autofocus -->
          <input
            class="input h-7 max-w-md flex-1"
            bind:value={renaming}
            autofocus
            onkeydown={(e) => {
              if (e.key === "Enter") saveTitle();
              if (e.key === "Escape") renaming = null;
            }}
            onblur={saveTitle}
          />
        {:else}
          <h2 class="min-w-0 truncate text-[14px] font-semibold" title={current.title}>{current.title}</h2>
          <button class="btn-icon h-7 w-7 shrink-0" title="Renomear" onclick={() => (renaming = current?.title ?? "")}><Pencil size={13} /></button>
        {/if}
        <span class="min-w-0 flex-1 truncate font-mono text-[11px] text-zinc-400" title={current.cwd}>{current.cwd}</span>
        {#if current.archived_at}
          <button class="btn-icon h-7 w-7 shrink-0" title="Desarquivar (volta à lista de chats)" onclick={() => current && setArchived([current], false)}><ArchiveRestore size={13} /></button>
        {:else}
          <button class="btn-icon h-7 w-7 shrink-0" title="Arquivar (só tira da lista; a conversa continua no Claude Code)" onclick={() => current && setArchived([current], true)}><Archive size={13} /></button>
        {/if}
        <button class="btn-icon h-7 w-7 shrink-0" title="Desvincular do projeto" onclick={() => unlink()}><Unlink size={13} /></button>
      {:else}
        <h2 class="text-[14px] font-semibold">Novo chat</h2>
        <span class="min-w-0 flex-1 truncate font-mono text-[11px] text-zinc-400">{repo?.path ?? ""}</span>
      {/if}
      <Menu
        items={MODES.map((m) => ({ value: m.value, label: m.label, description: m.hint, current: m.value === mode }))}
        onselect={chooseMode}
        align="right"
        class="btn-ghost h-7 px-2 text-[12px]"
        title="Modo de permissão"
        disabled={current != null && !current.local}
      >
        {#snippet trigger()}{MODES.find((m) => m.value === mode)?.label}{/snippet}
      </Menu>
      <Menu
        items={modelChoices.map((m) => ({ value: m.value, label: m.label, description: m.description, current: m.value === (chosenModel ?? "default") }))}
        onselect={chooseModel}
        align="right"
        class="btn-ghost h-7 px-2 text-[12px]"
        title={busy ? "Modelo (troque quando a resposta terminar)" : liveModel ? `Modelo em uso: ${liveModel}` : "Modelo"}
        disabled={busy || (current != null && !current.local)}
      >
        {#snippet trigger()}{modelTrigger}{/snippet}
      </Menu>
    </header>

    <!-- svelte-ignore a11y_no_static_element_interactions (only notes that the reader scrolled) -->
    <div
      class="min-h-0 flex-1 overflow-y-auto"
      bind:this={scroller}
      onscroll={onScroll}
      onwheel={onUserScroll}
      onkeydown={onUserScroll}
      onpointerdown={onUserScroll}
      ontouchmove={onUserScroll}
    >
      <div class="mx-auto max-w-3xl space-y-3 px-6 py-5" bind:this={content}>
        {#if current?.archived_at}
          <div class="flex items-center gap-2 rounded-lg bg-zinc-100 px-3 py-2 text-[12.5px] text-zinc-600 dark:bg-zinc-800/70 dark:text-zinc-300">
            <Archive size={14} class="shrink-0 text-zinc-400" />
            <span class="flex-1">Chat arquivado em {formatDate(current.archived_at)}. Enviar uma mensagem o desarquiva.</span>
            <button class="btn-ghost h-7 px-2 text-[12px]" onclick={() => current && setArchived([current], false)}>Desarquivar</button>
          </div>
        {/if}
        {#if current && !current.local}
          <div class="card flex items-start gap-2 p-4 text-[13px] text-zinc-600 dark:text-zinc-300">
            <Monitor size={16} class="mt-0.5 shrink-0 text-zinc-400" />
            <span>Este chat é do computador <b>{current.computer}</b> ({current.cwd}). A conversa fica no Claude Code de lá: abra-o naquele computador.</span>
          </div>
        {:else if currentId == null && entries.length === 0}
          <div class="py-10 text-center">
            <MessagesSquare size={28} class="mx-auto text-zinc-300 dark:text-zinc-600" />
            {#if !repo}
              <p class="mt-3 text-sm text-zinc-400">Carregando…</p>
            {:else if !repo.path || !repo.path_exists}
              <p class="mt-3 text-[13px] text-zinc-500">
                O chat roda na pasta do repositório do projeto, e ele não está vinculado {repo.path ? "(a pasta não existe mais)" : ""} neste computador.
              </p>
              <div class="mt-4 flex justify-center gap-2">
                <button class="btn-primary" onclick={() => (store.view = "repo")}><FolderGit2 size={14} /> Vincular o repositório</button>
                <button class="btn-secondary" onclick={() => (linking = true)}><ListPlus size={14} /> Adicionar chat existente</button>
              </div>
            {:else if !repo.claude}
              <p class="mx-auto mt-3 max-w-md text-[13px] text-amber-700 dark:text-amber-400">
                O Claude Code não foi encontrado neste computador. Instale-o, faça login rodando <code>claude</code> uma vez no terminal,
                ou informe o caminho em <button class="underline" onclick={() => (store.view = "settings")}>Configurações</button>.
              </p>
            {:else}
              <p class="mt-3 text-[13px] text-zinc-500">Um chat novo com o Claude Code na pasta do repositório.</p>
              <p class="mt-1 text-[12px] text-zinc-400">
                Ele já sabe que é do projeto {store.project?.code} e usa as ferramentas do Giano para criar e mudar itens: as alterações de cada resposta entram numa revisão só.
              </p>
            {/if}
          </div>
        {/if}

        {#if loading}
          <p class="text-center text-sm text-zinc-400">Carregando a conversa…</p>
        {/if}

        {#each entries as e, i (i)}
          {#if e.kind === "user"}
            {@const loose = e.cited.filter((c) => !e.groups?.some((cg) => cg.items.includes(c)))}
            <div class="flex flex-col items-end gap-1 pt-2">
              {#if e.text}
                <div class="max-w-[85%] rounded-2xl rounded-br-md bg-accent-50 px-3.5 py-2 text-[13.5px] whitespace-pre-wrap text-zinc-900 select-text dark:bg-accent-500/15 dark:text-zinc-100">{e.text}</div>
              {/if}
              {#if e.groups?.length}
                <div class="flex max-w-[85%] flex-col items-end gap-1">
                  {#each e.groups as cg (cg.code)}
                    {@const gkey = `${i}:${cg.code}`}
                    {@const live = store.pv?.groups.find((x) => x.code === cg.code)}
                    <button
                      class="chip gap-1.5 {live ? GROUP_CHIP[live.color] : 'bg-zinc-100 text-zinc-700 dark:bg-zinc-800 dark:text-zinc-300'}"
                      title="Grupo citado: o conteúdo dos seus itens foi junto com a mensagem. Clique para ver os itens."
                      onclick={() => (openGroups[gkey] = !openGroups[gkey])}
                    >
                      {#if live}<span class="h-2 w-2 shrink-0 rounded-full {GROUP_BAR[live.color]}"></span>{/if}
                      <span class="code">{cg.code}</span><span class="max-w-48 truncate">{cg.name}</span>
                      <span class="opacity-70">· {cg.items.length === 1 ? "1 item" : `${cg.items.length} itens`}</span>
                      <ChevronRight size={11} class="transition-transform {openGroups[gkey] ? 'rotate-90' : ''}" />
                    </button>
                    {#if openGroups[gkey]}
                      <div class="flex flex-wrap justify-end gap-1">
                        {#each cg.items as code (code)}
                          {@const v = store.pv?.items.find((x) => x.code === code)}
                          <button
                            class="chip gap-1 bg-white text-zinc-600 ring-1 ring-zinc-200 ring-inset hover:text-accent-600 dark:bg-zinc-900 dark:text-zinc-300 dark:ring-zinc-700"
                            onclick={() => openItem(code)}
                          >
                            <AtSign size={11} /> <span class="code">{code}</span>{#if v}<span class="max-w-48 truncate">{v.data.title}</span>{/if}
                          </button>
                        {/each}
                      </div>
                    {/if}
                  {/each}
                </div>
              {/if}
              {#if loose.length}
                <div class="flex max-w-[85%] flex-wrap justify-end gap-1">
                  {#each loose as code (code)}
                    {@const v = store.pv?.items.find((x) => x.code === code)}
                    <button
                      class="chip gap-1 bg-white text-zinc-600 ring-1 ring-zinc-200 ring-inset hover:text-accent-600 dark:bg-zinc-900 dark:text-zinc-300 dark:ring-zinc-700"
                      title="Item citado (o conteúdo foi junto com a mensagem)"
                      onclick={() => openItem(code)}
                    >
                      <AtSign size={11} /> <span class="code">{code}</span>{#if v}<span class="max-w-48 truncate">{v.data.title}</span>{/if}
                    </button>
                  {/each}
                </div>
              {/if}
              {#if e.paths?.length}
                <div class="flex max-w-[85%] flex-wrap justify-end gap-1">
                  {#each e.paths as p (p.path)}
                    <span
                      class="chip gap-1 bg-white text-zinc-600 ring-1 ring-zinc-200 ring-inset select-text dark:bg-zinc-900 dark:text-zinc-300 dark:ring-zinc-700"
                      title="{p.folder ? 'Pasta' : 'Arquivo'} de referência (o caminho foi junto com a mensagem): {p.path}"
                    >
                      {#if p.folder}<Folder size={11} />{:else}<FileText size={11} />{/if}
                      <span class="max-w-56 truncate">{baseName(p.path)}</span>
                    </span>
                  {/each}
                </div>
              {/if}
            </div>
          {:else if e.kind === "text"}
            <div class="select-text">
              <Markdown source={e.text} onitem={openItem} />
            </div>
          {:else if e.kind === "tool"}
            {@const key = `${i}:${e.id}`}
            <div data-entry={i} class="rounded-lg border transition-shadow {flash === i ? 'border-accent-400 ring-2 ring-accent-300/60 dark:ring-accent-500/40' : 'border-zinc-200/80 dark:border-zinc-800'}">
              <button class="flex w-full items-center gap-2 px-2.5 py-1.5 text-left text-[12.5px]" onclick={() => (open[key] = !open[key])}>
                <ChevronRight size={13} class="shrink-0 text-zinc-400 transition-transform {open[key] ? 'rotate-90' : ''}" />
                <Wrench size={13} class="shrink-0 text-zinc-400" />
                {#if e.name.startsWith(GIANO)}
                  <span class="shrink-0 font-medium text-accent-700 dark:text-accent-300">Giano · {e.name.slice(GIANO.length).replace(/_/g, " ")}</span>
                  <span class="min-w-0 flex-1 truncate text-[12px] text-zinc-600 dark:text-zinc-300">{gianoMessage(e) ?? e.summary}</span>
                {:else}
                  <span class="shrink-0 font-medium">{e.name}</span>
                  <span class="min-w-0 flex-1 truncate font-mono text-[11.5px] text-zinc-500">{e.summary}</span>
                {/if}
                {#if e.background}<span class="shrink-0 rounded bg-zinc-100 px-1 text-[10px] text-zinc-500 dark:bg-zinc-800">2º plano</span>{/if}
                {#if running(e)}
                  <LoaderCircle size={13} class="shrink-0 animate-spin text-zinc-400" />
                {:else if e.is_error}
                  <X size={13} class="shrink-0 text-red-500" />
                {:else if e.result != null}
                  <Check size={13} class="shrink-0 text-emerald-500" />
                {/if}
              </button>
              {#if open[key]}
                <div class="space-y-2 border-t border-zinc-100 px-3 py-2 dark:border-zinc-800">
                  <pre class="max-h-64 overflow-auto rounded bg-zinc-50 p-2 font-mono text-[11.5px] whitespace-pre-wrap select-text dark:bg-zinc-900">{e.input}</pre>
                  {#if e.result != null}
                    <pre class="max-h-80 overflow-auto rounded p-2 font-mono text-[11.5px] whitespace-pre-wrap select-text {e.is_error
                        ? 'bg-red-50 text-red-800 dark:bg-red-500/10 dark:text-red-300'
                        : 'bg-zinc-50 dark:bg-zinc-900'}">{e.result || "(sem saída)"}</pre>
                  {/if}
                </div>
              {/if}
            </div>
          {:else if e.kind === "question"}
            <!-- Claude's questions and the answers (GIANO-28). -->
            <div data-entry={i} class="rounded-lg border border-zinc-200/80 px-3 py-2 text-[12.5px] dark:border-zinc-800">
              <p class="mb-1 flex items-center gap-1.5 font-medium text-zinc-600 dark:text-zinc-300">
                <MessageCircleQuestionMark size={13} class="text-accent-600" /> Pergunta
              </p>
              <div class="space-y-1.5">
                {#each e.questions as q, k (k)}
                  {@const a = e.answers?.[k]}
                  <div>
                    <p class="text-zinc-700 dark:text-zinc-300">
                      {#if q.header}<span class="chip mr-1 bg-zinc-100 text-zinc-600 dark:bg-zinc-800 dark:text-zinc-400">{q.header}</span>{/if}{q.question}
                    </p>
                    {#if a}
                      <p class="mt-0.5 flex items-start gap-1 text-zinc-900 select-text dark:text-zinc-100"><CornerDownRight size={12} class="mt-0.5 shrink-0 text-zinc-400" /> {a}</p>
                    {:else if e.dismissed || e.answers || !busy}
                      <p class="mt-0.5 text-zinc-400 italic">sem resposta</p>
                    {:else}
                      <p class="mt-0.5 text-zinc-400 italic">aguardando a resposta…</p>
                    {/if}
                  </div>
                {/each}
              </div>
            </div>
          {:else if e.kind === "note"}
            <p class="text-center text-[12px] text-zinc-400 italic">{e.text}</p>
          {:else if e.kind === "turn"}
            {#if e.text}<p class="text-right text-[11px] text-zinc-400">{e.text}</p>{/if}
          {:else if e.kind === "error"}
            <div class="flex items-start gap-2 rounded-lg bg-red-50 px-3 py-2 text-[12.5px] whitespace-pre-wrap text-red-800 select-text dark:bg-red-500/10 dark:text-red-300">
              <CircleAlert size={14} class="mt-0.5 shrink-0" />
              <span class="min-w-0">{e.text}</span>
            </div>
          {/if}
        {/each}

        {#if streaming}
          <div class="text-[13.5px] leading-relaxed whitespace-pre-wrap text-zinc-800 dark:text-zinc-200">{streaming}</div>
        {/if}

        {#if busy && !streaming && pending.length === 0}
          <p class="flex items-center gap-2 text-[12.5px] text-zinc-400"><LoaderCircle size={13} class="animate-spin" /> Claude está trabalhando…</p>
        {/if}

        {#each pending as p (p.request_id)}
          {#if p.questions?.length}
            <QuestionCard request={p} onanswer={(a) => answer(p, "answers", a)} ondismiss={() => answer(p, "deny")} />
          {:else}
          <div class="card border-amber-300 p-3.5 dark:border-amber-500/40">
            {#if p.plan != null}
              <p class="mb-2 text-[13px] font-semibold">O Claude terminou o plano. Aprovar e começar?</p>
              <div class="max-h-96 overflow-y-auto rounded-lg bg-zinc-50 px-3 py-2 dark:bg-zinc-900">
                <Markdown source={p.plan} onitem={openItem} />
              </div>
              <div class="mt-3 flex gap-2">
                <button class="btn-primary" onclick={() => answer(p, "allow")}>Aprovar o plano</button>
                <button class="btn-secondary" onclick={() => answer(p, "deny")}>Continuar planejando</button>
              </div>
            {:else}
              <p class="text-[13px]">O Claude quer usar <b>{p.tool}</b>{p.description && p.description !== p.summary ? `: ${p.description}` : ""}</p>
              {#if p.summary}
                <pre class="mt-1.5 max-h-40 overflow-auto rounded bg-zinc-50 p-2 font-mono text-[12px] whitespace-pre-wrap select-text dark:bg-zinc-900">{p.summary}</pre>
              {/if}
              <details class="mt-1.5 text-[12px] text-zinc-500">
                <summary class="cursor-pointer select-none">Detalhes</summary>
                <pre class="mt-1 max-h-64 overflow-auto rounded bg-zinc-50 p-2 font-mono text-[11.5px] whitespace-pre-wrap select-text dark:bg-zinc-900">{p.input}</pre>
              </details>
              <div class="mt-3 flex flex-wrap gap-2">
                <button class="btn-primary" onclick={() => answer(p, "allow")}>Permitir</button>
                {#if p.can_always}
                  <button class="btn-secondary" onclick={() => answer(p, "always")} title="Segue a sugestão do Claude Code (uma regra ou um modo) até o fim deste chat">Sempre neste chat</button>
                {/if}
                <button class="btn-secondary" onclick={() => answer(p, "deny")}>Negar</button>
              </div>
            {/if}
          </div>
          {/if}
        {/each}
      </div>
    </div>

    <!-- Composer -->
    <div class="shrink-0 border-t border-zinc-200/80 px-4 py-3 dark:border-zinc-800">
      {#if restart && currentId != null && !busy}
        <div class="mx-auto mb-2 flex max-w-3xl items-center gap-3 rounded-lg bg-accent-50 px-3.5 py-2.5 text-[13px] text-accent-900 dark:bg-accent-500/10 dark:text-accent-200">
          <RotateCw size={15} class="shrink-0" />
          <div class="min-w-0 flex-1">
            <p>Build novo do Giano pronto (<span class="font-mono text-[12px]">{buildLabel(restart.build)}</span>). Fechar e abrir a versão nova neste chat?</p>
            {#if restart.message}<p class="truncate text-[12px] opacity-75" title={restart.message}>Ao voltar, o chat envia: “{restart.message}”</p>{/if}
          </div>
          <button class="btn-primary h-8 shrink-0" onclick={() => store.projectId != null && restart && store.restartGiano(store.projectId, currentId, restart.build, restart.message, false)}>
            Reiniciar o Giano
          </button>
          <button class="btn-secondary h-8 shrink-0" onclick={() => (store.restartOffer = null)}>Agora não</button>
        </div>
      {/if}
      {#if citedGroups.length}
        <div class="mx-auto mb-2 flex max-w-3xl flex-col gap-1">
          {#each citedGroups as g (g.id)}
            {@const gitems = groupItems(g)}
            {@const gkey = `composer:${g.code}`}
            <div class="flex flex-wrap items-center gap-1">
              <span class="chip gap-1.5 pr-1 {GROUP_CHIP[g.color]}" title="Grupo citado: o conteúdo atual dos seus itens não arquivados vai junto com a mensagem">
                <span class="h-2 w-2 shrink-0 rounded-full {GROUP_BAR[g.color]}"></span>
                <span class="code">{g.code}</span>
                <span class="max-w-56 truncate">{g.name}</span>
                <button class="flex items-center gap-0.5 rounded px-0.5 opacity-80 hover:opacity-100" title="Ver os itens do grupo" onclick={() => (openGroups[gkey] = !openGroups[gkey])}>
                  · {gitems.length === 1 ? "1 item" : `${gitems.length} itens`}
                  <ChevronRight size={11} class="transition-transform {openGroups[gkey] ? 'rotate-90' : ''}" />
                </button>
                <button class="rounded p-0.5 hover:bg-black/5 dark:hover:bg-white/10" title="Tirar" onclick={() => (citedGroups = citedGroups.filter((c) => c.id !== g.id))}><X size={11} /></button>
              </span>
              {#if openGroups[gkey]}
                {#each gitems as v (v.item_id)}
                  <span class="chip gap-1 bg-zinc-100 text-zinc-700 dark:bg-zinc-800 dark:text-zinc-300"><span class="code">{v.code}</span><span class="max-w-48 truncate">{v.data.title}</span></span>
                {:else}
                  <span class="text-[12px] text-zinc-400">Nenhum item (não arquivado) no grupo.</span>
                {/each}
              {/if}
            </div>
          {/each}
        </div>
      {/if}
      {#if cited.length}
        <div class="mx-auto mb-2 flex max-w-3xl flex-wrap gap-1">
          {#each cited as v (v.item_id)}
            <span class="chip gap-1 bg-accent-50 pr-1 text-accent-800 dark:bg-accent-500/15 dark:text-accent-200" title="O conteúdo atual do item vai junto com a mensagem">
              <AtSign size={11} /> <span class="code">{v.code}</span>
              <span class="max-w-56 truncate">{v.data.title}</span>
              <button class="rounded p-0.5 hover:bg-accent-100 dark:hover:bg-accent-500/25" title="Tirar" onclick={() => (cited = cited.filter((c) => c.item_id !== v.item_id))}><X size={11} /></button>
            </span>
          {/each}
        </div>
      {/if}
      {#if refs.length}
        <div class="mx-auto mb-2 flex max-w-3xl flex-wrap gap-1">
          {#each refs as p (p.path)}
            <span class="chip gap-1 bg-zinc-100 pr-1 text-zinc-700 dark:bg-zinc-800 dark:text-zinc-200" title="{p.folder ? 'Pasta' : 'Arquivo'} de referência: o caminho vai junto e o Claude lê antes de agir (fora da pasta do projeto ele pode pedir permissão). {p.path}">
              {#if p.folder}<Folder size={11} />{:else}<FileText size={11} />{/if}
              <span class="max-w-56 truncate">{baseName(p.path)}</span>
              <button class="rounded p-0.5 hover:bg-black/5 dark:hover:bg-white/10" title="Tirar" onclick={() => (refs = refs.filter((r) => r.path !== p.path))}><X size={11} /></button>
            </span>
          {/each}
        </div>
      {/if}
      <div class="relative mx-auto flex max-w-3xl items-end gap-2">
        <Menu
          items={REF_KINDS}
          onselect={addRefs}
          centered
          heading="Referência para o Claude"
          class="btn-ghost h-9 w-9 justify-center px-0"
          title="Anexar pastas ou arquivos como referência"
          disabled={!canWrite}
        >
          {#snippet trigger()}<Paperclip size={15} />{/snippet}
        </Menu>
        {#if mention && mentionOptions}
          <div class="card absolute right-11 bottom-full left-0 z-20 mb-1 overflow-hidden py-1 shadow-lg ring-1 ring-black/5" role="listbox">
            {#each mentionGroups as g, i (g.id)}
              {@const n = groupItems(g).length}
              <button
                class="flex w-full items-center gap-2 px-3 py-1.5 text-left text-[13px] {i === mentionIndex ? 'bg-accent-50 dark:bg-accent-500/15' : ''}"
                role="option"
                aria-selected={i === mentionIndex}
                title="Cita o grupo inteiro: vão junto os seus itens não arquivados"
                onmousedown={(e) => e.preventDefault()}
                onmouseenter={() => (mentionIndex = i)}
                onclick={() => pickGroup(g)}
              >
                <span class="flex w-20 shrink-0 items-center gap-1.5"><span class="h-2.5 w-2.5 shrink-0 rounded-full {GROUP_BAR[g.color]}"></span><span class="code">{g.code}</span></span>
                <span class="min-w-0 flex-1 truncate">{g.name}</span>
                {#if g.archived}<span class="text-[11px] text-zinc-400">arquivado</span>{/if}
                <span class="shrink-0 text-[11px] text-zinc-500">grupo · {n === 1 ? "1 item" : `${n} itens`}</span>
              </button>
            {/each}
            {#each mentionItems as v, j (v.item_id)}
              {@const i = mentionGroups.length + j}
              <button
                class="flex w-full items-center gap-2 px-3 py-1.5 text-left text-[13px] {i === mentionIndex ? 'bg-accent-50 dark:bg-accent-500/15' : ''} {j === 0 && mentionGroups.length ? 'border-t border-zinc-100 dark:border-zinc-800' : ''}"
                role="option"
                aria-selected={i === mentionIndex}
                onmousedown={(e) => e.preventDefault()}
                onmouseenter={() => (mentionIndex = i)}
                onclick={() => pick(v)}
              >
                <span class="code w-20 shrink-0">{v.code}</span>
                <span class="min-w-0 flex-1 truncate">{v.data.title}</span>
                {#if v.data.archived}<span class="text-[11px] text-zinc-400">arquivado</span>{/if}
                <Badges status={v.data.status} />
              </button>
            {/each}
            {#if mentionHidden}
              {@const i = mentionGroups.length + mentionItems.length}
              <button
                class="flex w-full items-center gap-2 px-3 py-1.5 text-left text-[12px] text-zinc-500 dark:text-zinc-400 {mentionItems.length ? 'border-t border-zinc-100 dark:border-zinc-800' : ''} {i === mentionIndex ? 'bg-accent-50 dark:bg-accent-500/15' : ''}"
                role="option"
                aria-selected={i === mentionIndex}
                title="Mostra também os itens concluídos, descartados e arquivados (só nesta busca)"
                onmousedown={(e) => e.preventDefault()}
                onmouseenter={() => (mentionIndex = i)}
                onclick={showAllMentions}
              >
                {#if !mentionItems.length}<span>Nenhum item em aberto —</span>{/if}
                <span class="font-medium text-accent-600 dark:text-accent-400">Mostrar todos</span>
                <span>({mentionHidden} {mentionHidden === 1 ? "concluído, descartado ou arquivado" : "concluídos, descartados ou arquivados"})</span>
              </button>
            {/if}
          </div>
        {/if}
        <textarea
          bind:this={textarea}
          bind:value={draft}
          rows="1"
          class="input min-h-9 flex-1 resize-none"
          placeholder={canWrite ? "Escreva para o Claude… (@ cita um item ou um grupo · Enter envia · Shift+Enter quebra a linha · Ctrl+Enter continua listas)" : "Este chat não pode ser continuado aqui."}
          disabled={!canWrite}
          onkeydown={keydown}
          oninput={updateMention}
          onclick={updateMention}
          onblur={() => (mention = null)}
        ></textarea>
        {#if busy}
          <button class="btn-secondary h-9" onclick={stop} title="Parar a resposta (Esc)"><Square size={13} /> Parar</button>
        {:else}
          <button class="btn-primary h-9 w-9 justify-center px-0" onclick={() => send()} disabled={!canWrite || (!draft.trim() && !cited.length && !citedGroups.length && !refs.length) || sending} title="Enviar (Enter)">
            {#if sending}<LoaderCircle size={15} class="animate-spin" />{:else}<ArrowUp size={16} />{/if}
          </button>
        {/if}
      </div>
      {#if current}
        <p class="mx-auto mt-1 max-w-3xl text-[11px] text-zinc-400">Criado em {formatDate(current.created_at)} · sessão {current.session_id.slice(0, 8)}</p>
      {/if}
    </div>
  </section>

  {#if !current || current.local}
    <ChatCommands {entries} {busy} onjump={jumpTo} />
  {/if}
</div>

{#if linking && projectId != null}
  <LinkChatsDialog {projectId} repoPath={repo?.path ?? null} onclose={() => (linking = false)} onlinked={linked} />
{/if}
