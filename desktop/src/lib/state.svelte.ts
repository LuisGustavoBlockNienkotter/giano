// Global UI state (Svelte 5 runes). Components read and mutate `store` directly.

import { listen } from "@tauri-apps/api/event";
import { api, errorMessage, onPatch } from "./api";
import { buildLabel, formatDate } from "./format";
import type {
  AppStatus,
  CiRun,
  ItemData,
  ItemView,
  Meta,
  ProgressEvent,
  Project,
  ProjectView,
  ProjectPatch,
  ItemGroup,
  RepoCheck,
  RepoInfo,
  PriorityValue,
  StatusValue,
  ItemTypeValue,
  NoteStatusValue,
  ChatEvent,
  ChatMode,
  BuildInfo,
  RestartRequest,
  Startup,
  ModelChoice,
  ProjectChat,
} from "./types";

export type View = "items" | "group" | "notes" | "revisions" | "repo" | "chat" | "settings";

/** State of a chat in the popover of running chats (GIANO-34). */
export type ChatRunState = "running" | "waiting" | "done";
export interface ChatRun {
  projectId: number;
  state: ChatRunState;
  pending: number;
}

export type EditorRequest =
  | { mode: "new"; projectId: number; sourceNoteId?: number | null; initial?: Partial<ItemData>; groupId?: number }
  | { mode: "edit"; item: ItemView }
  | { mode: "addendum"; base: ItemView; original: ItemView | null }
  | { mode: "view"; item: ItemView };

export interface Toast {
  id: number;
  message: string;
  kind: "info" | "success" | "error";
}

/** A context menu (right click) at the pointer, rendered by `Overlays` (GIANO-16). */
export interface ContextMenuRequest {
  x: number;
  y: number;
  items: { label: string; run: () => void | Promise<void> }[];
}

export interface DialogRequest {
  id: number;
  title: string;
  message: string;
  confirmLabel: string;
  cancelLabel: string | null;
  danger: boolean;
  resolve: (ok: boolean) => void;
}

export interface Busy {
  title: string;
  task: string;
  done: number;
  total: number;
}

let seq = 0;

/** PRs still open are read again from GitHub this often while the app is open. */
const PR_CHECK_MS = 5 * 60 * 1000;

class Store {
  status = $state<AppStatus | null>(null);
  meta = $state<Meta | null>(null);
  projects = $state<Project[]>([]);
  projectId = $state<number | null>(null);
  view = $state<View>("items");

  /** The loaded project (items at `viewRev`, archived included). */
  pv = $state<ProjectView | null>(null);
  /** null = latest revision. */
  viewRev = $state<number | null>(null);
  showArchive = $state(false);
  selectedItemId = $state<number | null>(null);
  /** The item's timeline is expanded in the detail (kept from item to item; loaded only
   * while expanded, so moving through the list does no query). */
  itemTimelineOpen = $state(false);
  tags = $state<string[]>([]);
  /** The group whose screen is open (`view === "group"`, GIANO-18). */
  groupId = $state<number | null>(null);
  /** "Adicionar ao grupo…" of the items of the list (the dialog with search and "Novo grupo"). */
  addToGroup = $state<{ itemIds: number[]; onDone?: () => void } | null>(null);
  /** "Sugerir grupos" dialog open (GIANO-18.4). */
  suggestGroups = $state(false);

  editor = $state<EditorRequest | null>(null);
  projectDialog = $state<{ project: Project | null } | null>(null);
  /**
   * HTML export dialog. `itemIds`: items to preselect (`null` = all). `quick`: generate the
   * file right away with those items, without the options (no status change, no control date).
   */
  /** `groupId`: opened from a group's screen (GIANO-18.3): `itemIds` are its items. */
  exportHtml = $state<{ itemIds: number[] | null; quick: boolean; groupId?: number } | null>(null);
  /** Open a revision (collects a block of changes) or close the open one. */
  revisionDialog = $state<"open" | "close" | null>(null);
  searchOpen = $state(false);
  /** Note to open when the notes view shows up (search result, quick note). */
  pendingNoteId = $state<number | null>(null);

  /** Repository of the selected project on this computer (loaded by the repository view). */
  repoInfo = $state<RepoInfo | null>(null);
  repoChecks = $state<RepoCheck[]>([]);
  /** The "Atualizar e verificar" running (it keeps running while other screens are used). */
  repoRun = $state<{ projectId: number; message: string } | null>(null);
  /** The check whose result is open (item links change status from it). */
  checkDialog = $state<RepoCheck | null>(null);

  /** Chats with something to show in the popover of running chats (GIANO-34), any project:
   * answering, waiting for the user (a question or a permission) or done and not seen yet.
   * `pending` = permission requests / questions not answered. */
  chatRuns = $state<Record<number, ChatRun>>({});
  /** Names of the chats (for the popover), filled from the chat lists read. */
  chatTitles = $state<Record<number, string>>({});
  /** The chat on screen (ChatView), null when none: its end is seen as it happens. */
  chatOnScreen = $state<number | null>(null);
  /** A chat to open in the chat screen (clicked in the popover); ChatView takes it. */
  openChatRequest = $state<number | null>(null);
  /** Chats answering right now (any project): a dot in the list, and the list reloads after. */
  chatBusy = $state<Record<number, boolean>>({});
  /** Permission mode chosen per chat (key "new" = the chat being started). */
  chatModes = $state<Record<string, ChatMode>>({});
  /** The models Claude Code offers (from the first chat process of the session, GIANO-29). */
  chatModels = $state<ModelChoice[]>([]);
  /** Chat last open per project (null = a new chat): the chat screen opens it again. */
  lastChat = $state<Record<number, number | null>>({});
  /** Items to cite in the chat when its screen shows up ("Citar no chat"). */
  chatCite = $state<number[]>([]);
  /** "Desenvolver em novo chat" / "Desenvolver grupo": the chat screen starts a new chat
   * developing this item, or this group (GIANO-18.2: named after it and linked to it). With
   * `prompt` (GIANO-31: fixing a failed release) it sends that text, named `title`. */
  chatDevelop = $state<{
    projectId: number;
    itemId: number | null;
    groupId: number | null;
    prompt?: string;
    title?: string;
  } | null>(null);
  /** The release workflow of the version just generated, followed with `gh` (GIANO-31,
   * `actions.watchRelease`). `run` = the last answer (null = not created yet). */
  releaseWatch = $state<{
    version: string;
    tag: string;
    commit: string;
    sha: string;
    projectCode: string | null;
    run: CiRun | null;
    error: string | null;
    done: boolean;
  } | null>(null);
  /** Sent to the chat when it opens (the message Claude left for after a Giano update). */
  chatSendOnOpen = $state<{ chatId: number; text: string } | null>(null);

  /** Claude built the Giano in a chat and asked to restart into it: the chat shows the offer. */
  restartOffer = $state<{ chatId: number; request: RestartRequest } | null>(null);
  /** The build of the Giano started by "Compilar e reiniciar" (output lines, error). */
  gianoBuild = $state<{ projectId: number; running: boolean; lines: string[]; error: string | null } | null>(null);

  toasts = $state<Toast[]>([]);
  dialogs = $state<DialogRequest[]>([]);
  contextMenu = $state<ContextMenuRequest | null>(null);
  busy = $state<Busy | null>(null);

  /** Extra refresh callbacks registered by views (notes list...). */
  private refreshers = new Set<() => Promise<void> | void>();
  /** PR check warnings already shown (no `gh`, offline...): once per session each. */
  private prWarnings = new Set<string>();

  get project(): Project | null {
    return this.projects.find((p) => p.id === this.projectId) ?? null;
  }

  /** The group of each item of the loaded project (one item, one group). */
  get groupOf(): Map<number, ItemGroup> {
    const out = new Map<number, ItemGroup>();
    for (const g of this.pv?.groups ?? []) for (const m of g.members) out.set(m.item_id, g);
    return out;
  }

  /** The loaded items by id. */
  get itemsById(): Map<number, ItemView> {
    return new Map((this.pv?.items ?? []).map((v) => [v.item_id, v]));
  }

  get readOnly(): boolean {
    return !!this.pv && (this.pv.rev !== this.pv.latest_rev || !this.pv.project.active);
  }

  // -- labels ---------------------------------------------------------------

  private find(list: Exclude<keyof Meta, "auto_archive">, value: string) {
    return this.meta?.[list].find((c) => c.value === value);
  }
  typeLabel = (v: ItemTypeValue) => this.find("item_types", v)?.label ?? v;
  typePlural = (v: ItemTypeValue) => this.find("item_types", v)?.plural ?? v;
  priorityLabel = (v: PriorityValue) => this.find("priorities", v)?.label ?? v;
  statusLabel = (v: StatusValue) => this.find("statuses", v)?.label ?? v;
  noteStatusLabel = (v: NoteStatusValue) => this.find("note_statuses", v)?.label ?? v;

  // -- running chats (GIANO-34) -----------------------------------------------

  /** A chat event: the chat's state in the popover. */
  private trackChat(chatId: number, projectId: number, ev: ChatEvent) {
    const run = this.chatRuns[chatId];
    if (ev.type === "init") {
      this.setChatRun(chatId, { projectId, state: run?.pending ? "waiting" : "running", pending: run?.pending ?? 0 });
    } else if (ev.type === "permission") {
      const pending = (run?.pending ?? 0) + 1;
      this.setChatRun(chatId, { projectId, state: "waiting", pending });
    } else if (ev.type === "result") {
      this.setChatRun(chatId, { projectId, state: "done", pending: 0 });
    } else if (ev.type === "delta" || ev.type === "entry") {
      if (!run) this.setChatRun(chatId, { projectId, state: "running", pending: 0 });
    }
    if (this.chatTitles[chatId] == null) void this.loadChatTitles(projectId);
  }

  /** The Claude Code process of a chat ended: a turn cut short counts as done (to be seen). */
  private chatExited(chatId: number, projectId: number) {
    const run = this.chatRuns[chatId];
    if (run && run.state !== "done") this.setChatRun(chatId, { projectId, state: "done", pending: 0 });
  }

  /** `null` = nothing to show. A chat done while on screen is seen at once. */
  setChatRun(chatId: number, run: ChatRun | null) {
    const next = { ...this.chatRuns };
    if (run && !(run.state === "done" && this.chatOnScreen === chatId && this.view === "chat")) next[chatId] = run;
    else delete next[chatId];
    this.chatRuns = next;
  }

  /** A permission request / question of a chat was answered (or dropped). */
  chatAnswered(chatId: number) {
    const run = this.chatRuns[chatId];
    if (!run || run.state !== "waiting") return;
    const pending = Math.max(0, run.pending - 1);
    this.setChatRun(chatId, { ...run, pending, state: pending ? "waiting" : "running" });
  }

  /** The chat screen shows this chat (null = none): a finished answer is now seen. */
  seeChat(chatId: number | null) {
    this.chatOnScreen = chatId;
    if (chatId != null && this.chatRuns[chatId]?.state === "done") this.setChatRun(chatId, null);
  }

  /** Remember the names of chats read by a screen. */
  noteChats(chats: ProjectChat[]) {
    const next = { ...this.chatTitles };
    for (const c of chats) next[c.id] = c.title;
    this.chatTitles = next;
  }

  /** Projects whose chat names are being read (once, not on every streamed event). */
  private titlesLoading = new Set<number>();

  private async loadChatTitles(projectId: number) {
    if (this.titlesLoading.has(projectId)) return;
    this.titlesLoading.add(projectId);
    try {
      this.noteChats(await api.listChats(projectId));
    } catch {
      // only the names of the popover: it shows "Chat" meanwhile
    } finally {
      this.titlesLoading.delete(projectId);
    }
  }

  /** Open a chat of the current project (popover of running chats). */
  openChat(chatId: number) {
    if (this.projectId != null) this.lastChat = { ...this.lastChat, [this.projectId]: chatId };
    // Already on the chat screen: it opens the chat; else it opens `lastChat` when it shows up.
    if (this.view === "chat") this.openChatRequest = chatId;
    else this.view = "chat";
  }

  // -- loading --------------------------------------------------------------

  async init() {
    listen<{ project_id: number; message: string }>("repo_check", (e) => {
      if (this.repoRun?.projectId === e.payload.project_id) this.repoRun = { ...this.repoRun, message: e.payload.message };
    });
    listen<{ chat_id: number; project_id: number; event: ChatEvent }>("chat", (e) => {
      this.trackChat(e.payload.chat_id, e.payload.project_id, e.payload.event);
      const ev = e.payload.event;
      // A turn starts (also the one Claude Code starts by itself when a background task ends).
      if (ev.type === "init" && !this.chatBusy[e.payload.chat_id]) this.chatBusy = { ...this.chatBusy, [e.payload.chat_id]: true };
      if (ev.type === "result") {
        this.chatBusy = { ...this.chatBusy, [e.payload.chat_id]: false };
        if (ev.restart) {
          this.restartOffer = { chatId: e.payload.chat_id, request: ev.restart };
          if (this.view !== "chat") this.toast("Build novo do Giano pronto: reinicie pelo chat.", "info");
        }
        // Claude ran `giano`: the list of items may have changed.
        if (ev.used_giano && this.pv) this.loadProject();
      }
    });
    listen<{ chat_id: number; project_id: number }>("chat_exit", (e) => {
      this.chatExited(e.payload.chat_id, e.payload.project_id);
      this.chatBusy = { ...this.chatBusy, [e.payload.chat_id]: false };
    });
    listen<{ line: string }>("giano_build", (e) => {
      if (this.gianoBuild?.running) this.gianoBuild = { ...this.gianoBuild, lines: [...this.gianoBuild.lines.slice(-199), e.payload.line] };
    });
    listen<ProgressEvent>("progress", (e) => {
      if (this.busy) {
        this.busy = { ...this.busy, task: e.payload.task, done: e.payload.done, total: e.payload.total };
      }
    });
    this.meta = await api.meta();
    await this.loadStatus();
    void this.checkPrs();
    setInterval(() => void this.checkPrs(), PR_CHECK_MS);
    if (this.status?.open) {
      const startup = await api.startupInfo().catch(() => null);
      if (startup) await this.applyStartup(startup);
    }
  }

  /** Opened by an update: back to the project and the chat (with its mode and message). */
  private async applyStartup(s: Startup) {
    if (s.project_id != null && this.projects.some((p) => p.id === s.project_id)) {
      await this.selectProject(s.project_id);
      if (s.chat_id != null) {
        this.lastChat = { ...this.lastChat, [s.project_id]: s.chat_id };
        if (s.mode) this.chatModes = { ...this.chatModes, [String(s.chat_id)]: s.mode };
        if (s.message) this.chatSendOnOpen = { chatId: s.chat_id, text: s.message };
        this.view = "chat";
      }
    }
    if (s.updated && this.status) {
      // GIANO-27: the `giano` CLI is reinstalled from the same code (when uv tool installed it).
      const cli = s.cli_updated ? " CLI atualizada." : "";
      this.toast(`Giano atualizado: ${buildLabel(this.status.build)}.${cli}`);
      if (s.cli_error) void this.cliNotUpdated(s.cli_error);
    }
  }

  // -- updating the Giano from its own code (GIANO-6) ------------------------

  /** The app updated but the `giano` CLI did not (GIANO-27): a warning that stays until
   * dismissed, offering to copy the manual command. */
  private async cliNotUpdated(why: string) {
    const command = why.match(/uv tool install .*--reinstall/)?.[0] ?? null;
    const copy = await this.confirm(why, {
      title: "A CLI giano não foi atualizada",
      confirmLabel: command ? "Copiar comando" : "OK",
      cancelLabel: command ? "Fechar" : null,
    });
    if (copy && command) {
      await navigator.clipboard.writeText(command).then(
        () => this.toast("Comando copiado.", "info"),
        () => this.toast(command, "info"),
      );
    }
  }

  /** Install the build of the project's repository and reopen in the chat (if any). `ask`:
   * confirm first (an editor open always asks: its unsaved text would be lost). */
  async restartGiano(projectId: number, chatId: number | null, build: BuildInfo, message: string | null, ask: boolean) {
    if (ask || this.editor) {
      const where = chatId != null ? "e voltar a este chat" : `no projeto ${this.project?.code ?? ""}`;
      const ok = await this.confirm(
        `Fechar o Giano e abrir a versão nova (${buildLabel(build)}) ${where}?` +
          (this.editor ? " O item aberto no editor perde o que não foi salvo." : " O que não foi salvo em outras telas se perde."),
        { title: "Reiniciar o Giano", confirmLabel: "Reiniciar" },
      );
      if (!ok) return;
    }
    const mode = chatId != null ? (this.chatModes[String(chatId)] ?? null) : null;
    this.busy = { title: "Reiniciando o Giano…", task: "Instalando o build novo", done: 0, total: 0 };
    try {
      await api.restartGiano(projectId, chatId, mode, message);
      if (this.restartOffer?.chatId === chatId) this.restartOffer = null;
    } catch (e) {
      this.busy = null;
      this.toast(errorMessage(e), "error");
    }
  }

  /** "Compilar e reiniciar": build the Giano from the project's repository, then offer the restart. */
  async buildGiano(projectId: number) {
    if (this.gianoBuild?.running) return;
    this.gianoBuild = { projectId, running: true, lines: [], error: null };
    try {
      const build = await api.buildGiano(projectId);
      this.gianoBuild = { ...this.gianoBuild, running: false };
      await this.restartGiano(projectId, null, build, null, true);
    } catch (e) {
      const message = errorMessage(e);
      this.gianoBuild = { ...this.gianoBuild!, running: false, error: message === "Cancelado." ? null : message };
      if (message === "Cancelado.") this.toast("Build cancelado.", "info");
    }
  }

  async loadStatus() {
    this.status = await api.appStatus();
    if (this.status.open) {
      await this.loadProjects();
    } else {
      this.projects = [];
      this.pv = null;
    }
  }

  async loadProjects() {
    this.projects = await api.listProjects();
    if (!this.projects.some((p) => p.id === this.projectId)) {
      const saved = Number(localStorage.getItem("giano.project") ?? "0");
      const first = this.projects.find((p) => p.id === saved) ?? this.projects.find((p) => p.active) ?? this.projects[0];
      this.projectId = first?.id ?? null;
      this.viewRev = null;
    }
    await this.loadProject();
  }

  async selectProject(id: number) {
    if (id === this.projectId) return;
    this.projectId = id;
    this.viewRev = null;
    this.showArchive = false;
    this.selectedItemId = null;
    this.groupId = null;
    if (this.view === "group") this.view = "items";
    this.repoInfo = null;
    this.repoChecks = [];
    try {
      localStorage.setItem("giano.project", String(id));
    } catch {
      /* private storage: not important */
    }
    await this.loadProject();
    void this.checkPrs();
  }

  async loadProject() {
    if (this.projectId == null) {
      this.pv = null;
      return;
    }
    try {
      const [pv, tags] = await Promise.all([api.loadProject(this.projectId, this.viewRev), api.allTags()]);
      this.pv = pv;
      this.tags = tags;
      const auto = pv.auto_archived;
      if (auto.length) {
        const what = auto.length === 1 ? `${auto[0]} arquivado` : `${auto.length} itens arquivados`;
        this.toast(`Arquivamento automático: ${what} (concluídos há mais que o prazo do projeto).`, "info");
      }
      const groups = pv.auto_archived_groups ?? [];
      if (groups.length) {
        const what = groups.length === 1 ? `grupo ${groups[0]} arquivado` : `${groups.length} grupos arquivados (${groups.join(", ")})`;
        this.toast(`Arquivamento automático: ${what}, com todos os itens concluídos e arquivados.`, "info");
      }
      if (this.viewRev != null && pv.rev === pv.latest_rev) this.viewRev = null;
    } catch (e) {
      this.toast(errorMessage(e), "error");
    }
  }

  /** Apply what a write changed (GIANO-15.3) to the loaded list, in place, instead of
   * reloading the project: replaced/inserted items (in the list's order: number, then
   * addendum), deleted ones, the latest revision, the PRs touched and the new tags. A patch
   * of another project is ignored; with an old revision on screen the project is reloaded. */
  applyPatch(p: ProjectPatch) {
    const pv = this.pv;
    if (!pv || pv.project.id !== p.project_id) return;
    if (this.viewRev != null) {
      void this.loadProject();
      return;
    }
    const removed = new Set(p.removed);
    let items = pv.items.filter((v) => !removed.has(v.item_id));
    for (const v of p.items) {
      const i = items.findIndex((x) => x.item_id === v.item_id);
      if (i >= 0) {
        items[i] = v;
      } else {
        const at = items.findIndex((x) => x.number > v.number || (x.number === v.number && x.addendum > v.addendum));
        items = at < 0 ? [...items, v] : [...items.slice(0, at), v, ...items.slice(at)];
      }
    }
    if (this.selectedItemId != null && removed.has(this.selectedItemId)) {
      // The next item of the list (or the previous one, at the end).
      const old = pv.items.findIndex((v) => v.item_id === this.selectedItemId);
      const next = pv.items.slice(old + 1).find((v) => !removed.has(v.item_id)) ??
        pv.items.slice(0, old).reverse().find((v) => !removed.has(v.item_id));
      this.selectedItemId = next?.item_id ?? null;
    }
    pv.items = items;
    pv.latest_rev = p.latest_rev;
    pv.rev = p.latest_rev;
    pv.revision = p.revision;
    if (p.prs) {
      const prs = { ...pv.prs };
      for (const [id, list] of Object.entries(p.prs)) {
        if (list.length) prs[Number(id)] = list;
        else delete prs[Number(id)];
      }
      pv.prs = prs;
    }
    if (p.groups || p.removed_groups?.length) {
      const removedGroups = new Set(p.removed_groups ?? []);
      let groups = pv.groups.filter((g) => !removedGroups.has(g.id));
      for (const g of p.groups ?? []) {
        const i = groups.findIndex((x) => x.id === g.id);
        if (i >= 0) groups[i] = g;
        else groups = [...groups, g].sort((a, b) => a.number - b.number);
      }
      pv.groups = groups;
      if (removedGroups.size) {
        const gprs = { ...pv.group_prs };
        for (const id of removedGroups) delete gprs[id];
        pv.group_prs = gprs;
      }
      if (this.groupId != null && removedGroups.has(this.groupId)) {
        this.groupId = null;
        if (this.view === "group") this.view = "items";
      }
    }
    if (p.group_prs) {
      const gprs = { ...pv.group_prs };
      for (const [id, list] of Object.entries(p.group_prs)) {
        if (list.length) gprs[Number(id)] = list;
        else delete gprs[Number(id)];
      }
      pv.group_prs = gprs;
    }
    if (p.pr_summary) {
      const summary = { ...pv.pr_summary };
      for (const [id, s] of Object.entries(p.pr_summary)) {
        if (s) summary[Number(id)] = s;
        else delete summary[Number(id)];
      }
      pv.pr_summary = summary;
    }
    // Tags only grow here (a tag no longer used leaves on the next full load).
    const tags = new Set(this.tags);
    const before = tags.size;
    for (const v of p.items) for (const t of v.data.tags) tags.add(t);
    if (tags.size !== before) this.tags = [...tags].sort();
  }

  async showRevision(rev: number | null) {
    this.viewRev = rev;
    this.view = "items";
    await this.loadProject();
  }

  // -- repository ------------------------------------------------------------

  async loadRepo() {
    const id = this.projectId;
    if (id == null) return;
    try {
      const [info, checks] = await Promise.all([api.repoInfo(id), api.listRepoChecks(id)]);
      if (id !== this.projectId) return;
      this.repoInfo = info;
      this.repoChecks = checks;
    } catch (e) {
      this.toast(errorMessage(e), "error");
    }
  }

  /** "Atualizar e verificar" (`pull`) or "Verificar sem atualizar". A refused pull offers to
   * verify without it. The result opens in the check dialog. */
  async runCheck(pull: boolean): Promise<void> {
    const id = this.projectId;
    if (id == null || this.repoRun) return;
    this.repoRun = { projectId: id, message: pull ? "Atualizando o repositório (git pull)…" : "Lendo os commits…" };
    try {
      const out = await api.runRepoCheck(id, pull);
      if (out.check) {
        if (this.projectId !== id) await this.selectProject(id);
        this.viewRev = null;
        await this.loadProject();
        this.checkDialog = out.check;
        const n = out.check.result.items.length;
        this.toast(`Verificação concluída: ${n === 1 ? "1 item tocado" : `${n} itens tocados`}.`);
      } else {
        const since = out.since ? ` desde a verificação de ${formatDate(out.since)}` : "";
        this.toast(`Nenhum commit novo${since}.`, "info");
      }
    } catch (e) {
      const message = errorMessage(e);
      if (pull && message.startsWith("O git pull não foi feito")) {
        this.repoRun = null;
        const ok = await this.confirm(message, {
          title: "Pull não feito",
          confirmLabel: "Verificar sem atualizar",
        });
        if (ok) return this.runCheck(false);
      } else if (message !== "Cancelado.") {
        this.toast(message, "error");
      }
    } finally {
      this.repoRun = null;
      if (this.projectId === id) await this.loadRepo();
    }
  }

  // -- pull requests (GIANO-7) ------------------------------------------------

  /** Read from GitHub the PRs of the project still open (or never read). Never changes an
   * item: the list only shows the status. Failures keep the last known status and are
   * mentioned once (no `gh`, not logged in, offline). */
  async checkPrs() {
    const id = this.projectId;
    if (id == null || !this.status?.open) return;
    try {
      const out = await api.checkPrs(id);
      if (out.changed && this.projectId === id) {
        await this.loadProject();
        this.toast(out.changed === 1 ? "Status de 1 PR atualizado pelo GitHub." : `Status de ${out.changed} PRs atualizado pelo GitHub.`, "info");
      }
      if (out.warning && !this.prWarnings.has(out.warning)) {
        this.prWarnings.add(out.warning);
        this.toast(out.warning, "info");
      }
    } catch {
      /* the list keeps the last known status */
    }
  }

  onRefresh(fn: () => Promise<void> | void) {
    this.refreshers.add(fn);
    return () => this.refreshers.delete(fn);
  }

  /** F5 / window focus: reload everything shown (changes made by the TUI or another computer). */
  async refresh(quiet = false) {
    try {
      const status = await api.appStatus();
      this.status = status;
      if (!status.open) return;
      await this.loadProjects();
      for (const fn of this.refreshers) await fn();
      if (!quiet) {
        this.toast("Dados atualizados.", "info");
        void this.checkPrs();
      }
    } catch (e) {
      if (!quiet) this.toast(errorMessage(e), "error");
    }
  }

  // -- feedback -------------------------------------------------------------

  /** Opens a context menu at the pointer of a right click (instead of the WebView's own). */
  showContextMenu(e: MouseEvent, items: ContextMenuRequest["items"]) {
    e.preventDefault();
    e.stopPropagation();
    this.contextMenu = { x: e.clientX, y: e.clientY, items };
  }

  toast(message: string, kind: Toast["kind"] = "success") {
    const id = ++seq;
    this.toasts = [...this.toasts, { id, message, kind }];
    setTimeout(() => (this.toasts = this.toasts.filter((t) => t.id !== id)), kind === "error" ? 7000 : 3500);
  }

  confirm(
    message: string,
    opts: { title?: string; confirmLabel?: string; cancelLabel?: string | null; danger?: boolean } = {},
  ): Promise<boolean> {
    return new Promise((resolve) => {
      this.dialogs = [
        ...this.dialogs,
        {
          id: ++seq,
          title: opts.title ?? "Confirmar",
          message,
          confirmLabel: opts.confirmLabel ?? "Confirmar",
          cancelLabel: opts.cancelLabel === undefined ? "Cancelar" : opts.cancelLabel,
          danger: opts.danger ?? false,
          resolve,
        },
      ];
    });
  }

  closeDialog(id: number, ok: boolean) {
    const d = this.dialogs.find((x) => x.id === id);
    this.dialogs = this.dialogs.filter((x) => x.id !== id);
    d?.resolve(ok);
  }

  /** Run a long operation behind a progress overlay; returns its result or null on error. */
  async withBusy<T>(title: string, fn: () => Promise<T>): Promise<T | null> {
    this.busy = { title, task: "", done: 0, total: 0 };
    try {
      return await fn();
    } catch (e) {
      this.toast(errorMessage(e), "error");
      return null;
    } finally {
      this.busy = null;
    }
  }

  /** Any overlay open: global shortcuts stay quiet. */
  get overlayOpen(): boolean {
    return (
      !!this.editor ||
      !!this.projectDialog ||
      !!this.exportHtml ||
      !!this.revisionDialog ||
      !!this.checkDialog ||
      !!this.addToGroup ||
      this.searchOpen ||
      this.dialogs.length > 0 ||
      !!this.busy
    );
  }
}

export const store = new Store();
onPatch((p) => store.applyPatch(p));

export function emptyItem(): ItemData {
  return {
    title: "",
    type: "improvement",
    priority: "medium",
    difficulty: 3,
    status: "open",
    tags: [],
    body: "",
    archived: false,
  };
}
