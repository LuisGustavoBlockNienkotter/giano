// Mirrors of what the Rust commands return (giano-core serialization).

export type ItemTypeValue = "improvement" | "discussion" | "adjustment";
export type PriorityValue = "critical" | "high" | "medium" | "low";
export type StatusValue = "open" | "analysis" | "approved" | "in_progress" | "developed" | "done" | "discarded";
export type NoteStatusValue = "pending" | "processed" | "archived";

export interface ItemData {
  title: string;
  type: ItemTypeValue;
  priority: PriorityValue;
  difficulty: number;
  status: StatusValue;
  tags: string[];
  body: string;
  archived: boolean;
}

export interface ItemView {
  item_id: number;
  project_id: number;
  project_code: string;
  number: number;
  addendum: number;
  version_id: number;
  rev_start: number;
  rev_end: number | null;
  source_note_id: number | null;
  /** When the item (or addendum) was created, ISO date/time. */
  created_at: string;
  /** The user's control date (`YYYY-MM-DD`), not versioned: the same at every revision. */
  control_date: string | null;
  data: ItemData;
  code: string;
  key: [number, number];
  is_addendum: boolean;
  parent_code: string | null;
}

export interface Project {
  id: number;
  code: string;
  name: string;
  description: string;
  active: boolean;
  created_at: string;
  /** git remote of the project's repository (shared; "" = none). */
  repo_remote: string;
  /** Days a done item stays in the list before it is archived automatically; null = off. */
  auto_archive_days: number | null;
}

/** The net change of one item in a revision. */
export interface RevisionChange {
  item_id: number;
  summary: string;
}

/** One revision may change several items (a block of changes). */
export interface Revision {
  project_id: number;
  number: number;
  created_at: string;
  summary: string;
  /** The latest revision, still collecting every change until it is closed. */
  is_open: boolean;
  changes: RevisionChange[];
  /** The summary to show (an open revision may not have one yet). */
  title: string;
}

export interface ProjectView {
  project: Project;
  latest_rev: number;
  rev: number;
  revision: Revision | null;
  items: ItemView[];
  /** Pull requests by item id (not versioned). */
  prs: Record<number, ItemPr[]>;
  /** Their summary by item id (indicator and "PR mergeado" filter). */
  pr_summary: Record<number, PrSummary>;
  /** Codes of the items this load archived automatically (GIANO-4). */
  auto_archived: string[];
  /** The groups archived with them (GIANO-18.3), `G1 · nome`. */
  auto_archived_groups: string[];
  /** The groups of the project with their members (GIANO-18; not versioned). */
  groups: ItemGroup[];
  /** The PRs linked to each group, by group id (GIANO-18.2); its items show them in `prs` too. */
  group_prs: Record<number, ItemPr[]>;
}

/** A color of the fixed palette of the groups (`meta.group_colors`). */
export type GroupColor = "blue" | "emerald" | "orange" | "violet" | "pink" | "cyan" | "amber" | "red" | "lime" | "indigo";
export type GroupStatusValue = "open" | "in_progress" | "developed" | "done";

/** An item in a group: its order there and when it joined (not versioned). */
export interface GroupMember {
  item_id: number;
  position: number;
  added_at: string;
}

/** A group of items (GIANO-18). `difficulty`/`priority` null = automatic (the highest among
 * the items, `groupSummary`). */
export interface ItemGroup {
  id: number;
  project_id: number;
  number: number;
  /** `G3`. */
  code: string;
  name: string;
  color: GroupColor;
  description: string;
  difficulty: number | null;
  priority: PriorityValue | null;
  archived: boolean;
  created_at: string;
  /** In the group's order. */
  members: GroupMember[];
}

/** What the user edits in a group (`update_group`). */
export interface GroupData {
  name: string;
  color: GroupColor;
  description: string;
  difficulty: number | null;
  priority: PriorityValue | null;
}

export interface GroupAddResult {
  group: ItemGroup;
  added: ItemView[];
  /** Items that came from another group. */
  moved: { item_id: number; code: string; from_id: number; from_code: string; from_name: string }[];
  already: ItemView[];
  /** The groups the moved items left, after the move. */
  left: ItemGroup[];
}

/** What a write changed in a project's current list (GIANO-15.3), applied in place by
 * `store.applyPatch` instead of reloading the project. */
export interface ProjectPatch {
  project_id: number;
  /** New views of the items changed or created. */
  items: ItemView[];
  /** Items deleted. */
  removed: number[];
  latest_rev: number;
  revision: Revision | null;
  /** Only after linking/unlinking a PR: the PRs of the items touched (empty = none left). */
  prs: Record<number, ItemPr[]> | null;
  /** Their summary (null = no PR left). */
  pr_summary: Record<number, PrSummary | null> | null;
  /** Only after a change of groups: the groups changed or created, and the ones deleted. */
  groups: ItemGroup[] | null;
  removed_groups: number[];
  /** Only after linking/unlinking a group's PR: the PRs of these groups (empty = none left). */
  group_prs: Record<number, ItemPr[]> | null;
}

/** A write command's result and its patch (null = nothing changed in the list). */
export interface Patched<T> {
  value: T;
  patch: ProjectPatch | null;
}

/** Last status read from GitHub; null = never read (no `gh`, offline, not GitHub). */
export type PrStateValue = "open" | "merged" | "closed";

export interface ItemPr {
  id: number;
  item_id: number;
  url: string;
  created_at: string;
  /** `owner/repo#12` (the URL when it is not a known PR page). */
  label: string;
  state: PrStateValue | null;
  /** "Aberto", "Mergeado", "Fechado sem merge". */
  state_label: string | null;
  merged_at: string | null;
  checked_at: string | null;
  /** A PR of the item's group (GIANO-18.2), shown with its own; `id` is then the group PR's
   * id (key lists by `prKey`). null = linked to the item itself. */
  group_id: number | null;
  /** `G3`, with `group_id`. */
  group_code: string | null;
}

/** What `link_group_pr` did (`already`: the group had the PR, nothing changed). */
export interface GroupPrLinkResult {
  url: string;
  label: string;
  group: ItemGroup;
  already: boolean;
  changed: ItemView[];
}

export interface PrSummary {
  /** merged: none open (a closed one was replaced); partial: "1 de 2"; closed: all closed without merge. */
  kind: "merged" | "partial" | "open" | "closed" | "unknown";
  merged: number;
  total: number;
  label: string;
}

export interface PrCheckOutcome {
  checked: number;
  changed: number;
  warning: string | null;
}

export interface PrLinkResult {
  url: string;
  label: string;
  linked: ItemView[];
  already: ItemView[];
  changed: ItemView[];
}

export interface FieldChange {
  field: string;
  label: string;
  old: string;
  new: string;
  description: string;
}

export interface ItemChange {
  old: ItemView;
  new: ItemView;
  changes: FieldChange[];
}

export interface RevisionDiff {
  project: Project;
  rev_from: number;
  rev_to: number;
  added: ItemView[];
  removed: ItemView[];
  changed: ItemChange[];
}

export interface DiffView {
  diff: RevisionDiff;
  markdown: string;
}

export interface Note {
  id: number;
  note_date: string;
  name: string;
  project_id: number | null;
  body: string;
  status: NoteStatusValue;
  created_at: string;
  updated_at: string;
  project_code: string | null;
}

export interface NoteInput {
  name: string;
  note_date: string;
  project_id: number | null;
  body: string;
  status: NoteStatusValue;
}

export interface SearchHit {
  kind: "item" | "note";
  id: number;
  project_id: number | null;
  label: string;
  title: string;
  status: string;
  archived: boolean;
  snippet: string;
}

export interface ChoiceMeta {
  value: string;
  label: string;
  plural: string | null;
}

export interface Meta {
  item_types: ChoiceMeta[];
  priorities: ChoiceMeta[];
  statuses: ChoiceMeta[];
  note_statuses: ChoiceMeta[];
  /** Automatic archiving deadlines (null = off). */
  auto_archive: { days: number | null; label: string }[];
  /** The fixed palette of the groups, in order. */
  group_colors: ChoiceMeta[];
  group_statuses: ChoiceMeta[];
}

export interface AppStatus {
  open: boolean;
  error: string | null;
  location: string | null;
  remote: boolean;
  turso_configured: boolean;
  turso_url: string | null;
  turso_source: string;
  local_path: string;
  config_path: string;
  version: string;
  /** This build (commit and when it was compiled). */
  build: BuildInfo;
}

export interface UpdateResult {
  item: ItemView | null;
  summary: string | null;
}

export interface ExportOutcome {
  path: string;
  summary: string;
  marked: string[];
  /** Items whose control date the HTML export set to today. */
  control_dated: number;
}

export interface SettingsView {
  export_dir: string;
  /** Per computer: program that opens files of a repository ("" = automatic). */
  editor: string;
  /** Per computer: full path of Claude Code ("" = automatic). */
  claude_path: string;
  claude_found: string | null;
}

export interface TursoConnected {
  status: AppStatus;
  projects: number;
  can_push_local: boolean;
}

export interface ProgressEvent {
  task: string;
  done: number;
  total: number;
}

export interface CmdError {
  kind: "validation" | "unavailable" | "conflict" | "closed" | "internal";
  message: string;
}

export interface GitInfo {
  root: string;
  branch: string;
  head: string;
  remote: string | null;
  upstream: string | null;
  /** Files changed and not committed. */
  dirty: number;
}

/** The repository of a project on this computer. */
export interface RepoInfo {
  project_id: number;
  remote: string;
  web_url: string | null;
  /** Local folder (null = not linked on this computer). */
  path: string | null;
  path_exists: boolean;
  git: GitInfo | null;
  /** Claude Code executable found. */
  claude: string | null;
}

export interface CommitInfo {
  sha: string;
  short: string;
  author: string;
  date: string;
  subject: string;
  body: string;
}

export type TouchRelation = "resolves" | "advances" | "related" | "cited";

export interface TouchedItem {
  item_id: number;
  number: number;
  addendum: number;
  code: string;
  title: string;
  relation: TouchRelation;
  reason: string;
  commits: string[];
  files: string[];
  cited: boolean;
}

export interface CheckResult {
  commits: CommitInfo[];
  truncated: boolean;
  items: TouchedItem[];
  unmatched: string[];
  pull: string | null;
  cost_usd: number | null;
}

/** One "Atualizar e verificar". */
export interface RepoCheck {
  id: number;
  project_id: number;
  from_commit: string | null;
  to_commit: string;
  branch: string;
  commit_count: number;
  summary: string;
  result: CheckResult;
  created_at: string;
}

export interface CheckOutcome {
  /** null = nothing new since the last check. */
  check: RepoCheck | null;
  pull: string | null;
  since: string | null;
}

// -- chats of a project (Claude Code) ------------------------------------------

/** A Claude Code session linked to a project (the conversation stays on `computer`). */
export interface ProjectChat {
  id: number;
  project_id: number;
  session_id: string;
  title: string;
  computer: string;
  cwd: string;
  created_at: string;
  last_activity_at: string;
  /** The session is on this computer (it can be opened and continued here). */
  local: boolean;
  /** The group this chat develops ("Desenvolver grupo", GIANO-18.2). */
  group_id: number | null;
  /** When it was archived (GIANO-21: out of the sidebar's list); null = active. */
  archived_at: string | null;
  /** The model chosen for the chat (GIANO-29); null = Claude Code's default. */
  model: string | null;
}

/** A Claude Code session of this computer offered to be linked to the project. */
export interface SessionChoice {
  session_id: string;
  /** The title Claude Code gave it (or the user's rename), else its first message. */
  title: string;
  first_message: string;
  cwd: string;
  last_activity_at: string;
  /** Code of the project it is already linked to. */
  linked_to: string | null;
  /** Its chat, when already linked. */
  chat_id: number | null;
  /** The linked chat is archived (offered to unarchive). */
  archived: boolean;
}

/** A group cited with `@G1` in a message (GIANO-18.4): its items are among `cited`. */
export interface CitedGroup {
  code: string;
  name: string;
  items: string[];
}

/** A folder or file given as reference in a message (GIANO-35): Claude reads it first. */
export interface CitedPath {
  path: string;
  folder: boolean;
}

/** One group proposed by "Sugerir grupos" (GIANO-18.4). */
export interface GroupSuggestion {
  name: string;
  description: string;
  reason: string;
  item_ids: number[];
}

export interface GroupSuggestions {
  summary: string;
  groups: GroupSuggestion[];
  cost_usd: number | null;
}

/** Permission modes of Claude Code offered in the chat. */
export type ChatMode = "auto" | "default" | "acceptEdits" | "plan";

/** One line of the conversation; consecutive text/tool entries are one answer. */
export type ChatEntry =
  | { kind: "user"; text: string; cited: string[]; groups?: CitedGroup[]; paths?: CitedPath[] }
  | { kind: "text"; text: string }
  | {
      kind: "tool";
      id: string;
      name: string;
      summary: string;
      /** What the call is for, in Claude's words (`description` of a shell command). */
      description: string;
      input: string;
      result: string | null;
      is_error: boolean;
      /** Asked to run in the background (`run_in_background`). */
      background: boolean;
      /** The background task it started (it ends after the result, maybe after the answer). */
      task: BackgroundTask | null;
      /** When it was called / its result came (ms). From the session file; live, the chat
       *  screen stamps them as the events arrive. */
      started_at: number | null;
      ended_at: number | null;
    }
  | { kind: "note"; text: string }
  /** Claude asked the user (AskUserQuestion, GIANO-28): one answer per question once answered;
   *  `dismissed`: the user preferred not to answer. */
  | { kind: "question"; id: string; questions: Question[]; answers: string[] | null; dismissed: boolean };

/** A model Claude Code offers: `value` goes to `--model` ("default" = its default). */
export interface ModelChoice {
  value: string;
  label: string;
  description: string;
}

/** One of Claude's questions (AskUserQuestion). `multi`: several options may be chosen. */
export interface Question {
  question: string;
  header: string;
  options: { label: string; description: string }[];
  multi: boolean;
}

/** A task Claude Code runs in the background (a shell command, an agent). */
export interface BackgroundTask {
  id: string;
  /** "running", Claude Code's end states ("completed", "failed", "killed"...) or "unknown"
   *  (no notice and the process is gone). */
  status: string;
  /** Claude Code's line about it ("Background command "x" completed (exit code 0)"). */
  summary: string;
  /** Its output file (read with `chatTaskOutput`). */
  output_file: string | null;
  duration_ms: number | null;
  ended_at: number | null;
}

export interface PermissionRequest {
  request_id: string;
  tool: string;
  summary: string;
  description: string;
  input: string;
  /** ExitPlanMode: the plan to approve (Markdown). */
  plan: string | null;
  /** AskUserQuestion: the questions to answer (instead of allowing / denying). */
  questions: Question[] | null;
  can_always: boolean;
}

export type ChatEvent =
  | { type: "init"; session_id: string; model: string; permission_mode: string }
  | { type: "delta"; text: string }
  | { type: "entry"; entry: ChatEntry }
  | { type: "tool_result"; id: string; result: string; is_error: boolean; task: BackgroundTask | null; answers: string[] | null }
  /** A background task started or ended (may come after the end of the answer). */
  | { type: "task"; tool_id: string; task: BackgroundTask }
  | { type: "permission"; request: PermissionRequest }
  /** The models Claude Code offers (GIANO-29). */
  | { type: "models"; models: ModelChoice[] }
  /** The model in use changed (resolved id, e.g. "claude-sonnet-5-5"). */
  | { type: "model"; model: string }
  | { type: "mode"; mode: ChatMode }
  | {
      type: "result";
      is_error: boolean;
      message: string | null;
      cost_usd: number | null;
      input_tokens: number;
      output_tokens: number;
      duration_ms: number;
      used_giano: boolean;
      /** Revision the Giano tools opened in this answer (closed by the app). */
      chat_revision: number | null;
      /** Claude built the Giano and asked to restart into the new build (`reiniciar_giano`). */
      restart: RestartRequest | null;
    };

export interface ChatHistory {
  chat: ProjectChat;
  entries: ChatEntry[];
  live: boolean;
  busy: boolean;
  pending: PermissionRequest[];
}

/** Which build an executable of the Giano is. */
export interface BuildInfo {
  version: string;
  /** Short commit, `+` when built with uncommitted changes. */
  commit: string;
  /** Unix seconds. */
  built_at: number;
}

export interface RestartRequest {
  build: BuildInfo;
  /** Sent to the chat when the new app opens. */
  message: string | null;
}

/** How the app was opened (after an update: the project and chat to show). */
export interface Startup {
  project_id: number | null;
  chat_id: number | null;
  mode: ChatMode | null;
  message: string | null;
  updated: boolean;
  /** The `giano` CLI was reinstalled with the update (GIANO-27). */
  cli_updated: boolean;
  /** Why the CLI reinstall failed, with the manual command. */
  cli_error: string | null;
}

export interface GianoUpdateInfo {
  /** The project's repository (on this computer) is the Giano's code. */
  available: boolean;
  running: BuildInfo;
  /** The build in the repository, when newer than the running app. */
  built: BuildInfo | null;
  install_path: string;
  /** The app runs from the build folder: the update installs it in `install_path`. */
  from_build_dir: boolean;
  building: boolean;
}

/** One moment in the life of an item (GIANO-12, `item_timeline`), oldest first. */
export interface TimelineEntry {
  kind: "created" | "changed" | "archived" | "restored" | "deleted" | "pr" | "group";
  /** The revision of the change (null for a pull request: not versioned). */
  revision: number | null;
  revision_title: string;
  revision_open: boolean;
  /** ISO date/time of the revision, or of the PR link. */
  at: string;
  /** The item is archived after this change. */
  archived: boolean;
  events: string[];
  url: string | null;
  /** Who made the change (an item event, GIANO-23): "pelo chat", "pelo PR"... null = by hand. */
  source: string | null;
}

/** Configurações → Versão (GIANO-19): the Giano's repository on this computer. */
export interface ReleaseInfo {
  repo: string | null;
  project: string | null;
}

/** The release workflow run of a version (GIANO-31), from `gh run list/view`. */
export interface CiRun {
  id: number;
  /** queued, in_progress, completed... */
  status: string;
  /** success, failure, cancelled... (completed only). */
  conclusion: string | null;
  url: string;
  /** "job › step" that failed. */
  failed: string[];
  /** End of the failed steps' log. */
  log: string | null;
}

/** State of the repository for a new version (`problems` = what blocks it). */
export interface ReleasePlan {
  repo: string;
  current: string;
  last_tag: string | null;
  commits: CommitInfo[];
  truncated: boolean;
  branch: string;
  dirty: number;
  ahead: number;
  behind: number;
  problems: string[];
  patch: string;
  minor: string;
  major: string;
  web_url: string | null;
  /** Back to main and pull is possible (another branch or behind, clean tree; GIANO-33). */
  can_go_to_main: boolean;
}

export interface ReleaseResult {
  version: string;
  tag: string;
  commit: string;
  /** Full SHA of the commit "Versão X.Y.Z" (finds the workflow run). */
  sha: string;
  release_url: string | null;
  actions_url: string | null;
}
