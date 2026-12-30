# CLAUDE.md

Giano: TUI (Textual) to manage improvement lists per project, versioned by revisions.
The database is a local SQLite file or a Turso (libSQL) database shared by several computers.
The full product spec is in `SPEC.md`.

## Product direction (READ FIRST)

- **The Textual TUI is FROZEN** (`src/giano/tui/`, `giano.tcss`): no new features, no UI
  changes, no refactors. Only touch it if a change elsewhere breaks it (keep it running).
- **New features and UI work go to the desktop app** (`desktop/`, Tauri + Rust + Svelte).
- **The CLI stays maintained** (`src/giano/cli.py`, `giano item ...` / `giano itens`, and the
  `services/` + `db/` it uses): Claude's user-level `giano` skill drives it to file items
  automatically. Keep its commands and output stable; extend it when a desktop feature
  needs to be reachable from automation.
- Both stacks share the database AND the migrations: one `.sql` file per migration in
  `src/giano/migrations/`, read by Python and embedded in the desktop app by
  `giano-core/build.rs` (see "Schema changes" under Conventions).

## Commands

```bash
uv sync                          # install deps (incl. dev group: pytest)
uv run giano                     # run the TUI (uses GIANO_DB or the user data dir)
GIANO_DB=/tmp/x.db uv run giano demo   # sample data in a throwaway DB
uv run python -m pytest          # all tests (use `python -m pytest`: some Windows
                                 # machines block the pytest.exe shim)
uv run python -m pytest tests/test_revisions.py -k delete
```

Python is pinned to 3.12 by `.python-version`: `textual[syntax]` needs `tree-sitter`
wheels, which don't exist yet for the newest Python on Windows (uv would try to compile
them and fail without MSVC).

## Layout

```
src/giano/
  domain.py          enums (pt-BR labels), dataclasses, ItemData normalization, compare_items
  config.py          DB target resolution (--db/GIANO_DB > GIANO_TURSO_* env > config.json >
                     local file), per-computer config.json (Turso URL/token, export_dir)
  db/                ONLY place with SQL
    connection.py    Database: autocommit conn + transaction() (BEGIN IMMEDIATE, nestable);
                     a libsql:// URL uses remote.py instead of sqlite3
    remote.py        RemoteConnection: libsql driver behind the sqlite3 surface (Row with
                     row["col"], :name -> ?N params, errors -> sqlite3.IntegrityError/OperationalError)
    transfer.py      copy all rows into an empty DB (`giano turso enviar`)
    migrations.py    runner: reads src/giano/migrations/NNNN_*.sql, schema_version (version, name)
    projects.py items.py notes.py settings.py search.py prs.py groups.py
                     repositories (plain functions)
  services/          business rules; the UI and CLI only call these
    __init__.py      Giano facade (projects, items, notes, settings, search, exports)
    items.py         revision rules: create/update/delete, list at revision, diff
    groups.py        groups of items (GIANO-18; not versioned)
    notes.py projects.py settings.py search.py
    exports.py       HTML export (Jinja2 template); the Claude Markdown export was removed (GIANO-30)
    markdown.py      markdown-it-py + Pygments rendering, heading demotion
    formatting.py    Markdown previews/diffs for TUI and CLI
    demo.py          `giano demo` data
  templates/export.html.j2   self-contained HTML (inline CSS + Pygments CSS)
  tui/               Textual screens; app.py (GianoApp), main_screen.py, item_editor.py,
                     notes.py (NoteEditor autosave, QuickNoteScreen), revisions.py,
                     search.py, projects.py, dialogs.py, widgets.py, giano.tcss
  release.py         versions/new release (GIANO-19), stdlib only
  cli.py             Typer app (entry point `giano`); no subcommand = TUI; `giano item ...`
                     / `giano itens` = non-interactive item commands (incl. `item adendo`) (used by a user-level
                     `giano` skill in ~/.claude/skills so Claude can file items from any folder)
tests/               pytest; test_tui.py drives the app with Textual's pilot. The `g` fixture
                     runs every test twice: sqlite3 and the libsql driver on a local file
                     (same adapter as Turso, no network). Config is isolated per test.
```

## Desktop app (`desktop/`, Tauri 2 + Rust + Svelte 5)

A separate Windows app; the Python TUI/CLI above keeps working unchanged. It shares the SAME
database and `config.json` (same paths as `platformdirs`), so both can run side by side.

```
desktop/
  crates/giano-core/   Rust port of domain.py + db/ + services/ (rusqlite bundled for local
                       files, a small Hrana-over-HTTP client in db/remote.rs for Turso,
                       pulldown-cmark + syntect for Markdown, minijinja for export.html.j2).
                       Desktop-only: services/repo.rs (project repository + "Atualizar e
                       verificar"), git.rs, claude_cli.rs (`claude -p`, read-only tools),
                       claude_session.rs (chat: `claude` in stream-json mode, permission
                       requests, reading the session .jsonl), services/chats.rs,
                       process.rs (PATH lookup, no console window, cancel/timeout)
    tests/             port of the pytest service tests (`cargo test -p giano-core`)
  src-tauri/           Tauri app: commands.rs = thin async commands over giano-core
                       (spawn_blocking, errors as {kind, message}, `progress` events).
                       lib.rs `Db` (GIANO-15.2): one writer `Giano` + 3 readers
                       (`Giano::open_reader`: no migrations, `query_only` on a local file);
                       `run` = writer (anything that may write), `read` = a free reader
                       (commands that never write), so reads never wait for a write;
                       `AppState.db` is an `RwLock<Option<Arc<Db>>>` swapped on reconnect.
                       Write commands return `Patched<T>` = `{value, patch: ProjectPatch}`
                       (GIANO-15.3: changed/removed items, latest revision, PRs touched);
                       `api.ts` `patched()` hands the patch to `store.applyPatch`, which
                       updates the loaded list in place (no `loadProject` after a write)
  src/                 Svelte 5 (runes) + Tailwind 4: lib/state.svelte.ts (global store),
                       lib/api.ts (typed invoke), views/ (one file per screen/dialog)
```

- Commands (in `desktop/`): `npm run tauri dev`, `npm run tauri build`,
  `cargo test -p giano-core`, `npm run check`.
- `tauri.conf.json` sets `dragDropEnabled: false` on the window: with Tauri's file drop on
  (the default), WebView2 on Windows never delivers HTML5 `dragover`/`drop` to the page, so
  in-app drag and drop (reordering a group's items) silently does nothing. The app takes no
  file drops; turning it back on needs another way to reorder.
- Same rules as the Python core. There is no SQL in `db/migrations.rs`: `build.rs` embeds
  the `src/giano/migrations/*.sql` files (`MIGRATIONS`), so a new file needs no Rust change.
- Rust SQL uses positional `?` / `?N` params (`params![...]`); `Database::transaction`
  takes a closure (nestable); `Database::session` keeps one Turso stream.
- The UI never formats domain labels itself: `meta` gives the enum labels; Markdown is
  rendered by the `render_markdown` command (same renderer as the HTML export).
- Repository of a project (desktop only, SPEC "Repositório do projeto"): the local folder is
  per computer (`config.json` key `repo.<SIGLA>`), `projects.repo_remote` is shared; each check
  is a `repo_checks` row (V6). A check NEVER changes items: `run_repo_check` reads the plan,
  runs pull + Claude WITHOUT holding the database, then stores the result; status changes
  from the check dialog go into the project's open revision (`set_status_many` with
  `repo_check`: event source `repo_check`).
- Chat of a project (desktop only, SPEC "Chat do Claude por projeto"): `project_chats` (V7)
  stores only the link (session id, computer, cwd); the conversation is Claude Code's own
  session file, read by `claude_session::load_transcript`. The Tauri side keeps one
  `Session` (Claude Code process) per open chat in `AppState.chats`, emits `chat` /
  `chat_exit` events and kills them on exit. Archived chats (GIANO-21, V13
  `project_chats.archived_at`): only the sidebar (`ChatService::set_archived`, one `UPDATE`;
  `touch` = a message sent unarchives); the session is not touched. The sidebar width
  (GIANO-20) is `lib/components/ResizeHandle.svelte` (reusable, saved in `localStorage`). Linking existing sessions:
  `claude_session::list_sessions/find_session` read only the head and tail of each `.jsonl`
  (no DB held), `ChatService::choices/link` add the DB side. Cited items: `chat_send` takes
  item ids, `ChatService::cited` gives their Markdown, `claude_session::with_cited` appends
  a `<giano-itens>` block and `split_cited` turns it back into chips (`ChatEntry::User.cited`).
  Folders/files as reference (GIANO-35): `chat_send`'s `paths` (checked by `CitedPath::of`)
  -> `with_cited_all` writes `<caminho tipo="pasta|arquivo">` lines in the same block,
  `split_cited_all` reads them back (`ChatEntry::User.paths`); only the path goes, Claude reads
  it (asking permission outside the project folder). "Desenvolver em novo
  chat" (GIANO-3): `actions.developInChat` checks the repo and sets `store.chatDevelop`;
  `ChatView` sends the prompt of `lib/develop.ts` (new branch first) with the item cited and
  `chat_send`'s optional `title` (the new chat's name). The stream-json protocol lives only in
  `claude_session.rs`. Claude's questions (GIANO-28): `AskUserQuestion` comes as a
  `can_use_tool` request (`PermissionRequest.questions`), answered with
  `Decision::Answers` (`updatedInput` = input + `answers` map, Claude Code's format) or
  dismissed (`Decision::Deny`, `DISMISSED`); the call is a `ChatEntry::Question` (answers
  from `toolUseResult`/`tool_use_result`, else the result text: `answers_of`);
  `lib/components/QuestionCard.svelte` asks. Model of a chat (GIANO-29, V15
  `project_chats.model`): `ChatService::set_model` / `valid_model`, `StartOptions.model`
  (`--model`), `Session::set_model` (control `set_model`, refused while answering), command
  `chat_set_model`; the `initialize` answer gives `ChatEvent::Models`, a `set_model` answer
  `ChatEvent::Model`; `model_change` adds a "Modelo: X" `Note` when the answers' model
  changes (live and in transcripts). Claude changes items through the Giano MCP server (`mcp.rs`: the
  desktop exe with `--mcp --project <id> --chat <id>`, `src-tauri/src/lib.rs::run_mcp`;
  scoped to the chat's project; passed with `--mcp-config` plus the app's DB in the env,
  `commands.rs::giano_tools`). Its changes go into the project's open revision like any
  other (`Giano::set_source("chat")`: event source `chat`); results carry `revisao` (the
  `revisao_do_chat`/`chat_revision` path is legacy, always false/None). The `giano` CLI
  stays allowed too. Running chats (GIANO-34, `lib/components/RunningChats.svelte`, bottom
  left of the window): the `chat`/`chat_exit` events carry `project_id`; `store.chatRuns`
  (running / waiting = a question or permission pending / done = answer ended and not seen,
  `store.seeChat` from `ChatView`) for the current project; a click = `store.openChat`.
- Updating the Giano from its own code (desktop only, SPEC "Atualizar o Giano", GIANO-6):
  `self_update.rs` (build with `npm run tauri build -- --no-bundle`, rename-then-copy swap of
  the running exe, detached relaunch with `--aguardar-pid/--projeto/--chat/--modo/--mensagem
  --atualizado`, `Startup`; `install_cli` reinstalls the `giano` CLI with `uv tool install
  <repo> --python 3.12 --reinstall` when uv tool installed it, never blocking: the result
  goes as `--cli-atualizada` / `--erro-cli <msg>` to the new process, GIANO-27); `src-tauri/build.rs` sets `GIANO_COMMIT`/`GIANO_BUILT_AT`
  (`build_info()`, `giano-desktop --versao`). In the Giano's own repository the MCP server adds
  `preparar_build_giano`/`reiniciar_giano`; the latter's `reinicio_giano` result becomes
  `ChatEvent::Result.restart` and the chat offers the restart when the answer ends.
- New versions (GIANO-19): the GitHub release (`.github/workflows/release.yml`) runs only on
  a pushed `vX.Y.Z` tag, which must match the version of every file listed in `VERSION_FILES`
  (`src/giano/release.py`, stdlib only, run by the workflow as `release.py conferir`; and
  `giano-core/src/release.rs`, same rules and list: keep both in sync). Desktop
  Configurações → Versão (`views/ReleaseDialog.svelte`, commands `release_plan/to_main/create/ci`,
  repo = the first project whose folder is the Giano's code) and CLI `giano versao nova`:
  write the version, commit "Versão X.Y.Z", annotated tag, `git push --atomic origin main
  vX.Y.Z`; refused on another branch, dirty tree, out of sync with `origin/main` or existing
  tag; a failed push resets the local commit and deletes the tag. Back to main (GIANO-33):
  `release::to_main` / `release.to_main` (clean tree only: checkout main + pull, then the plan
  again; `ReleasePlan.can_go_to_main`; CLI `--voltar-main`). CI (GIANO-31, desktop only):
  `release::ci_run` (`gh run list --workflow release.yml --commit <sha>`, failed steps + log
  tail, no DB) polled by `actions.watchRelease` (`store.releaseWatch`, survives the dialog);
  success offers `store.buildGiano` (the build is what changes the running version), failure
  offers `fixReleaseInChat` (`store.chatDevelop` with `prompt`/`title`, `develop.ts`
  `releaseFixPrompt`).
- Timeline of an item (GIANO-12, `views/ItemTimeline.svelte`, loaded only while expanded):
  `ItemService::timeline` = `domain::item_timeline` over the item's versions
  (`compare_items` between consecutive ones), `db/items::item_revisions` and its PRs (by link
  date, no revision); three queries. The control date has no change date and stays out.
- Commands panel of the chat (GIANO-8, `views/ChatCommands.svelte`): built from the tool
  entries. Background tasks: `ChatEntry::Tool.task` (`BackgroundTask`), live from
  `ChatEvent::ToolResult.task` / `ChatEvent::Task` (`system/task_started|task_notification`),
  in transcripts from `<task-notification>` messages; `Session` keeps the process while tasks
  run (`release`), and `Init` marks the turn Claude Code starts by itself after a notice.
  Output: `claude_session::task_output` (command `chat_task_output`, only `tasks\*.output`).

## Revision model (core invariant)

- `items` = stable identity (project_id, number, source_note_id, created_at). Never deleted;
  the only UPDATE is `items.control_date` (the user's control date, NOT versioned: no
  revision, same at every revision; set to today by the HTML export with `control_date`,
  or by `ItemService.set_control_date` / `giano item controle`).
- `item_versions` = content with `rev_start`/`rev_end` (NULL = current). Append-only:
  the only UPDATE allowed is closing a version (`rev_end = N+1`).
- List at revision N: `rev_start <= N AND (rev_end IS NULL OR rev_end > N)`.
- Revisions are milestones (GIANO-23): every change goes into the project's OPEN revision
  (`is_open = 1`, always the latest; created empty by `_target` when there is none), inside
  one `db.transaction()`. Delete only closes the current version. It closes only on:
  the turn of the day (`_target` / `roll_day` / desktop `load_project` via `day_turned`:
  `db/items.roll_open_revision` = ONE `UPDATE ... RETURNING`; with changes it closes as
  "Alterações de DD/MM/AAAA" dated at the last change, empty it only resets `created_at`),
  an export (`close_for(project, "Exportação HTML")`: closes if it has
  changes, drops it if empty, returns the latest closed number), `close_revision` (manual,
  CLI `giano revisao fechar`) and a new version ("Versão X.Y.Z" in the released repo's
  project). `giano revisao abrir` = `open_revision`: returns the open one.
- A revision holds N changes (`revision_changes`: one line per item, its net change;
  `revisions.item_id` is legacy, no longer written). `ItemService.batch()` only shares one
  transaction + target cache for bulk ops. In a collecting revision an item changed again has its version from THAT
  revision deleted and rewritten (the only DELETE on `item_versions`, since that revision is
  not finished); going back to the previous content reopens the old version and drops the
  change line. Closing an empty revision deletes it.
- Saving with no real change (after `ItemData.normalized()`) must NOT change anything.
- Item events (`item_events`, V14): every change writes events (created/status/archived/
  restored/edited, `from_status`/`to_status`, `source` manual/chat/pr/export/auto_archive/
  repo_check/cli, `revision`), kept even when the version is rewritten or dropped; "edited"
  once per item and revision (`db/items.insert_events`, one statement). The source is
  `ItemService.source` + `acting(source)` (Python) / `Giano::set_source` + `acting` (Rust);
  the CLI sets `cli`. The timeline uses them (`domain::item_timeline`), versions only for
  revisions without events (old history).
- Tags link to versions (`item_version_tags`), not to items.
- Archiving = a new version with `archived = 1` (`ItemData.archived`), via
  `ItemService.archive/unarchive`; `update()` refuses archived items and never changes the
  flag. `list_items(archived=False)` is the normal list; the HTML export never
  includes archived items (HTML diff uses `include_archived=False`).
- Addenda: an addendum is an `items` row with the original's `number` and `addendum > 0`
  (code `MERC-33.1`; `addendum = 0` is a normal item; `ItemView.key = (number, addendum)`).
  It has its own versions/status/archive and is created by `ItemService.create_addendum`
  (an addendum of an addendum attaches to the original). Deleting an item that has addenda
  is refused. Item selections (HTML export, `--itens 1,3-5,33.1`) use keys, see
  `domain.parse_item_keys` and `exports.selection_keys`.
- Pull requests (`item_prs`, V8) are not versioned either (like `control_date`): linking
  is no revision, but `ItemService.link_pr` moves the items still before "Desenvolvido"
  (`developed`: done, waiting in a PR, NOT closed) to it in one batch. CLI `giano item pr`.
  Their GitHub status (V9 `state/merged_at/checked_at`, GIANO-7) is read only by the desktop
  app (`github.rs`: `gh pr view`, run WITHOUT holding the DB by `commands::check_prs`;
  `ItemService::prs_to_check/store_pr_statuses`), not versioned, and never changes an item.
  `domain.pr_summary` (Python and Rust, same rules) gives the list's indicator/filter label.
- Groups of items (GIANO-18, V11 `item_groups` + `group_items`) are not versioned either: no
  revision, the same at every revision. `group_items.item_id` is the primary key (one item,
  one group; `position` = order, `added_at` = the timeline's "Entrou no grupo"). A group's
  `difficulty`/`priority` NULL = automatic; progress/status are derived from its items by
  `domain.group_summary` (Python and Rust, same rules; the desktop recomputes it in
  `lib/groups.ts` from the loaded list, so an item's change needs no query). Services:
  `GroupService` (`g.groups`), `add` refuses an item in another group unless `move`. The
  desktop loads the groups with the project (`ProjectView.groups`, one query) and group
  commands patch them (`ProjectPatch.groups/removed_groups`). CLI `giano grupo ...`; MCP
  `listar_grupos/ver_grupo/criar_grupo/editar_grupo/reordenar_grupo/arquivar_grupo/
  restaurar_grupo/excluir_grupo/adicionar_ao_grupo/remover_do_grupo` + `desvincular_pr`
  (GIANO-22): no revision; `mcp::RELOADS` adds `"recarregar": true` to their results, which
  `claude_session` turns into `used_giano` (the app reloads the project after the answer). Views: `GroupView.svelte`
  (`store.view = "group"`, `store.groupId`), `AddToGroupDialog.svelte`; the row cells are
  shared by the list and the group (`lib/components/ItemCells.svelte`).
- Groups in lists, search, export, archive (GIANO-18.3): `item_groups.archived` (V11) via
  `GroupService.set_archived` (no revision; an archived group takes no items). Automatic:
  `ItemService.auto_archive_all` (Python and Rust; `auto_archive` = its `.items`) also runs
  `db/groups.archive_done` (ONE `UPDATE ... RETURNING`) for the groups of the items it just
  archived: all their items archived, at least one done; `ProjectView.auto_archived_groups`.
  Search: `db/groups.items_by_group_name` (one query) + `domain.group_search_snippet` (same
  rules in both) after the FTS hits.
  HTML by group = `Exporter.group_keys` (CLI `--grupo`). Desktop: `ItemsView` filter
  `filters.group` and `filters.byGroup` (sections, `ordered` = rows on screen); archived
  groups are left out of the list's bar/filter/sections, not out of `store.groupOf`.
- Group PRs and chats (GIANO-18.2, V12 `group_prs` + `project_chats.group_id`): a group PR is
  shown by every item of the group as its own. `db/prs` reads own + group PRs in one UNION
  (through `group_items`; `ItemPr.group_id/group_code` mark the group ones; a URL linked to
  both shows once, as own), so `prs_by_item`, `pr_summary`, the timeline and `prs_to_check`
  need no change of rules. `ItemService.link_group_pr` = `link_pr` for the group's
  non-archived items (one batch); `unlink_pr` refuses a group PR. Desktop: `load_project`
  reads both maps in ONE query (`prs_with_groups` -> `ProjectView.prs/group_prs`); group
  membership commands patch the touched items' PRs (`with_prs`), group PR commands also
  `ProjectPatch.group_prs`. "Desenvolver grupo": `actions.developGroupInChat` ->
  `store.chatDevelop.groupId` -> `ChatView` sends `lib/develop.ts` `developGroupPrompt` with
  `chat_send`'s `group_id`. CLI `giano grupo pr`; MCP `vincular_pr` with `grupo`. A merged
  group PR (GIANO-32): `GroupView` offers "Concluir N itens" = `actions.concludeItemsOfPr`
  (`itemsToConcludeByPr`: items showing that URL, not archived/done/discarded) ->
  `setStatus(..., "done")` (one `set_status_many` batch, open revision; only on a click).
- Groups in the chat and suggested (GIANO-18.4, desktop only): `@G1` in the chat cites a
  group: `chat_send`'s `cited_groups` -> `ChatService::cited_with_groups` (its items not
  archived, in order, after the loose ones) -> `claude_session::with_cited_groups` writes a
  `<grupo codigo=.. itens=..>name</grupo>` line in the `<giano-itens>` block and
  `split_cited_groups` reads it back (`ChatEntry::User.groups`, `CitedGroup`). "Sugerir
  grupos": `services/group_suggest.rs` (`GroupService::suggest_plan` reads the open items
  outside groups -> `suggest` runs `claude_cli::run` WITHOUT the DB -> `interpret` checks the
  codes), command `suggest_groups`/`cancel_suggest_groups`, `views/SuggestGroupsDialog.svelte`
  (accepting = `createGroupWith`; nothing is created by the command).
- Automatic archiving (GIANO-4, V10 `projects.auto_archive_days`, NULL = off; options in
  `domain.AUTO_ARCHIVE_OPTIONS`): `ItemService.auto_archive(project)` (Python and Rust) finds
  the due items with ONE query (`db/items.done_before`: done since the `rev_end` of the last
  version not done or archived) and archives them in one batch. The desktop runs it in
  `commands::load_project` for the current list (`ProjectView.auto_archived` -> toast); CLI
  `giano projeto arquivamento`.
- Notes are not versioned. `item_fts` (rowid = version id) is written by the repository;
  `note_fts` is maintained by triggers. Search joins `rev_end IS NULL`.

## Conventions

- Code/identifiers in English; all user-facing text in Portuguese (pt-BR).
- Enum values stored in English (`in_progress`); `.label` gives the Portuguese text.
- User-facing errors: raise `domain.ValidationError` with a pt-BR message.
- UI never imports `giano.db`; go through `app.giano` (the `Giano` facade).
- DataTable cells with user text must use `widgets.plain()` (strings are parsed as markup).
- F5 (`GianoApp.action_refresh_data`) calls `refresh_data() -> str | None` on every screen
  in the stack that defines it; new screens that show DB data should implement it. Editors
  never drop unsaved input (item editor confirms before overwriting an external change).
- Services take a `clock` callable so tests are deterministic (`tests/conftest.py::FakeClock`).
- SQL must work on both drivers: stick to the `Database` methods (execute/query/query_one/
  transaction); don't use sqlite3-only APIs (row_factory, create_function, backup...).
  On Turso every statement is a network round trip (~70-200 ms): prefer one query to N+1,
  and reuse what a screen already loaded (MainScreen previews from `all_items`, so moving
  the cursor does no query). Writes (GIANO-15.1): `ItemService.save_many` / `_save_many`
  changes N items with a FIXED number of statements (one read for all, multi-row
  `INSERT ... RETURNING`, tags linked by name, revisions referred to by `(project_id, number)`,
  the returned views built in memory, never read back). In Rust, statements whose result is
  not read use `Database::execute_deferred`: inside a transaction they wait and go with the
  next statement as one Hrana `batch` (each step conditioned on the previous one), and the
  `BEGIN` and the `COMMIT` + `close` ride along. `Database::round_trips()` (Rust) and
  `Database.statements` (Python) count them; `tests/round_trips.rs` and
  `tests/test_round_trips.py` pin the numbers. Network/auth failures raise `DatabaseUnavailable`, a
  `ValidationError`: the UI shows it like any refused operation.
- `settings` in the DB are shared by every computer; per-computer values (export_dir with
  Turso) go to `config.json` (`config.load_config/save_config`).
- Schema changes: `uv run giano migracao nova "descricao"` creates the next
  `src/giano/migrations/NNNN_descricao.sql` (4-digit version, no gaps, lowercase
  `[a-z0-9_]` description); write the SQL there and add a test. Never edit or rename a
  released file. The single folder is the source for Python (`migrations.MIGRATIONS`,
  `script(n)`) and Rust (`build.rs` -> `MIGRATIONS`, `script(n)`); tests check both see the
  same list. `schema_version` keeps `version` (compatible with old DBs) plus `name` (the
  file; added and back-filled the first time an old DB migrates). Migrations run with
  foreign keys off and are checked with `PRAGMA foreign_key_check` before commit, so a
  script may rebuild a table (0003 rebuilt `items`). No `down`: the model is append-only.
