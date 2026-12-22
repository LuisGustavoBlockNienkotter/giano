// Typed wrappers around the Tauri commands (src-tauri/src/commands.rs).
// Tauri converts camelCase arguments to the snake_case Rust parameters.

import { invoke } from "@tauri-apps/api/core";
import type {
  AppStatus,
  ReleaseInfo,
  ReleasePlan,
  ReleaseResult,
  CmdError,
  DiffView,
  ExportOutcome,
  ItemData,
  ItemView,
  Meta,
  PrLinkResult,
  GroupPrLinkResult,
  Note,
  NoteInput,
  NoteStatusValue,
  Project,
  ProjectView,
  PrCheckOutcome,
  Revision,
  RepoCheck,
  RepoInfo,
  CheckOutcome,
  ChatHistory,
  ChatMode,
  ProjectChat,
  SearchHit,
  SessionChoice,
  SettingsView,
  StatusValue,
  TursoConnected,
  UpdateResult,
  BuildInfo,
  GianoUpdateInfo,
  Startup,
  TimelineEntry,
  Patched,
  ProjectPatch,
  GroupAddResult,
  GroupData,
  ItemGroup,
  GroupSuggestions,
  PriorityValue,
} from "./types";

/** Applies the patch of a write to the loaded list (set by the store; GIANO-15.3). */
let patchHandler: ((patch: ProjectPatch) => void) | null = null;

export function onPatch(fn: (patch: ProjectPatch) => void) {
  patchHandler = fn;
}

/** A write command that returns `{ value, patch }`: the patch goes to the list, the caller
 * gets the value. */
async function patched<T>(cmd: string, args: Record<string, unknown>): Promise<T> {
  const r = await invoke<Patched<T>>(cmd, args);
  if (r.patch) patchHandler?.(r.patch);
  return r.value;
}

export function errorMessage(e: unknown): string {
  if (e && typeof e === "object" && "message" in e) return String((e as CmdError).message);
  return String(e);
}

export function isConflict(e: unknown): boolean {
  return !!e && typeof e === "object" && (e as CmdError).kind === "conflict";
}

export const api = {
  appStatus: () => invoke<AppStatus>("app_status"),
  reconnect: () => invoke<AppStatus>("reconnect"),
  useLocalDatabase: () => invoke<AppStatus>("use_local_database"),
  meta: () => invoke<Meta>("meta"),

  listProjects: () => invoke<Project[]>("list_projects"),
  createProject: (code: string, name: string, description: string) =>
    invoke<Project>("create_project", { code, name, description }),
  updateProject: (id: number, code: string, name: string, description: string, active: boolean) =>
    invoke<Project>("update_project", { id, code, name, description, active }),
  setProjectAutoArchive: (id: number, days: number | null) =>
    invoke<Project>("set_project_auto_archive", { id, days }),
  loadProject: (projectId: number, rev: number | null) => invoke<ProjectView>("load_project", { projectId, rev }),

  getItem: (itemId: number, rev: number | null = null) => invoke<ItemView | null>("get_item", { itemId, rev }),
  itemHistory: (itemId: number) => invoke<ItemView[]>("item_history", { itemId }),
  itemTimeline: (itemId: number) => invoke<TimelineEntry[]>("item_timeline", { itemId }),
  itemMarkdown: (itemId: number, rev: number | null) => invoke<string>("item_markdown", { itemId, rev }),
  allTags: () => invoke<string[]>("all_tags"),
  createItem: (projectId: number, data: ItemData, sourceNoteId: number | null = null) =>
    patched<ItemView>("create_item", { projectId, data, sourceNoteId }),
  createAddendum: (itemId: number, data: ItemData) => patched<ItemView>("create_addendum", { itemId, data }),
  updateItem: (itemId: number, data: ItemData, expectedVersionId: number | null, force = false) =>
    patched<UpdateResult>("update_item", { itemId, data, expectedVersionId, force }),
  deleteItem: (itemId: number) => patched<number>("delete_item", { itemId }),
  archiveItem: (itemId: number) => patched<ItemView>("archive_item", { itemId }),
  unarchiveItem: (itemId: number) => patched<ItemView>("unarchive_item", { itemId }),
  /** One revision for all the items that change, all or nothing. */
  setArchivedMany: (itemIds: number[], archived: boolean) =>
    patched<ItemView[]>("set_archived_many", { itemIds, archived }),
  /** Not versioned: no revision. `day` = `YYYY-MM-DD`, or null to clear. */
  setControlDate: (itemIds: number[], day: string | null) => invoke<ItemView[]>("set_control_date", { itemIds, day }),
  linkPr: (itemIds: number[], url: string, setDeveloped = true) =>
    patched<PrLinkResult>("link_pr", { itemIds, url, setDeveloped }),
  unlinkPr: (itemId: number, url: string) => patched<null>("unlink_pr", { itemId, url }),
  /** A PR for the whole group (GIANO-18.2): its items show it; those not done yet → Desenvolvido. */
  linkGroupPr: (groupId: number, url: string, setDeveloped = true) =>
    patched<GroupPrLinkResult>("link_group_pr", { groupId, url, setDeveloped }),
  unlinkGroupPr: (groupId: number, url: string) => patched<null>("unlink_group_pr", { groupId, url }),
  // Groups of items (GIANO-18): not versioned, no revision.
  createGroup: (
    projectId: number,
    group: { name: string; color?: string | null; description?: string; difficulty?: number | null; priority?: PriorityValue | null },
    itemIds: number[] = [],
    moveItems = false,
  ) => patched<GroupAddResult>("create_group", { projectId, group, itemIds, moveItems }),
  updateGroup: (groupId: number, data: GroupData) => patched<ItemGroup>("update_group", { groupId, data }),
  deleteGroup: (groupId: number) => patched<ItemGroup>("delete_group", { groupId }),
  /** An item already in another group is refused unless `moveItems`. */
  addToGroup: (groupId: number, itemIds: number[], moveItems = false) =>
    patched<GroupAddResult>("add_to_group", { groupId, itemIds, moveItems }),
  removeFromGroup: (projectId: number, itemIds: number[]) => patched<null>("remove_from_group", { projectId, itemIds }),
  reorderGroup: (groupId: number, itemIds: number[]) => patched<ItemGroup>("reorder_group", { groupId, itemIds }),
  /** Archive (it leaves the sidebar, filter and grouped list; its items stay) or restore a group (GIANO-18.3). */
  setGroupArchived: (groupId: number, archived: boolean) => patched<ItemGroup>("set_group_archived", { groupId, archived }),
  /** Read from GitHub (`gh`) the PRs still open or never read; not versioned. */
  checkPrs: (projectId: number) => invoke<PrCheckOutcome>("check_prs", { projectId }),
  /** `repoCheck`: changed from the result of "Atualizar e verificar" (GIANO-23 event source). */
  setStatusMany: (itemIds: number[], status: StatusValue, repoCheck = false) =>
    patched<ItemView[]>("set_status_many", { itemIds, status, repoCheck }),

  listRevisions: (projectId: number) => invoke<Revision[]>("list_revisions", { projectId }),
  openRevision: (projectId: number, summary: string) => patched<Revision>("open_revision", { projectId, summary }),
  closeRevision: (projectId: number, summary: string | null) =>
    patched<Revision | null>("close_revision", { projectId, summary }),
  diff: (projectId: number, revFrom: number, revTo: number) =>
    invoke<DiffView>("diff", { projectId, revFrom, revTo }),

  listNotes: (projectId: number | null, statuses: NoteStatusValue[], includeUnassigned: boolean) =>
    invoke<Note[]>("list_notes", { projectId, statuses, includeUnassigned }),
  getNote: (noteId: number) => invoke<Note | null>("get_note", { noteId }),
  createNote: (name: string, projectId: number | null, body = "", noteDate: string | null = null) =>
    invoke<Note>("create_note", { name, projectId, body, noteDate }),
  saveNote: (noteId: number, input: NoteInput) => invoke<Note>("save_note", { noteId, input }),
  setNoteStatus: (noteId: number, status: NoteStatusValue) => invoke<void>("set_note_status", { noteId, status }),
  deleteNote: (noteId: number) => invoke<void>("delete_note", { noteId }),
  noteLinks: (noteId: number) => invoke<string[]>("note_links", { noteId }),
  createItemFromNote: (noteId: number, projectId: number, data: ItemData) =>
    invoke<ItemView>("create_item_from_note", { noteId, projectId, data }),

  search: (text: string, projectId: number | null) => invoke<SearchHit[]>("search", { text, projectId }),
  renderMarkdown: (text: string) => invoke<string>("render_markdown", { text }),
  highlightCss: () => invoke<{ light: string; dark: string }>("highlight_css"),

  exportHtml: (args: {
    projectCode: string;
    rev: number | null;
    changes: boolean;
    compareTo: number | null;
    keys: [number, number][] | null;
    markInProgress: boolean;
    controlDate: boolean;
  }) => patched<ExportOutcome>("export_html", args),
  exportClaude: (args: {
    projectCode: string;
    since: string | null;
    allNotes: boolean;
    includeUnassigned: boolean;
    noteIds: number[] | null;
    /** Only the items of this group, in its order (GIANO-18.3). */
    groupId?: number | null;
  }) => patched<ExportOutcome>("export_claude", { groupId: null, ...args }),

  getSettings: () => invoke<SettingsView>("get_settings"),
  setExportDir: (value: string | null) => invoke<void>("set_export_dir", { value }),
  setClaudePrompt: (value: string | null) => invoke<void>("set_claude_prompt", { value }),
  tursoConnect: (url: string, token: string) => invoke<TursoConnected>("turso_connect", { url, token }),
  tursoDisconnect: () => invoke<AppStatus>("turso_disconnect"),
  tursoPushLocal: () => invoke<string>("turso_push_local"),
  createDemo: () => invoke<string[]>("create_demo"),

  setLocalSetting: (key: "editor" | "claude_path", value: string | null) =>
    invoke<void>("set_local_setting", { key, value }),

  repoInfo: (projectId: number) => invoke<RepoInfo>("repo_info", { projectId }),
  linkRepo: (projectId: number, path: string) => invoke<RepoInfo>("link_repo", { projectId, path }),
  unlinkRepo: (projectId: number) => invoke<void>("unlink_repo", { projectId }),
  listRepoChecks: (projectId: number) => invoke<RepoCheck[]>("list_repo_checks", { projectId }),
  /** Pull (optional) + Claude; emits `repo_check` events. Minutes. */
  runRepoCheck: (projectId: number, pull: boolean) => invoke<CheckOutcome>("run_repo_check", { projectId, pull }),
  cancelRepoCheck: () => invoke<void>("cancel_repo_check"),
  /** "Sugerir grupos" (GIANO-18.4): Claude proposes groups; nothing is created. */
  suggestGroups: (projectId: number) => invoke<GroupSuggestions>("suggest_groups", { projectId }),
  cancelSuggestGroups: () => invoke<void>("cancel_suggest_groups"),
  repoFilesExist: (projectId: number, paths: string[]) => invoke<string[]>("repo_files_exist", { projectId, paths }),
  openRepoFile: (projectId: number, path: string, line: number | null) =>
    invoke<void>("open_repo_file", { projectId, path, line }),

  listChats: (projectId: number) => invoke<ProjectChat[]>("list_chats", { projectId }),
  chatHistory: (chatId: number) => invoke<ChatHistory>("chat_history", { chatId }),
  /** Without `chatId`: a new chat in the project's repository, named `title` (else after the
   * message). Answers arrive as `chat` events. */
  /** `title` / `groupId`: of a new chat (a chat that develops a group is linked to it).
   * `citedGroups`: groups cited with `@G1` (their items go along, GIANO-18.4). */
  chatSend: (
    projectId: number,
    chatId: number | null,
    text: string,
    cited: number[],
    mode: ChatMode,
    title: string | null = null,
    groupId: number | null = null,
    citedGroups: number[] = [],
    model: string | null = null,
  ) => invoke<ProjectChat>("chat_send", { projectId, chatId, text, cited, mode, title, groupId, citedGroups, model }),
  /** The model of a chat (GIANO-29): kept with it and, if its process runs, changed at once. */
  chatSetModel: (chatId: number, model: string | null) => invoke<ProjectChat>("chat_set_model", { chatId, model }),
  /** Returns the new permission mode when the answer changed it. */
  /** Answer a permission request; Claude's questions (GIANO-28): `"answers"` with one answer
   * per question, or `"deny"` to dismiss them. */
  chatPermission: (chatId: number, requestId: string, decision: "allow" | "always" | "deny" | "answers", answers: string[] | null = null) =>
    invoke<ChatMode | null>("chat_permission", { chatId, requestId, decision, answers }),
  chatInterrupt: (chatId: number) => invoke<void>("chat_interrupt", { chatId }),
  chatSetMode: (chatId: number, mode: ChatMode) => invoke<void>("chat_set_mode", { chatId, mode }),
  /** The chat left the screen: its Claude Code process ends (after the answer, if busy). */
  chatRelease: (chatId: number) => invoke<void>("chat_release", { chatId }),
  /** The end of a background task's output file (null: the file is gone). */
  chatTaskOutput: (path: string) => invoke<string | null>("chat_task_output", { path }),
  renameChat: (chatId: number, title: string) => invoke<ProjectChat>("rename_chat", { chatId, title }),
  unlinkChat: (chatId: number) => invoke<void>("unlink_chat", { chatId }),
  /** Archive/unarchive chats (only the Giano's sidebar; the session is not touched). */
  archiveChats: (chatIds: number[], archived: boolean) => invoke<ProjectChat[]>("archive_chats", { chatIds, archived }),
  chatSessions: (projectId: number, allFolders: boolean) =>
    invoke<SessionChoice[]>("chat_sessions", { projectId, allFolders }),
  linkChats: (projectId: number, sessionIds: string[]) =>
    invoke<ProjectChat[]>("link_chats", { projectId, sessionIds }),

  /** After an update: the project and chat to open (given once). */
  startupInfo: () => invoke<Startup | null>("startup_info"),
  gianoUpdateInfo: (projectId: number) => invoke<GianoUpdateInfo>("giano_update_info", { projectId }),
  /** Minutes; emits `giano_build` events with the output lines. */
  buildGiano: (projectId: number) => invoke<BuildInfo>("build_giano", { projectId }),
  cancelGianoBuild: () => invoke<void>("cancel_giano_build"),
  /** New version (GIANO-19): commit + tag vX.Y.Z + push; the workflow makes the release. */
  releaseInfo: () => invoke<ReleaseInfo>("release_info"),
  releasePlan: () => invoke<ReleasePlan>("release_plan"),
  releasePull: () => invoke<ReleasePlan>("release_pull"),
  releaseCreate: (version: string) => invoke<ReleaseResult>("release_create", { version }),
  /** Installs the build of the repository, closes this app and opens the new one. */
  restartGiano: (projectId: number, chatId: number | null, mode: ChatMode | null, message: string | null) =>
    invoke<void>("restart_giano", { projectId, chatId, mode, message }),

  openPath: (path: string) => invoke<void>("open_path", { path }),
  openUrl: (url: string) => invoke<void>("open_url", { url }),
  revealPath: (path: string) => invoke<void>("reveal_path", { path }),
};
