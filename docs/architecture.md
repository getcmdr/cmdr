# Architecture

The orientation map: what each subsystem is and where it lives. Per-subsystem must-knows (invariants, gotchas,
guardrails) live in each directory's colocated `CLAUDE.md`; each area's full docs (architecture narrative, flows,
decision detail) live in its colocated `DETAILS.md` (see `AGENTS.md` § File structure for the split contract).
Cross-cutting platform constraints that belong to no single subsystem are in the
[Cross-cutting patterns](#cross-cutting-patterns) section below.

## Frontend (Svelte 5 + TypeScript)

All under `apps/desktop/src/lib/`.

- `file-explorer/`: Dual-pane file explorer: pane orchestration, selection, navigation, sorting. State lives in the
  `explorer-state.svelte.ts` module store
- `file-explorer/views/`: Virtual-scrolling file lists (Brief + Full modes), 100k+ files
- `file-explorer/drag/`: Native drag-and-drop (drag-out, drop-in, pane-to-pane, macOS image swizzle)
- `file-explorer/rename/`: Inline rename with validation, conflict resolution, extension change, and arrow-key chaining
  across a run of files
- `file-explorer/selection/`: The pane's selection set (`selection-state.svelte.ts`) and its readers, Space/Shift/Cmd
  selection, range operations
- `file-explorer/navigation/`: Back/forward history, breadcrumb, path utilities
- `file-explorer/network/`: the Servers list's words and row actions (a file listing at `smb://` whose rows Rust builds
  in `crates/cmdr-network/src/servers_listing.rs`: `server-row-words.ts`, `servers-list-actions.ts`), a server's share
  list (a file listing at `smb://<server>`, the pane's side `pane/servers/share-list-pane.svelte.ts`, its sign-in
  `share-list-sign-in.ts`, mounting a share `pane/connect/share-mount.svelte.ts`), SMB's side of the sign-in sheet
  (`smb-sign-in.ts`), the "Connect directly" upgrade, the per-volume reconnect cycle, and the mDNS discovery store
- `security-notices/`: the toast that tells the person Cmdr turned an access attempt away (a web page at the MCP server,
  a refused server reply, an update that isn't genuine), one per source, quiet once closed. See
  `apps/desktop/src/lib/security-notices/CLAUDE.md`
- `state-recovery/`: the toast that says Cmdr couldn't read one of its own state files and started it fresh, naming
  where the old copy went; drains the backend's queue. See `apps/desktop/src/lib/state-recovery/CLAUDE.md`
- `servers/`: Remote places the app dials (SFTP, WebDAV, S3, NFS): the `sftp://user@host:port/path` spelling, the
  connect flow that picks its move by the volume's standing, the ONE sign-in sheet every credential ask in the app opens
  (`SignInSheet.svelte`, add / sign-in / edit), the address parser behind add mode, the words for a connect that
  stopped, and which server the palette's server commands act on. See `apps/desktop/src/lib/servers/CLAUDE.md`
- `file-explorer/git/`: Git browser frontend: breadcrumb chip, status columns, reactive `RepoInfo` store, git portal
  icons. Git settings in `settings/sections/GitSection.svelte`
- `file-explorer/pane/`: Per-pane orchestration: cursor, scroll, dual-pane coordination, in one folder per feature
  (`listing/`, `navigate/` with the single `navigate()` transaction, `volume/` with the `volume-capabilities.ts` table,
  `dialogs/`, `file-operations/`, …). Map: `apps/desktop/src/lib/file-explorer/pane/DETAILS.md` § File map
- `file-explorer/tabs/`: Tab bar and per-pane tab state
- `file-explorer/operations/`: Pane-scoped operation hooks (delete, refresh, swap) wired into the command registry
- `file-explorer/quick-look/`: Frontend Quick Look (Shift+Space) trigger and keyboard plumbing
- `tool-ask/`: The question a `Sensitive` AI tool puts to a person before its handler runs. See
  `apps/desktop/src/lib/tool-ask/CLAUDE.md`
- `file-operations/`: Umbrella over `transfer/`, `delete/`, `mkdir/`, `mkfile/` dialogs (shared progress dialog) plus
  `scan-throughput.ts`, the foreground-ownership slots, and the main window's conflict prompt for an operation no
  progress dialog is showing
- `error-messages/`: The user-facing error WORDS (titles, explanations, provider suggestions) for the
  listing/git/empty-root paths, rendered from the typed `ListingError` Rust ships; plus the markdown escaper (the XSS
  boundary). Canonical home of error copy
- `file-operations/transfer/`: Copy + move dialogs, progress dialog (reused by delete/trash), error rendering,
  scan-phase body
- `file-operations/delete/`: F8 / Shift+F8 delete + trash confirmation dialog and pure utilities
- `file-operations/mkdir/`: F7 new-folder dialog with AI folder-name suggestions
- `file-operations/mkfile/`: Shift+F4 new-file dialog
- `file-operations/attributes/`: Change attributes (⌃A): permissions, macOS Locked and Hidden, DOS attributes, recursive
  and undoable; the operation is `crates/cmdr-operations/src/attributes/`, the MCP tool `initiate_change_attributes`.
  See `apps/desktop/src/lib/file-operations/attributes/CLAUDE.md`
- `file-explorer/tags/`: the ⌃T tag editor (add, remove, create named Finder tags, staged and undoable) and its rename
  dialog; the rename is `crates/cmdr-operations/src/tag_rename/`, the codec and name rule `cmdr_fs::finder_tags`, the
  MCP tool `tag_in_pane`. See `apps/desktop/src/lib/file-explorer/tags/CLAUDE.md`
- `file-operations/operation-session/`: The window's event fan-out (seven broadcast write streams demultiplexed per
  `operationId`, with a bounded holding area for operations no session has claimed yet) and the refcounted session
  registry that gives every view of one operation the same derived read state (the smoothed ETA and the scan rates) and
  the same guarded commands (pause, resume, cancel, rollback, answer a clash). The queue rows and the corner chip bind
  to it; so does the main window's conflict prompt. See
  `apps/desktop/src/lib/file-operations/operation-session/CLAUDE.md`
- `file-operations/queue/`: Standalone operation-queue window (per-row pause/resume/cancel/rollback through each row's
  session, multi-select, global pause/resume), rendered from an ops store merging `operations-changed` +
  `write-progress`; route at `routes/queue/`. See `apps/desktop/src/lib/file-operations/queue/CLAUDE.md`
- `file-operations/transfer-tree/`: The live file tree of a copy, move, or compress (per-folder and per-file progress),
  in the progress dialog and inline on running queue rows; the backend's model and view command are
  `crates/cmdr-operations/src/transfer_tree/`. See `apps/desktop/src/lib/file-operations/transfer-tree/CLAUDE.md`
- **Files left behind**: what the app shows when a copy or move goes on past files it can't take, and Retry of those.
  `apps/desktop/src/lib/file-operations/partly-done/CLAUDE.md`
- `file-viewer/`: Read-only file viewer (separate window, virtual scrolling)
- `file-compare/`: Compare by content (⇧F3): picks the two files and opens the compare window, whose route is
  `routes/compare/`; the diff itself is `crates/cmdr-viewer`'s `compare` module. See
  `apps/desktop/src/routes/compare/CLAUDE.md`
- `settings/`: Settings UI + registry-based architecture, reactive state
- `intl/`: The two locale sources (`getUiLocale` for catalog text and, via `getCatalogLocale`, every number;
  `getFormatLocale` for the OS's date conventions) + memoized locale-aware number/size formatters; the `'system'` date
  reads the formatting one (dates formatted in `settings/format-utils.ts`). `os-locales.ts` fetches both from the
  backend: the `'system'` UI language and the composed formatting tag. Per-OS copy is one `{platform, select, …}`
  catalog value: `apps/desktop/src/lib/intl/DETAILS.md` § "Platform variants"
- `shortcuts/`: Keyboard shortcut customization, scope hierarchy, conflict detection, plus the read-only Help > Keyboard
  shortcuts window (`shortcuts-window.ts` + `ShortcutsList.svelte` + pure `shortcut-diff.ts`, route at
  `routes/shortcuts/`)
- `platform/`: Which OS the window runs on (`macos` / `linux` / `windows`) and what it offers (`hasCapability`, typed
  from Rust's `PlatformCapabilities`), and how its apps behave (`convention`, from `PlatformConventions`, per Linux
  desktop), injected by the backend before any script runs; `data-platform` and `data-overlay-title-bar` on `<html>`,
  and `withPlatform()` / `withCapabilities()` for tests. See `apps/desktop/src/lib/platform/CLAUDE.md`
- `ipc/`: Auto-generated `tauri-specta` bindings (`bindings.ts`). Don't edit by hand; call through `tauri-commands/`
- `tauri-commands/`: Typed TypeScript wrappers around `ipc/bindings.ts`. Canonical import path for backend IPC
- `command-palette/`: Fuzzy command search (~77 palette-visible commands)
- `commands/`: Typed command registry (`CommandId` union + `CommandArgs`, default keys per OS), fuzzy search engine.
  Every entry path dispatches through `handleCommandExecute`
- `licensing/`: License validation, commercial reminders, expiration modals
- `logging/`: Unified logging: LogTape config, batching bridge to Rust, verbose toggle
- `error-reporter/`: Error report dialog (Flow A), auto-send toast (Flow B), shared `error-report-flow`
- `feedback/`: Open-beta "Send feedback" dialog (free text + optional reply-to email → api-server). Shared links in
  `lib/beta-links.ts`
- `crash-reporter/`: Frontend half of the crash pipeline: detects the persisted crash file, picks the dialog sentence
  that's true for it (`crash-copy.ts`), and offers to send it
- `settings-file/`: The export and import flow and its dialog, in the main and Settings windows. See
  `apps/desktop/src/lib/settings-file/CLAUDE.md`
- `attach-email/`: The "Attach my email address" opt-in shared by the crash-report, error-report, and feedback dialogs:
  reuses the address on file (following it live, with a link into Settings) or collects one. See
  `apps/desktop/src/lib/attach-email/CLAUDE.md`
- `ai/`: Local LLM features (folder suggestions), download flow. Runtime states only; first-launch consent owned by
  `onboarding/`
- `activity/`: The read-only AI activity window (what Ask Cmdr and outside AI clients read, suggested, and changed, over
  `crates/cmdr-agent/src/activity/`'s merged page); route at `routes/activity/`. See
  `apps/desktop/src/lib/activity/CLAUDE.md`
- `ai-provider-setup/`: The "point Cmdr at an AI provider" flow (numbered per-provider steps, API key, connection check,
  model picker), shared by the onboarding wizard's step 2 and Settings › AI › Provider so neither forks it. See
  `apps/desktop/src/lib/ai-provider-setup/CLAUDE.md`
- `indexing/`: Drive index state, events, priority triggers, scan status overlay
- `status-corner/`: The main window's top-right ambient-status row: owns the corner placement, hosts the
  backgrounded-operation chip and the indexing hourglass. See `apps/desktop/src/lib/status-corner/CLAUDE.md`
- `downloads/`: Go-to-latest action, settings-gated download notifications, global shortcut bridge
- `low-disk-space/`: Low-disk-space warning frontend: event bridge, mode/threshold helpers, Settings deep-link
- `notifications/`: Shared macOS notification permission flow, used by `downloads/` and `low-disk-space/`
- `open-terminal/`: "Open terminal here" frontend: which folder "here" means, where the command is offered, the
  first-use app picker and its two toasts. See `apps/desktop/src/lib/open-terminal/CLAUDE.md`
- `open-rules/`: Cmdr's own rules for which apps open, view, and edit a file type, frontend half: the Settings card's
  helpers and the toast for a rule whose app is gone. The card is
  `apps/desktop/src/lib/settings/sections/OpenRulesCard.svelte`. See `apps/desktop/src/lib/open-rules/CLAUDE.md`
- `remote-edit/`: files on servers (SFTP) edited in the person's own apps: the corner item and its list, the conflict,
  stop, and put-back dialogs, and their toasts. Rust's half is `apps/desktop/src-tauri/src/remote_edit/`. See
  `apps/desktop/src/lib/remote-edit/CLAUDE.md`
- `text-editor/`: which app F4 opens files in: reads the stored choice, launches through `openInEditor`, falls back to
  the system default with a toast when that app is gone, and points at the setting once with a hint. The Settings row is
  `apps/desktop/src/lib/settings/sections/TextEditorSelect.svelte`. See `apps/desktop/src/lib/text-editor/CLAUDE.md`
- `about-this/`: the "Tell me about this" card (⌘⇧I, Ctrl+Shift+Enter elsewhere): renders the streamed plan, facts,
  removal row, footer actions, and AI take, with no rule of its own. See `apps/desktop/src/lib/about-this/CLAUDE.md`
- `go-to-path/`: "Go to folder" (⌘G) dialog + handler: a path through backend `resolve_go_to_path`, a folder's name
  through `find_folders_by_name`, Tab through `complete_typed_path`; recents mirror
- `query-ui/`: Shared filter-and-act-on primitives for Search and Selection: `QueryBar`, `ModeChips`, `QueryResults`,
  recent-items, `createQueryFilterState()`
- `query-ui/filter-chips/`: Filter chip popover subsystem (size/modified/scope/pattern)
- `search/`: Whole-drive file search dialog (first `query-ui` consumer): scope, AI label/pattern, snapshot store +
  virtual `search-results` volume, "Open in pane"
- `selection-dialog/`: "Select files…" / "Deselect files…" dialog (second `query-ui` consumer): pure glob/regex +
  size/date matcher, cloud AI translation
- `multi-rename/`: the Multi-Rename sheet (⌃M): spec, debounced live preview, presets, Start.
  `apps/desktop/src/lib/multi-rename/CLAUDE.md`
- `sync/`: the Synchronize folders dialog (⌥⇧F5): options, the treegrid of pairs, per-row actions, the review step,
  presets. `apps/desktop/src/lib/sync/CLAUDE.md`
- `presets/`: the one Presets control (button, menu, name popover, F2 / ⌘S) that Multi-rename and Synchronize folders
  mount over their own presets. `apps/desktop/src/lib/presets/CLAUDE.md`
- `mtp/`: MTP (Android device) file browsing UI
- `adb/`: Everything the app SHOWS about a phone reached over ADB (`crates/cmdr-adb/` is the wire): the
  `adb://<serial>/path` spelling, a row's device readiness, the words for a dial that stopped, the two settings, and the
  line offering USB debugging on an MTP pane. The pane's side of a dial is a sibling
  (`file-explorer/pane/connect/device-connect.svelte.ts`). See `apps/desktop/src/lib/adb/CLAUDE.md`
- `onboarding/`: Soft-sheet onboarding wizard: Full Disk Access, AI provider, open-beta analytics disclosure, optional
  settings
- `nudges/`: The rule every once-per-install offer obeys: the dated ledger of what's been asked, the three-day cooldown
  one offer puts on the next, and the toast body they share. See `apps/desktop/src/lib/nudges/CLAUDE.md`
- `dock/`: macOS-only. The once-per-install "keep Cmdr in your Dock?" offer: when it's earned (the launch-day ledger
  plus `get_dock_pin_state`), the toast that asks, and its three analytics events. The machine-facing half is
  `src-tauri/src/dock/`. See `apps/desktop/src/lib/dock/CLAUDE.md`
- `reveal/`: macOS-only. How "Reveal in Cmdr" reaches a person: the once-per-install offer to catch "Show in Finder",
  and the once-ever notice the first time one lands. The machine-facing half is `src-tauri/src/reveal/`. See
  `apps/desktop/src/lib/reveal/CLAUDE.md`
- `function-keys/`: macOS-only. The once-per-install "use F1, F2, and the rest as F-keys in Cmdr?" offer on a Mac whose
  F-row sends media keys, and its two analytics events. The switch is a row on Settings › Keyboard shortcuts; the
  keyboard-facing half is `src-tauri/src/fkey_mode/`. See `apps/desktop/src/lib/function-keys/CLAUDE.md`
- `cli-command/`: macOS-only. The app menu's "Install “cmdr” command" toggle and its palette twin: what a click does and
  the toast after it. The machine-facing half is `src-tauri/src/cli/`. See `apps/desktop/src/lib/cli-command/CLAUDE.md`
- `context-menu/`: Windows' in-page right-click menus (`contextMenus: 'inPage'`): the window's one menu, the fork every
  `show_*` wrapper takes, and the text fields' edit menu. See `apps/desktop/src/lib/context-menu/CLAUDE.md`
- `ui/`: Shared UI primitives: ModalDialog, Button, AlertDialog, Notification, dialog registry, `SectionCard`
- `routes/(main)/`: The main route: app orchestrator mounting the dual-pane explorer plus top-level dialogs
- `routes/dev/components/`: Dev-only catalog of every `lib/ui/` primitive (Storybook replacement), in the Debug window
- `dialog-gallery/`: Dev-only inventory of every registered soft dialog, opening each on demand with fixture data for
  design review; the two it can't open say why (Debug > Soft dialogs, rendered over the main window). See
  `apps/desktop/src/lib/dialog-gallery/CLAUDE.md`
- `tooltip/`: Lightweight tooltip primitive
- `stores/`: App-wide reactive Svelte stores: volume list, restricted-paths state
- `updates/`: Auto-updater UI
- `whats-new/`: Post-update "What's new" changelog popup: the pure show/stamp decision, the startup trigger, the soft
  dialog, and the manual Help reopen. See `whats-new/CLAUDE.md`
- `operation-log/`: The alpha "Operation log" dialog (View menu / ⌘⌥L), master–detail over the read API: the paged
  operation list, the picked operation's detail and item tree (a `ColumnList` treegrid over `get_operation_log_tree`,
  with checkboxes), the typed-enum→i18n label mapping, and the action bar that hands a whole or partial reversal to the
  operation queue. See `apps/desktop/src/lib/operation-log/CLAUDE.md`
- `suggested-ops/`: The "Suggested ops" dialog (View menu) where the user reviews what Ask Cmdr proposed and decides
  what runs, over the proposal spine. Windowed op paging and the disclosure rules: its `CLAUDE.md`
- `utils/`: Filename validation, confirm dialog utilities
- `path/`: The app-path grammar (`/`, and on Windows `C:/` and `//server/share/` roots), shared with Rust's
  `cmdr_fs::volume::path_grammar` through one case table, plus `shownPath` (the one display formatter), the escape's
  display half (`shownName`), and the `CanonicalPath` brand. See `apps/desktop/src/lib/path/CLAUDE.md`
- `theme/`: Custom themes, frontend half: paints Rust's theme payload as `--theme-*` inputs in every window, follows it
  live, caches it for the no-flash preboot in `app.html`, and answers the accent, appearance, and window-fill questions.
  See `apps/desktop/src/lib/theme/CLAUDE.md`
- `font-metrics/`: Character width measurement for accurate Brief mode column sizing
- `demo/`: the browser demo's fake backend (`pnpm build:demo`, served at getcmdr.com/demo): typed answers behind
  `mockIPC`, with the listing commands routed to the WASM listing engine. See `apps/desktop/src/lib/demo/CLAUDE.md`

**Adding a new top-level window** (route + opener + capability file, plus the perms gotcha that window-creation is
checked against the calling window): see `guides/adding-a-window.md`. Existing windows are Settings, the File viewer,
Compare by content, and Keyboard shortcuts.

**Frontend text measurement uses `@chenglou/pretext`.** Whenever you need to measure text on the frontend, reach for
pretext (its full API reference is at `apps/desktop/node_modules/@chenglou/pretext/README.md`) rather than a Canvas
`measureText` or DOM-reflow path. For string pixel widths (column shrink-wrapping, middle-truncation, viewer line
heights), call `createPretextMeasure(font, pretext)` from `lib/utils/shorten-middle.ts`. The `font-metrics/` module
above is separate: it ships per-character widths to Rust for backend column sizing.

## Backend (Rust + Tauri 2)

All under `apps/desktop/src-tauri/src/`.

- `file_system/volume/`: the `backends/` umbrella, re-exporting the `Volume` trait and its types from `crates/cmdr-fs/`.
  Checklist + capability matrix for new backends
- `file_system/volume/backends/`: what a caller reaching a backend from the app still has to know. Every backend is a
  crate (`cmdr-local`, `cmdr-archive`, `cmdr-smb`, `cmdr-sftp`, `cmdr-webdav`, `cmdr-s3`, `cmdr-nfs`, `cmdr-network`,
  `cmdr-adb`, `cmdr-mtp`, `cmdr-git`), imported by crate name at its call sites, and each one's app-side tests sit
  beside the app code they assert on. What stays app-side is what needs the app: archive routing and the archive LRU,
  SMB's mount and upgrade passes, and edit / transfer driving
- `crates/cmdr-file-tools/src/terminal/`: "Open terminal here" on macOS and Windows: which terminal apps Cmdr knows per
  OS, how each one takes a folder, and whether a pane's folder has a path a shell can reach. Rationale: the module's own
  docs; the sources behind the table: `docs/notes/terminal-launch-sources-2026-09-04.md`
- `crates/cmdr-file-tools/src/text_editor/`: which app F4 opens a file in: the text editors LaunchServices lists, the
  stored choice (the system default, a bundle id, or a picked `.app`), and the fallback when that app is gone.
  Rationale: the module's own docs
- `crates/cmdr-file-tools/src/open_selection/`: Enter on several selected files, each app started once with its own.
- `crates/cmdr-file-tools/src/open_rules/`: Cmdr's own per-extension rules for which app opens, views, and edits a file
  (macOS): the list rules, the `open-with-rules.json` store, where a rule's app is now, and the Enter path that follows
  them. Rationale: `crates/cmdr-file-tools/DETAILS.md` § "Open rules"
- `about/`: the host behind "Tell me about this": routes a card by volume, runs one budgeted job per planned row on its
  own pool, streams the plan, each fact, and the AI take over one channel, serves the agent's `about_item` through the
  one model projection, and hands an open card to Ask Cmdr (`handoff.rs`). `verdict/` is the AI take (gate, peek, fence,
  limits). See `apps/desktop/src-tauri/src/about/CLAUDE.md`
- `file_viewer/`: the app's host for the file viewer (its seams, `cmdr-media://`, "Open with", the pull-to-temp); the
  core (three backends, search, Markdown, media tokens, the two-file compare) is `crates/cmdr-viewer`
- `network_cells/`: the network's tests whose subject is a pane, a running operation, or a command. The network itself
  is `crates/cmdr-network`
- `saved_servers/`: the servers and shares the user saved: an add without a dial, an edit (in place or a move,
  `server_move.rs`), and dialing one (one flight per place). It re-exports the listing and the wire vocabulary, which
  live in `crates/cmdr-network`. Below `commands/servers.rs` and Ask Cmdr, which both go through it. See
  `apps/desktop/src-tauri/src/saved_servers/CLAUDE.md`
- `clipboard/`: File clipboard (Cmd+C/X/V) with NSPasteboard (macOS) and `CF_HDROP` (Windows) interop; tracks cut state
  and validates at paste; files on a server or a phone travel in a format of Cmdr's own, on Linux too
- `drop_in/`: drops from other apps with no file URLs (a browser image, a Mail attachment): what a drag carries, file
  promises received into a per-drop folder, and that folder's lifetime. See
  `apps/desktop/src-tauri/src/drop_in/CLAUDE.md`
- `secrets.rs`: the one secret store (`store()`), which `crates/cmdr-secrets` opens, and the one every test gets instead
- `remote_edit/`: editing a server's or a phone's file in the person's own app: working copies, uploads after each save,
  conflicts, undo, and what's left at the next launch, run for `crates/cmdr-remote-edit/`. See
  `apps/desktop/src-tauri/src/remote_edit/CLAUDE.md`
- `data_wipe/`: "Delete all Cmdr data" (Settings › Updates & privacy): every folder, file, and secret-store item this
  instance keeps, removed crash-safely before the app quits. See `apps/desktop/src-tauri/src/data_wipe/CLAUDE.md`
- `mtp/`: the app-side half of the MTP backend (`crates/cmdr-mtp/`): the USB hotplug task with its enabled gate and
  auto-connect, the `tauri_specta` device events, the registrar and `MtpDeviceProvider` wiring, the macOS ptpcamerad
  workaround, and where the app parks the one connection manager it built. See `mtp/CLAUDE.md`
- `adb/`: the app-side half of the Android-over-ADB backend (`crates/cmdr-adb/`): the `host:track-devices` task, the
  `AdbDeviceProvider`, the one dial per phone a pane asks for, eject (forget the device client-side), and the IPC
  commands. See `adb/CLAUDE.md`
- `device_volumes.rs`: the device-provider seam. A `DeviceVolumeProvider` per device backend (`MtpDeviceProvider`,
  `AdbDeviceProvider`), a registry `volume_listing::complete` folds over, and `notify_devices_changed`, the one hotplug
  push channel (it emits `volumes-changed`). Contract in the module doc; the checklist step in
  `file_system/volume/DETAILS.md` § "Building a new volume"
- `unregistered_volumes.rs`: why a volume id has no registered volume, asked by every listing, transfer, delete,
  preview, and new-folder site that finds nothing: a listed device or saved server nobody connected, or a volume that's
  gone. Each caller words the answer in its own error vocabulary. Contract in the module doc
- `listing_host/`: the app's one listing engine (`listings()`), and the composer every directory change enters through
  (index, badges, panes). See `apps/desktop/src-tauri/src/listing_host/CLAUDE.md`
- `index_host.rs`: the one `Index` handle (`index()`). Contract in the module doc
- `visits_host.rs`: the one visit store (`visits()`), which folders the person opened
- `volume_registry.rs`: the one volume registry (`get_volume_manager()`), and what `lib.rs` hands its routes. The
  registry is `crates/cmdr-volumes`. Contract in the module doc
- `volume_host.rs`: the one `VolumeHost` a storage backend is built on (`host()`). Contract in the module doc
- `network_host.rs`: what the app hands `cmdr-network` at every call (`network()`). Contract in the module doc
- `drives_host.rs`: the one `Drives` (`drives()`), and the one of each part that follows the open listings (`watches()`,
  `git()`, `restic()`). Contract in the module doc
- `host_wiring/`: what plugs this app into its hosts at launch: whoever answers each question a host's crate asks, built
  into the host and handed to its handle (`listing_host`, `operations_host`, `index_host`, `volume_host`,
  `network_host`). The listing engine's part holds its events' wire payloads, its adapters, the git overlay, and the
  observers; the write engine's holds its adapters, what becomes of each engine-wide fact, and the per-op Tauri sink
  with its terminal side effects. Only `lib.rs` uses it, and `ipc.rs` for the listing events. See
  `apps/desktop/src-tauri/src/host_wiring/CLAUDE.md`
- `listing_index_sizes/`: delivers the drive index's folder-size updates only to the open listings they touch
  (`listing-index-sizes-changed`), through a `ListingObserver` of its own. See
  `apps/desktop/src-tauri/src/listing_index_sizes/CLAUDE.md`
- `mcp/`: MCP transport: the agent socket `cmdr mcp` forwards to (peer identity and pin), the debug-only HTTP door
  (bind, auth), and the wire protocol. See `apps/desktop/src-tauri/src/mcp/CLAUDE.md`
- `ui_state.rs`: the commands the frontend mirrors its state through, into `cmdr-ui-state`'s stores
- `ai/`: llama-server lifecycle, model download, inference client
- `analytics/`: Anonymous beta usage analytics: a `/heartbeat` at most every 3 h (true DAU, uptime, a PII-free
  config-shape snapshot built by allowlist, and the spooled feature events), tri-state consent gate, dev/CI suppression.
  See `apps/desktop/src-tauri/src/analytics/CLAUDE.md`
- `cmdr_fs::timestamps`: the exact timestamp strings Cmdr writes (RFC 3339 for stores and reports, Millis `Z`, the
  log-file line stamp) and the one RFC 3339 parser, on jiff. Contract in the module doc
- `send_schedule.rs`: the persisted throttle the heartbeat and the update check share (one success per interval, a retry
  floor after a failure)
- `platform_startup/`: each OS's order-free setup-hook installers (observers, the volume watcher, native hooks), one
  `install(app)` per OS
- `server_request.rs`: the one way a request reaches Cmdr's own api server (heartbeat, crash and error reports, the
  update check and download, the S3 price list). Each caller names its `Egress`, which is also the managed-policy gate,
  and gets a typed `ServerRequestError` back. Contract in the module doc
- `settled.rs`: broadcasts the end of a mutation that answered `StillRunning` (`mutation-settled`, or a command's own
  event), as the callback the write engine hands it to
- `wire_path.rs`: text the frontend sent, read as the path it names, with its typed refusals. The readings that ask a
  volume (the transfer box's destination) are `commands/wire_path.rs`, over it. See
  `apps/desktop/src-tauri/src/commands/DETAILS.md` § Sent paths
- `update_schedule.rs`: when the frontend's background update check is due, persisted across relaunches. See
  `apps/desktop/src/lib/updates/DETAILS.md` § The schedule
- `after_update.rs`: whether this run is the first of a newly installed version (a version stamp in the data dir), for
  the Local Network re-announce and the share notice. See `apps/desktop/src-tauri/src/updater/DETAILS.md` § Local
  Network after an update
- `install_id.rs`: Two Rust-owned per-install random ids (`anal_` for analytics, `diag_` for diagnostics) that never
  meet by construction, and the clipboard's key, which never leaves the computer. AppHandle-free accessors, one
  `install-ids.json`
- `usage/`: The launch-day ledger: which local calendar days the app was opened on, appended once per launch to
  `usage.json`. On-device only, never telemetry, never a setting. The gate for usage-gated hints. See
  `apps/desktop/src-tauri/src/usage/CLAUDE.md`
- `prod_instance.rs`: The one definition of "this process is not a real user's production install" (the env vars every
  dev, E2E, and capture launcher sets). Read by the analytics gate and the updater's update-check gate.
  `prod_instance/platform/` adds macOS's own bundle identifier, for the reveal handler and the `cmdr` command
- `platform/`: Which OS and version this is (`os_name()`, `os_version()`, `macos_at_least()`), used by crash + error
  reports and the heartbeat. The first platform seam: every OS split takes the shape in `docs/guides/platform-seams.md`.
  `platform/conventions.rs` holds `PlatformConventions`, how each desktop's own apps behave (dialog button order, access
  keys, menu model), which the frontend reads through `#lib/platform`
- `licensing/`: Ed25519 license verification, server validation
- `settings/`: Settings persistence (tauri-plugin-store)
- `priority/`: Who gets the volume, and which of its folders come first. The per-volume signals background work yields
  to (interactive > transfers > indexing): `foreground` activity timestamps + the `transfers` gauge, composed by drive
  indexing's scan pacing and media enrichment's pass gate; plus `roots`, a ranked walk order for a volume walked in
  pieces (last session's tabs, favorites, standard home folders, cloud roots, `$HOME`), answered through the
  `HostPolicy::priority_roots` seam and consumed by the index's phase machine. See its
  `apps/desktop/src-tauri/src/priority/CLAUDE.md`
- `operation_log_host/`: this app as the operation log's host (the log itself is `crates/cmdr-operation-log/`): builds
  the one `OperationLog` (`operation_log()`), opens it once the data dir is known, and answers its needs (settings,
  runtime). See `apps/desktop/src-tauri/src/operation_log_host/CLAUDE.md`
- `operations_host/`: the app's one write engine (`operations()`; the engine itself is `crates/cmdr-operations/`), what
  one operation reports to (`event_sink()`), its payloads as Tauri events, and the app-side transfer cells. See
  `apps/desktop/src-tauri/src/operations_host/CLAUDE.md`
- `shell_progress/`: the write queue as one progress bar the OS shell draws (the Dock tile, the Windows taskbar button,
  the Linux launcher entry), fed by `host_wiring/operations/`, throttled, mapped per OS behind a `platform/` seam. See
  `apps/desktop/src-tauri/src/shell_progress/CLAUDE.md`
- `shell_open/`: Windows and Linux. A second launch, a `cmdr://` link's included, hands its request to the running Cmdr
  over a per-data-dir named pipe or Unix socket. On Windows also "Open in Cmdr" in Explorer (the NSIS installer's verbs,
  and the Store build's handler in `crates/cmdr-explorer-command/`) and the taskbar button's jump list; paths land
  through `reveal/`'s delivery. See `apps/desktop/src-tauri/src/shell_open/CLAUDE.md`
- `security_log/`: The local security event log (`security-events.jsonl`): typed `SecurityEvent`s from consent, MCP,
  managed-policy, and updater hooks, one emitter that also feeds subscribers, a background writer, and the opt-out. See
  its `apps/desktop/src-tauri/src/security_log/CLAUDE.md`
- `security_notices/`: the in-app notice for a refused access attempt: a `security_log` subscriber that picks which
  events reach the person and rate-limits them per source (`NoticeGate`), raising the typed `security-notice-raised`
  event. See its `apps/desktop/src-tauri/src/security_notices/CLAUDE.md`
- `proxy.rs`: the launch's PAC warm-up, and the once-per-launch notice that a proxy setting Cmdr can't use is why it
  isn't connecting; what counts as one is `crates/cmdr-http/DETAILS.md` § "Telling the person why", the words are
  `apps/desktop/src/lib/refused-proxy/refused-proxy-notice.ts`
- `state_recovery/`: `crates/cmdr-state-recovery` in the app: each recovery goes into the security log and nudges the
  main window, and the plugin stores are checked in `setup()` before anything loads them. See its
  `apps/desktop/src-tauri/src/state_recovery/CLAUDE.md`
- `suggested_ops/`: the app's half of `cmdr-suggested-ops`: the index and volumes it reads, the acceptance-rate metric,
  the `suggestions-changed` event, and reading the saved servers a card is checked against. See its
  `apps/desktop/src-tauri/src/suggested_ops/CLAUDE.md`
- `downloads/`: `notify`-based `~/Downloads` watcher, FDA-gated, browser-rename-aware filter, Cmdr-own-write ignore set
- `search/`: In-memory search index (lazy load, rayon parallel scan, glob/regex) + the host of AI query translation
  (`apps/desktop/src-tauri/src/search/ai.rs`; the pipeline is `cmdr_search::translate`)
- `selection/`: Selection dialog backend: recent-selections store + cloud AI translation (`selection/ai/`); the matcher
  itself runs in JS
- `multi_rename/`: the Multi-Rename Tool's desktop host (the app's engine, volume media reads, the presets, last
  settings, history, and Results files) over `crates/cmdr-multi-rename`.
  `apps/desktop/src-tauri/src/multi_rename/CLAUDE.md`
- `sync/`: Synchronize folders' desktop host (⌥⇧F5): the dialog's sessions (walk, grid, review, the plan as the write
  engine's steps) and the presets file, over `crates/cmdr-sync`. `apps/desktop/src-tauri/src/sync/CLAUDE.md`
- `go_to_path/`: "Go to folder" backend: path resolution, what a folder's name offers (ranked by `cmdr_fs::go_to_name`),
  what Tab completes a path to (`cmdr_fs::path_completion`), and the fixed-cap recent-paths store. IPC in
  `commands/go_to_path.rs`
- `recents/`: The persisted recents list all three of those keep (dedupe, cap, durable JSON file, quarantine). A
  consumer supplies the entry type and its dedupe key. See `apps/desktop/src-tauri/src/recents/CLAUDE.md`
- `font_metrics/`: the font metrics store's on-disk cache, hosting `cmdr-brief-columns` (Brief column widths)
- `window_state/`: Main-window size/position persistence across launches (`.window-state.json`). Replaces
  `tauri-plugin-window-state`. Placement only; the frontend shows the window
- `main_window_show.rs`: The backend's fallback that shows the main window when the frontend hasn't within 10 s, or 30 s
  in a dev build (a WebKit that can't run the bundle, a startup that never finishes). Off in E2E
- `child_window_lifecycle/`: How every child window appears and goes away: the slide in and out (honoring Reduce
  motion), and the one WebKit-safe close every close path lands in. Frontend halves: `#lib/child-window-show`,
  `#lib/child-window-close`. See `apps/desktop/src-tauri/src/child_window_lifecycle/CLAUDE.md`
- `system_look/`: what the OS says about how things should look, one command each, per OS behind `platform/`: the accent
  color (macOS `NSColor`, Linux XDG portal, Windows `UISettings` with WinUI's fill shades), Accessibility > Display
  options (Reduce transparency, Increase contrast, Differentiate without color, Invert colors, Show borders; also
  re-keys the icon caches via `icons::apply_display_accessibility`) plus Windows' contrast themes, Transparency effects,
  and Underline access keys (all live through one `WM_SETTINGCHANGE` window, which `intl/` also listens on), the macOS
  27 Liquid Glass slider (undocumented `NSGlassTintAmount`), and Text Size (undocumented Apple APIs; risk notes in each
  macOS source). Emits `accent-color-changed`, `display-accessibility-changed`, `glass-tint-changed`, and
  `system-text-size-changed`; the frontend sides are `#lib/display-accessibility` and `#lib/glass-material`
- `system_strings.rs`: Localized macOS pane labels from `.loctable` system bundles (loctable catalog + risks in source).
  Also the ordered `AppleLanguages` read that `intl/` walks
- `intl/`: What the OS says about language and region. Walks the user's ordered macOS or Windows language preferences
  against the catalogs we ship (refusing to cross a script boundary), composes the formatting tag the webview can't see
  (macOS's `-u-rg-` region override, Windows' Regional format), follows both live, and answers the frontend over
  `get_os_locales`. See its `CLAUDE.md`
- `favorites/`: User-editable favorites. Ordered `favorites.json` store (`{ id, path, name }`) backing the favorites
  menu. Seed-once-on-absence, dedup-by-path, pure testable core. Handed to volume discovery as a list
  (`volume_discovery/`); mutated via `commands/favorites.rs`, which re-emits `volumes-changed`
- `favorite_gate.rs`: whether a path is somewhere a favorite can point, and on which volume. The command, the agent
  tool, and the context menus all add through it (`favorites/DETAILS.md` § The add gate); the command and the tool
  rename, remove, and reorder here too
- `drive_indexing.rs`: turning one drive's index on or off, rescanning it, and forgetting it, for the drive's badge menu
  and the agent tools' `indexing`. See `crates/cmdr-index/src/indexing/lifecycle/DETAILS.md`
- `media_index_state.rs`: how much of a volume's images are indexed, the one answer the search UI and the agent tools
  voice. See `crates/cmdr-index/src/media_index/DETAILS.md` § Coverage honesty
- `volumes.rs`: which volumes and places there are, `cmdr-volumes`' `discovery` under the name the app asks by. See
  `crates/cmdr-volumes/src/discovery/CLAUDE.md`
- `volume_discovery/`: what discovery is handed by this app (the favorites, the Full Disk Access gate, share names,
  icons), and the two calls that need it, `list_locations` and `resolve_path_volume_fast`
- `volume_listing.rs`: the one volume-list pipeline. Runs the platform's discovery, bounds it with a timeout, appends
  every device provider's storages (`device_volumes.rs`), and enriches from the registry; `commands/volumes.rs` and
  `volume_broadcast.rs` both publish what it returns. See `crates/cmdr-volumes/src/discovery/CLAUDE.md`
- `location/`: the app side of the tools' location resolver: the in-memory volume facts and earlier-roots record it
  reads (`facts.rs`), each volume's saved last root, and the volume a sent path is on (`path_volume.rs`). The `Location`
  pair, the pure resolver (a `path` + optional `volumeId` placed on one volume, or a typed miss with `nearby`
  candidates), the one volume-root function, and the same-share proof live in `cmdr-agent-tools`' `place/`, re-exported
  here. Contract: `crates/cmdr-tools/DETAILS.md` § The location contract
- `space_poller/`: Live disk-space polling (per-volume-type intervals, emitting only what the readout would draw
  differently, paused while the main window is hidden) plus the low-disk-space hysteresis warning
- `main_window_visibility.rs`: whether the main window can be seen, as its webview reports it; the idle redraw work
  holds on it
- `fda_gate.rs`: Full Disk Access startup gate: blocks TCC reads + `NSWorkspace` icon calls until FDA is decided. See
  `apps/desktop/src-tauri/CLAUDE.md` § Tauri commands and capabilities
- `instance_lock/`: Single-instance guard: one process per data, cache, and log dir, claimed at startup. See
  `tooling/instance-isolation.md` § Instance lock
- `quit/`: The quit gate. Every exit path asks it first (the two Tauri handlers and the MCP `quit` tool); with
  non-instant operations in flight it holds the exit, raises the countdown dialog, and runs the teardown on its own
  deadline. See `apps/desktop/src-tauri/src/quit/CLAUDE.md`, the frontend `apps/desktop/src/lib/quit/CLAUDE.md`, and the
  agent-facing surface in `crates/cmdr-tools/src/actions/quit.rs`
- `background/`: Background mode: closing the main window keeps Cmdr running with a menu bar item (a tray icon off
  macOS), the window destroyed and rebuilt on demand, and start at login. See
  `apps/desktop/src-tauri/src/background/CLAUDE.md` and the frontend `apps/desktop/src/lib/background/CLAUDE.md`
- `app_lifecycle.rs`: The two Tauri builder handlers `lib.rs` names: `on_window_event` (main-window focus, close, and
  destroy; every child window's close routed to `child_window_lifecycle/`; viewer-window teardown) and `on_run_event`
  (ready, an OS reveal arriving, exit requested, exit), plus the shared stop-background-services path all three shutdown
  routes take, and the `quit_app` command
- `reveal/`: "Reveal in Cmdr": another app's "Show in Finder" lands in a pane instead, via the undocumented
  `NSFileViewer` global default. Owns the registration state machine (macOS-only), the arriving-reveal dispatch, the
  cold-start buffer, and the `RevealDelivered` announcement. The `cmdr` terminal command and "Open in Cmdr" (a macOS
  service, plus an optional Finder extension in `apps/desktop/finder-extension/CLAUDE.md`) arrive through the same door,
  as do Windows' Explorer verb and jump list (`shell_open/`). See `apps/desktop/src-tauri/src/reveal/CLAUDE.md`
- `settings_file/`: "Export settings" and "Import settings": what a person set up, as one file without passwords, and
  the all-or-nothing import of one. Holds the list that sorts every setting and data file. See
  `apps/desktop/src-tauri/src/settings_file/CLAUDE.md`
- `settings_link/`: `cmdr://settings/…/<settingId>` links from outside Cmdr (support replies, docs) open Settings at one
  setting. The strict parser, the one OS-neutral entry point, and the park for a link that arrives before the main
  window listens. See `apps/desktop/src-tauri/src/settings_link/CLAUDE.md`
- `cli/`: macOS-only. The `cmdr <path>` terminal command: the bundled script's `cmdr-cli://open` URL (parsed here,
  delivered by `reveal/`), and the app menu's install link at `/usr/local/bin/cmdr` (to the `cmdr` binary,
  `crates/cmdr-cli/`, which hands `cmdr <path>` to the script). The script is
  `apps/desktop/src-tauri/resources/bin/cmdr`. See `apps/desktop/src-tauri/src/cli/CLAUDE.md`
- `menu/`: Native menu bar: construction, dispatch mapping, accelerator sync, context-aware enable/disable. The Help
  menu carries the "What's new" item (above "Send feedback…")
- `whats_new/`: Parses the embedded `CHANGELOG.md` into the typed model behind the `get_whats_new` IPC that the frontend
  `whats-new/` popup renders. See `whats_new/CLAUDE.md`
- `services_menu/`: macOS-only. Tells AppKit that Cmdr can hand files to a service, and answers with the pane's live
  selection when one is picked, so `Cmdr > Services` lists what Finder lists. See
  `apps/desktop/src-tauri/src/services_menu/CLAUDE.md`
- `dock/`: macOS-only. Whether Cmdr may be offered a place in the Dock, whether it's already there, and putting it in as
  the leftmost app tile: `com.apple.dock`'s `persistent-apps` through CFPreferences, then a Dock restart. See
  `apps/desktop/src-tauri/src/dock/CLAUDE.md`
- `fkey_mode/`: macOS-only in effect. Standard F-keys while Cmdr is the active app: switches IOKit's live `HIDFKeyMode`
  on activation and back on deactivation, quit, or crash (a guard process plus a next-launch restore). See
  `apps/desktop/src-tauri/src/fkey_mode/CLAUDE.md`
- `dock/menu/`: macOS-only. The Dock tile's right-click menu (four commands, then the bookmarks and open tabs), built as
  a raw `NSMenu` from an `applicationDockMenu:` we add to tao's app delegate. Runs inside an AppKit callback, so it may
  neither panic nor block. See `apps/desktop/src-tauri/src/dock/menu/CLAUDE.md`
- `install_location.rs`: macOS-only. Whether the running copy of Cmdr sits in an Applications folder, the one question
  the Dock pin and the reveal handler must not answer differently, and which `.app` bundle that copy is. Distinct from
  `updater/platform/macos/bundle_location.rs` (can an update be written into the bundle)
- `quick_look/`: macOS-only `QLPreviewPanel` integration (Shift+Space)
- `drag_image_detection.rs`: macOS method swizzle for drag image size detection
- `drag_image_swap.rs`: Rich/transparent drag image swap for self-drags
- `own_frames/`: names this app's own stack frames where `std::backtrace` can't (a stripped build, a replaced binary),
  for the crash reporter and `log_error!`. See `apps/desktop/src-tauri/src/own_frames/CLAUDE.md`
- `crash_reporter/`: Crash capture (panic hook + signal handler), next-launch detection, in-session delivery of a
  survived panic, whether the app outlived the panic (`survival.rs`), report sending
- `feedback.rs`: Open-beta feedback: text validation + payload assembly + send to `POST /feedback`. IPC in
  `commands/feedback.rs`
- `error_reporter/`: Error reports: bundle build (manifest + redacted log tail), short-ID + R2 upload, debounced
  auto-dispatcher, and the amend path that adds a note to a report that already went out
- `events/`: App-side Tauri payloads for subsystems that emit typed values instead of wire formats (the drive index,
  media index, importance). See `events/CLAUDE.md`
- `updater/`: Cmdr's own updater on every OS (check, policy, minisign, advisory list). macOS syncs files into the
  running `.app` in place (per-file atomic renames, the bundle's `com.apple.macl` kept); Windows and Linux stage the
  verified installer and hand it to the Tauri updater plugin on Restart; that last step is per OS in
  `updater/platform/`. See `apps/desktop/src-tauri/src/updater/CLAUDE.md`
- `security_advisories/`: The committed list of fixed vulnerabilities (`resources/security-advisories.json`), read from
  a vetted staged bundle (or, off macOS, the release's signed copy) by `updater/` for the restart toast's security
  variant and from this build's embedded copy by the What's new popup. See
  `apps/desktop/src-tauri/src/security_advisories/CLAUDE.md`
- `report_state.rs`: The state an error report describes (panes, volumes, listing failures, running operations), handed
  to `error_reporter` as a provider that `lib.rs` connects. See `apps/desktop/src-tauri/src/error_reporter/DETAILS.md` §
  State snapshot at error time
- `managed_policy/`: What an organization's MDM profile or Group Policy restricts (telemetry, updates, AI), read from
  the forced layer of the app's preferences domain (macOS) or `SOFTWARE\Policies\Rymd\Cmdr` (Windows), cached, refreshed
  at egress, and shown as one `ManagedPolicyView`. Holds the canonical key catalog. See
  `apps/desktop/src-tauri/src/managed_policy/CLAUDE.md`; the frontend half (the settings overlay and the locked rows) is
  `apps/desktop/src/lib/managed-policy/CLAUDE.md`
- `policy_effects.rs`: What a policy sets off at launch and on a change, in one ordered list: the security log, the
  stops (SMB encryption, the agent socket, AI), the windows' event, and themes. `lib.rs` hands it to
  `managed_policy::init`. See `apps/desktop/src-tauri/src/managed_policy/DETAILS.md` § What a change does
- `agent_llm/`: The assistant's model: the AI service the person set up (`ai/`, over `genai`) as `cmdr-agent`'s
  `AgentLlm`. See `apps/desktop/src-tauri/src/agent_llm/CLAUDE.md`
- `agent_follows.rs`: Which moved setting makes the assistant re-read or stop. `lib.rs` hands it to `settings`
- `ai_effects.rs`: What withdrawing cloud AI, or a move in AI's configuration, sets off above `ai/`: stopping the
  running Ask Cmdr turns and the card's verdict, and telling the wake loop. `lib.rs` hands it to `ai::effects::connect`.
  See `apps/desktop/src-tauri/src/ai/DETAILS.md` § Cloud AI consent
- `themes/`: Custom themes' host (`cmdr-theme`'s): the selected theme (`theme.active`, read through the policy), the
  themes folder and its safe reads, the last good theme (persisted), the theme list and starter file, the commands, the
  `cmdr-theme-changed` event, the native window fills, and the watcher that follows a theme file's saves. See
  `apps/desktop/src-tauri/src/themes/CLAUDE.md`
- `redact/`: Shared PII redactor (path-shape preserving). Used by both crash and error reporters
- `logging/`: Log directory resolver, `KeepSome(N)` post-rotation pruner, `list_recent_log_files`, `log_error!` and its
  one listener
- `commands/`: Tauri command definitions (IPC entry points)
- `capabilities/`: Per-window Tauri API permissions; update when using new Tauri APIs from a window
- `icons/`: App icons for all platforms + macOS Tahoe Liquid Glass (Assets.car), all generated from
  `brand/logos/cmdr.svg` by `pnpm icons`. Procedure: [update the icon](guides/updating-icon.md)

## Workspace crates

All under `crates/`, alongside the four apps. `cmdr-fs`, `cmdr-index`, `cmdr-archive`, `cmdr-smb`, `cmdr-sftp`,
`cmdr-webdav`, `cmdr-s3`, `cmdr-nfs`, `cmdr-network`, `cmdr-drives`, `cmdr-adb`, `cmdr-mtp`, `cmdr-git`, `cmdr-restic`,
`cmdr-http`, `cmdr-listing`, `cmdr-collation`, `cmdr-sort`, `cmdr-symbols`, `cmdr-image-formats`, `cmdr-brief-columns`,
`cmdr-local`, `cmdr-media-meta`, `cmdr-menu`, `cmdr-operation-log`, `cmdr-operations`, `cmdr-recents`, `cmdr-presets`,
`cmdr-search`, `cmdr-scope`, `cmdr-viewer`, `cmdr-multi-rename`, `cmdr-sync`, `cmdr-platform-cfg`, `cmdr-about`,
`cmdr-theme`, `cmdr-agent-tools`, `cmdr-agent-connect`, `cmdr-grants`, `cmdr-main-db`, `cmdr-remote-edit`,
`cmdr-visits`, `cmdr-volumes`, `cmdr-state-recovery`, `cmdr-secrets`, `cmdr-os-shell`, `cmdr-file-tools`, `cmdr-cli`,
`cmdr-explorer-command`, `cmdr-update-trust`, and `cmdr-update-manifest` carry no `tauri` dependency and no reach into
the app, and neither do `cmdr-demo` and the two dev CLIs; `index-crate-isolation` enforces that against the
`cargo metadata` graph, and caps the public surface of `cmdr-index`, `cmdr-archive`, `cmdr-smb`, `cmdr-sftp`,
`cmdr-webdav`, `cmdr-s3`, `cmdr-nfs`, `cmdr-network`, `cmdr-drives`, `cmdr-mtp`, `cmdr-git`, `cmdr-restic`,
`cmdr-listing`, `cmdr-collation`, `cmdr-sort`, `cmdr-symbols`, `cmdr-image-formats`, `cmdr-brief-columns`, `cmdr-local`,
`cmdr-operation-log`, `cmdr-operations`, `cmdr-recents`, `cmdr-presets`, `cmdr-search`, `cmdr-scope`,
`cmdr-multi-rename`, `cmdr-sync`, `cmdr-platform-cfg`, `cmdr-about`, `cmdr-theme`, `cmdr-agent-tools`,
`cmdr-agent-connect`, `cmdr-grants`, `cmdr-agent-memory`, `cmdr-main-db`, `cmdr-suggested-ops`, `cmdr-saved-servers`,
`cmdr-ui-state`, `cmdr-remote-edit`, `cmdr-visits`, `cmdr-volumes`, `cmdr-state-recovery`, `cmdr-secrets`,
`cmdr-os-shell`, `cmdr-file-tools`, `cmdr-tools`, `cmdr-agent`, `cmdr-cli`, `cmdr-explorer-command`, and
`cmdr-update-manifest` at the numbers their audits landed on. The vendored fork is an ordinary member.

- `crates/cmdr-cli/`: the `cmdr` command (shipped as `Cmdr.app/Contents/Helpers/cmdr`): `cmdr mcp` forwards an agent's
  stdio to the agent socket, starting Cmdr with no window when nothing listens; `cmdr <verb>` runs one tool there and
  waits for the job it starts; everything else goes to the bundled script. Its library half (the socket address, the
  no-window launch argument, the key an exit code rides under) is what the app links. See `crates/cmdr-cli/CLAUDE.md`,
  and `docs/cli-reference.md` for what each verb takes and how it ends
- `crates/cmdr-explorer-command/`: "Open in Cmdr" in Explorer's right-click menu for the Store build, a COM
  `IExplorerCommand` handler in a DLL of its own that starts `Cmdr.exe --open`. See
  `crates/cmdr-explorer-command/CLAUDE.md`
- `crates/cmdr-fs/`: the filesystem vocabulary and host primitives every layer speaks in — the `Volume` trait and its
  data types, `FileEntry`, typed error classification (`ListingError` / `ListingErrorReason` / `ErrorCategory`, errno →
  reason mapping, provider detection over 18 providers), `InMemoryVolume`, File Provider domain detection (the index
  scanner's "is this a domain root?" and the sync badge's "is any ancestor one?"), thread QoS, process-memory readers,
  poison-free locking, `ChildName`, the proof that a name a backend listed is one plain path component, which every
  cross-volume join takes (`crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Listed names are untrusted"), and
  the connection-loss vocabulary (`VolumeError::transport_fault`, `Volume::connection_generation`, `ConnectionCell`,
  `ConnectionReporter`, and `http_session`, the HTTP backends' shared lifecycle; `crates/cmdr-fs/DETAILS.md` § "Three
  questions a remote volume gets asked"). The app re-exports all of it from the original paths. See
  `crates/cmdr-fs/CLAUDE.md`
  - `src/app_path/`: the typed app path (`AppPath` / `AppPathBuf`), its own arithmetic on every OS, the lossless escape
    for names that aren't valid Unicode, and the named crossings to and from native paths. See
    `crates/cmdr-fs/DETAILS.md` § "App paths"
  - `src/volume/host/`: the seams a storage backend reaches its host through — pane listings, the runtime handle, typed
    connection events, credentials, index notification, settings, user activity, analytics. What a backend crate is
    written against; the app answers them from `apps/desktop/src-tauri/src/host_wiring/volumes.rs`. See
    `crates/cmdr-fs/src/volume/host/CLAUDE.md`
  - `src/metadata/`: the one host helper for what a copy puts on an item beyond its bytes (the order, rename-blockers
    after the landing, clearing them for a reversal), plus `MetadataCaps`, each backend's claim of what it keeps and
    reports. See `crates/cmdr-fs/DETAILS.md` § "`metadata`: what a copy keeps, and when it goes on"
  - `src/apple_double.rs`: whether a listed `._name` is the AppleDouble sidecar the kernel serves as its sibling's
    xattrs (FAT, exFAT, a stream-less SMB share), so a copy skips it as a file: its contents already travel as xattrs
  - `src/deadline/`: timeouts and budgets for blocking work (`blocking_with_timeout`, `Deadline`, `BlockingBudget`),
    shared by the app's commands and the subsystems under them. See `crates/cmdr-fs/src/deadline/CLAUDE.md`
  - `src/staging.rs`: where every Cmdr scratch file (`.cmdr-tmp-*`, `.cmdr-temp-*`) is minted and named, which ones a
    live operation owns, and whether a listing shows each. Rules and rationale: the module's own docs
- `crates/cmdr-listing/`: the directory listing engine behind every pane: streaming reads with progress and stall
  reporting, the listing cache, sorting, pane row numbers, the quick filter, the diffs that keep a pane current, and the
  backend sweep that reads Finder tags only for a pane that wants them (and holds a Tags-sorted pane until it's read).
  One handle (`Listings`) that a host builds with explicit seams; Cmdr's host is `host_wiring/listing/`. See
  `crates/cmdr-listing/CLAUDE.md`
- `crates/cmdr-demo/`: the engines' second host, built for the browser (`wasm32-unknown-unknown`, `wasm-bindgen`) over
  an `InMemoryVolume`, answering the listing, write, viewer, search, and menu commands for the website's `/demo`. No app
  crate depends on it; `pnpm build:demo-wasm` builds it and `desktop-rust-demo-wasm` keeps it building. See
  `crates/cmdr-demo/CLAUDE.md`
- `crates/cmdr-collation/`: how two filenames rank (`NameCollator`, ICU4X Unicode collation with numeric ordering, and
  the prebuilt `NameKey` a bulk sort compares). Below the listing engine, which re-exports it, so anything that orders
  names sorts the way a pane does without depending on the listing. See `crates/cmdr-collation/CLAUDE.md`
- `crates/cmdr-sort/`: what a pane asks to sort by (`SortColumn`, `SortOrder`, `DirectorySortMode`), vocabulary only.
  Below the listing engine, which re-exports it beside the comparator, so the menu names a sort without linking the
  engine. See `crates/cmdr-sort/CLAUDE.md`
- `crates/cmdr-symbols/`: the compact symbol file a stripped Mac app ships, written by the release and read at a crash.
  See `crates/cmdr-symbols/CLAUDE.md`
- `crates/cmdr-image-formats/`: the one image-format table (every picture and camera RAW extension, with what
  Multi-Rename and `inspect_file`, the image index, and About each do with it). A dependency-free leaf every consumer
  reads. See `crates/cmdr-image-formats/CLAUDE.md`
- `crates/cmdr-brief-columns/`: Brief mode's column widths: the font metrics store (per-code-point widths the frontend
  measured) and each column's widest name over a pane's rows. Hosted by the app (`font_metrics/`, which persists the
  store) and the browser demo. See `crates/cmdr-brief-columns/CLAUDE.md`
- `crates/cmdr-search/`: the drive search's core (⌘F): the query model, the one matcher and exclusion set, ranking, and
  the in-memory arena it scans, a live run's reporting (registry, result stream, terminal report), fed through a narrow
  seam (`SearchRows`, `DirSizeSource`) asked per query, never per row. Hosted by the app (`src-tauri/src/search/`,
  answering from the drive index) and the browser demo (`cmdr-demo`'s `search.rs`, through `MemorySource`, which answers
  from rows in memory, proven identical). See `crates/cmdr-search/CLAUDE.md`
- `crates/cmdr-scope/`: scopes, the text that says "these folders and files, but not those": its grammar, and the
  matcher that answers in or out with the deciding line. A leaf; search's excludes run on it. See
  `crates/cmdr-scope/CLAUDE.md`
- `crates/cmdr-multi-rename/`: the Multi-Rename Tool's engine (⌃M): Total Commander's masks, search & replace, the case
  and character steps, presets and history as pure list ops, sessions with their media cache, and apply through the
  write engine, behind one `MultiRenameHost` seam. Hosted by the app (`src-tauri/src/multi_rename/`) and the browser
  demo (`cmdr-demo`'s `multi_rename.rs`: no media reads, no Results). See `crates/cmdr-multi-rename/CLAUDE.md`
- `crates/cmdr-sync/`: Synchronize folders (⌥⇧F5): the shared vocabulary (each side's tree arena, compare options,
  verdicts, modes, plan actions, the pair rows), the pure classification ⇧F2 shares, the plan, its guards, and saved
  profiles, plus the host-only tree walk and byte-for-byte comparison. The run is the write engine's. See
  `crates/cmdr-sync/CLAUDE.md`
- `crates/cmdr-recents/`: the rules of a most-recently-used list (newest first, dedupe, cap, unique ids), pure `Vec`
  work every recents list keeps; the app's `src-tauri/src/recents/` persists each one. See
  `crates/cmdr-recents/CLAUDE.md`
- `crates/cmdr-presets/`: the rules of a named presets list (the user's order, one per name, a cap, unique ids), pure
  `Vec` work over a `Preset` trait that Multi-rename's and Synchronize folders' presets both keep. See
  `crates/cmdr-presets/CLAUDE.md`
- `crates/cmdr-theme/`: custom themes minus I/O: THE key table every theme artifact derives from, the strict color and
  font grammars, the TOML parser with line and column per problem (one closed typed enum), the `[light]` / `[dark]` /
  `extends` merge, completion (the contrast picks CSS can't make) into the payload, the starter file, the generated
  schema and key files, and the built-in themes. See `crates/cmdr-theme/CLAUDE.md`
- `crates/cmdr-about/`: the fact card behind "Tell me about this": the coverage vocabulary (`Fact`, typed unknowns), the
  pure rules (download-record decoding and its egress redaction, magic-byte type, which rows a card has, what removal
  costs, the headline, the footer's actions), the one model projection (`for_model`), and the grace-then-late gathering
  engine. Its host is the app's `about/`. See `crates/cmdr-about/CLAUDE.md`
- `crates/cmdr-agent-tools/`: the path-addressed agent tools (explicit places in, typed results out, no pane): their
  handlers and schemas, the `Host` a host answers them through, the call types, the place vocabulary and location
  resolver (`place/`), and the one result fitter and size estimate. The app's table entries, `admit`, and the gates stay
  in `cmdr-tools`, whose `hosted/` builds the `Host`. See `crates/cmdr-agent-tools/CLAUDE.md`
- `crates/cmdr-remote-edit/`: editing a server's file in the person's own app: the pure session reducer (events in,
  effects out), the session store with its launch reconcile, and the kept originals. The host watches, uploads, and
  launches. See `crates/cmdr-remote-edit/CLAUDE.md`
- `crates/cmdr-saved-servers/`: the vocabulary of the servers a person saved: which server to dial, a Servers list row,
  an S3 place's provider and ids, and the name and start-folder rules. Types and pure functions; the stores and the
  dials are the app's. See `crates/cmdr-saved-servers/CLAUDE.md`
- `crates/cmdr-agent/`: the in-app AI agent, whose first user-facing slice is "Ask Cmdr" (a chat rail). `src/llm/` holds
  the provider-agnostic `AgentLlm` seam, its deterministic fake, and the typed message-part model that keeps opaque
  provider reasoning state lossless. `src/suggestion_answers/` is what the user's answer to a suggestion does over the
  proposal spine. `src/wake/` is the proactive half: the pure noticing pipeline plus the thread that owns the inbox, the
  timer, and the wakes it hands off. `src/outcomes.rs` closes the loop, recording what the user did with each proposal
  on the two channels that reach them and the agent. `src/tool_gate.rs` dispatches `cmdr-tools`' toolset, where its
  `policy::admit` alone decides (`crates/cmdr-tools/DETAILS.md` § The rule), and `src/line/` says what the rail shows of
  each call. `src/activity/` is the activity view's merged history over the agent's stores, the operation log, and the
  security log. The app answers what it needs in `host_wiring/agent/`, and it links `tauri` to emit. The promise is in
  `crates/cmdr-agent/DETAILS.md` § The promise. See `crates/cmdr-agent/CLAUDE.md`
- `crates/cmdr-tools/`: every AI-callable tool, for both callers: the one table, the handlers, the sensitive-content
  gate, and the `cmdr://` resources. Below the app's `mcp/` and `cmdr-agent`; the app answers what it needs in
  `host_wiring/tools/`. It links `tauri` for the pane-driven handlers. See `crates/cmdr-tools/CLAUDE.md`
- `crates/cmdr-ui-state/`: a mirror of what the UI knows, which the tools read: panes, soft dialogs, the archive
  password prompt, and recent listing and write outcomes. See `crates/cmdr-ui-state/CLAUDE.md`
- `crates/cmdr-suggested-ops/`: proposing over `cmdr-main-db`'s spine, below `cmdr-tools`, whose propose tools call it:
  selector resolution against the drive index, the facts about a group's sources, a server card's checks, and the
  pending set's moves. See `crates/cmdr-suggested-ops/CLAUDE.md`
- `crates/cmdr-agent-memory/`: the agent's own notes: a jailed, capped Markdown folder under the app data dir, which
  every Ask Cmdr turn carries. Below `cmdr-tools`, whose memory tools write it, and `cmdr-agent`. See
  `crates/cmdr-agent-memory/CLAUDE.md`
- `crates/cmdr-agent-connect/`: adds, replaces, and removes Cmdr's one entry in the MCP config of Claude, Codex, and
  GitHub Copilot (Cursor once its docs are read), every other byte kept, and builds the `claude mcp` command for Claude
  Code. Nothing calls it yet (#1996). See `crates/cmdr-agent-connect/CLAUDE.md`
- `crates/cmdr-visits/`: which folders the person opened, one `visits-{id}.db` per drive in the data dir: their data, so
  no index owns or deletes it. Reaches the folder scorer as counts. See `crates/cmdr-visits/CLAUDE.md`
- `crates/cmdr-volumes/`: `src/discovery/`, the drives, mounts, cloud folders, and favorites the switcher lists, per OS
  (Linux reads `/proc/mounts` and GVFS). `src/registry/`, the volume registry, `VolumeManager`: volumes by id, their
  mount roots, arrivals, and the git, restic, and archive routes a path can take. The app holds the one instance. See
  `crates/cmdr-volumes/CLAUDE.md`
- `crates/cmdr-network/`: the network's app-side half without the app: the Servers list's rows (`servers_listing.rs`,
  live through `servers_relist.rs`; the saved half is `saved_listing/`), mDNS discovery, share listing (smb2 +
  smbutil/smbclient fallback), mounting (`os_mount/`), the Keychain, the auto-upgrade passes, and the saved-server
  stores and connect wiring SFTP, WebDAV, S3, and NFS share. The app hands it `FromApp` (`network_host.rs`) and turns
  its news into events. See `crates/cmdr-network/CLAUDE.md`
- `crates/cmdr-drives/`: volumes coming and going, above `cmdr-volumes` and `cmdr-network`. `src/platform/` hears the OS
  (macOS's mount observer and `unmount_approver/`, the DiskArbitration approval session that holds every DA-mediated
  unmount while the drive's index lets go; Windows' drive watcher). `src/drive_release/` is the one gate for every index
  stop of a removable drive and every non-root index start. `src/eject/` is Cmdr's own eject, per PHYSICAL disk: the
  flight that gates, stops, and resumes every sibling (`disk_flight.rs`), the guarded unmount tool, and `holders/`, who
  is still using this drive. Beside them, what follows the open listings: the change watches (`src/watcher/`), and the
  git and restic browsers' overlay rows, parked portal and hub, and arming (`src/git/`, `src/restic/`; the routes sit
  with the registry). The app holds the one instance (`drives_host.rs`). See `crates/cmdr-drives/CLAUDE.md`
- `crates/cmdr-state-recovery/`: a state file Cmdr can't read (a recents list, a saved-server list, a database) is set
  aside as a timestamped copy, told once, and never saved over; and a list the person built whose save didn't land. See
  `crates/cmdr-state-recovery/CLAUDE.md`
- `crates/cmdr-secrets/`: server passwords, AI keys, and the license key, in the Keychain (macOS), Credential Manager
  (Windows), or the Secret Service (Linux, else an encrypted file). See `crates/cmdr-secrets/CLAUDE.md`
- `crates/cmdr-os-shell/`: how the system is asked about other apps, below the file tools, icons, drag, and eject: the
  Windows Shell and its COM apartments, the freedesktop MIME database and standard folders, Launch Services, Core
  Foundation property lists, and a child process with a deadline. See `crates/cmdr-os-shell/CLAUDE.md`
- `crates/cmdr-file-tools/`: what a person does with a file beyond copying it: opening it (default app, Cmdr's own
  rules, "Open with", "Send to", F4, a terminal), Finder tags, Share, and what its cloud service offers, with the cloud
  badges in `src/sync_status/`. The menus stay in the app. See `crates/cmdr-file-tools/CLAUDE.md`
- `crates/cmdr-main-db/`: `main.db`, the durable database `cmdr-agent`, `cmdr-tools`, and the app's `ai/` share, below
  all three: the migration ladder, the connections, the consent records, and in `src/proposals/` the proposal spine
  (sweeps, reviewable groups, ops, and the claim transaction that binds an approval to what the user saw). See
  `crates/cmdr-main-db/CLAUDE.md`
- `crates/cmdr-grants/`: who may do what, as pure data and rules: an agent's identity (key, id, label), what a grant
  says (`Allowance`, `Grant`, `GrantSet` and its caps), managed-policy limits and the dialog's defaults, the scope a
  grant or the baseline resolves to (`ResolvedScope::contains`, the lent-class rule), the pending-request state machine,
  and the `GrantStore` seam. No I/O, no clock. The app's `grants/` binds it (the caller's standing, and the stores:
  `grants/store/`, `apps/desktop/src-tauri/src/grants/CLAUDE.md`); the grant book, `admit`, and the dialog arrive in
  #1994's later milestones (`docs/specs/agent-grants-plan.md`). See `crates/cmdr-grants/CLAUDE.md`
- `crates/cmdr-menu/`: the menu bar as data: both platforms' rows, the item ids and their commands, the enabled-state
  fold, and what a click asks for. The desktop's `menu/` builds native menus from it; the browser demo draws the macOS
  bar from it through `cmdr-demo`. See `crates/cmdr-menu/CLAUDE.md`
- `crates/cmdr-local/`: the local disk: `LocalPosixVolume` (the `Volume` over a `std::fs` root on macOS and Linux) and
  its Windows sibling `LocalWindowsVolume`, both under `src/platform/` with the alias `LocalVolume` for this OS's one,
  the `std::fs` reader the watcher reads through too, `rename_local_exclusive` (the one no-replace rename), local volume
  space with the live-space memo, and the mount probes (`filesystem_kind`, the macOS mount table and `statfs`, Linux's
  `/proc/mounts`). It reaches the app through its `VolumeHost` alone. See `crates/cmdr-local/CLAUDE.md`
- `crates/cmdr-operation-log/`: the durable, cross-volume journal of file mutations, the app's first durable DB
  (`operation-log.db`) and the foundation for rollback, indexed name search, and a future undo. Single writer thread, a
  forward-migration ladder (not delete-and-recreate) and retention discipline, interned dir prefixes + per-item rows,
  case folding with no collation (stays `sqlite3`-inspectable), and the rollback PLANNER, which acts through an injected
  runner. One `OperationLog` handle; Cmdr's host is `operation_log_host/`. See `crates/cmdr-operation-log/CLAUDE.md`
- `crates/cmdr-operations/`: the write engine (copy, move, delete, trash, rename, create, zip edits as managed
  operations), behind one `Operations` handle; Cmdr's host is `host_wiring/operations/`. Safety patterns (temp+rename,
  staging, rollback), the shared state machine, the operation manager (queue + lane admission), `OperationEventSink` and
  the per-source outcome it carries, the settle contract, the source-identity binding a reviewed batch may supply
  (`source_binding.rs`), the cross-volume entry routing every transfer goes through (`routing.rs`), and the scan preview
  a confirmed transfer waits on (`scan_preview.rs` / `scan_cache.rs` / `scan_bridge.rs`). See
  `crates/cmdr-operations/CLAUDE.md`
  - `src/host/`: the seams the host answers (volumes, engine-wide facts, own writes, the drive index, pacing, name
    order) and the runtime every op spawns on. See `crates/cmdr-operations/src/host/CLAUDE.md`
  - `tests/backend_suites/`: every SMB, NFS, SFTP, WebDAV, and S3 transfer cell, against the Docker fixtures and with no
    app. See `crates/cmdr-operations/DETAILS.md` § "The backend suites"
  - `src/transfer/`: copy + move pipelines: conflict resolution, the transfer driver, platform copies (`copyfile(3)` /
    `copy_file_range(2)` / chunked); `src/transfer/volume/` is the cross-volume engine (across every volume backend)
    behind a facade module; `volume_outage.rs` waits out a server that dropped (§ "Waiting out a volume that went away"
    in `crates/cmdr-operations/src/transfer/DETAILS.md`), `staged_write*.rs` stages every cross-volume write and lands
    it, settling a landing an outage cut off (§ "File writes are staged", § "A landing the drop cut off"), and
    `leftover_cleanup.rs` finishes a stopped transfer's cleanup in the background
  - `src/in_flight_*.rs`: the persisted leftover ledger (temps, landings, asides, staging folders) and its sweep at
    launch and on a volume's arrival or reconnect. See `crates/cmdr-operations/DETAILS.md` § "What the sweep does with
    each kind"
  - `src/metadata_losses.rs`: the loss note, per-class counters of what a destination couldn't keep, read off each
    backend's `MetadataCaps`. The metadata contract every copy path holds:
    `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Copies keep the source's metadata"
  - `src/delete/`: delete walkers (local, volume, and the volume walker's outage wait), trash, oracle-aware delete
    semantics
- `crates/cmdr-http/`: the one door every HTTP client is built through (`client_builder()`), and the proxy routing
  behind it: loopback and link-local always direct, then the `*_PROXY` variables, then macOS's own verdict per URL
  (manual proxy, bypass list, PAC, WPAD). The app, `cmdr-webdav`, and `cmdr-s3` all build on it, and `clippy.toml`
  refuses a bare reqwest client. See `crates/cmdr-http/CLAUDE.md`
- `crates/cmdr-platform-cfg/`: the named platform cfgs (`cmdr_host`), a build dependency each member's `build.rs` calls
  so the whole workspace asks the platform question in the same words. See `crates/cmdr-platform-cfg/CLAUDE.md`, and
  `docs/guides/platform-seams.md` for the seam shape they serve
- `crates/cmdr-update-trust/`: what makes a macOS update archive a Cmdr release (the installer's extraction plus Cmdr's
  Developer ID code signature), shared by the updater and the release gate binary `cmdr-vet-update`. See
  `crates/cmdr-update-trust/CLAUDE.md`
- `crates/cmdr-update-manifest/`: `latest.json`'s reader and every reader that ever shipped, shared by the updater and
  the release gate binary `cmdr-check-update-manifest`. See `crates/cmdr-update-manifest/CLAUDE.md`
- `crates/cmdr-archive/`: the archive backend — a `Volume` over a zip / tar / 7z / LZH / cab / RAR / `.dmg` / `.iso` /
  `.pkg` / single `.gz` (and kin) file that physically lives on another volume. Browse + extract for every format, plus
  temp+rename WRITES for zip, over a decoupled `Volume`-free reading core (central-directory parse, synthetic tree,
  streaming decompress, Zip Slip defense) and the shared boundary detector its host routes with. The first backend in
  its own crate, so it's the worked example for the next one. See `crates/cmdr-archive/CLAUDE.md`
- `crates/cmdr-sftp/`: everything Cmdr says to an SFTP server. `SftpVolume` over one SSH connection with one SFTP
  channel, on `russh` + `openssh-sftp-client`, plus host-key trust-on-first-use, the four-rung auth ladder, windowed
  read and write paths, and an error policy that puts back the variants SFTP v3 collapses into one catch-all code. The
  app-side halves are the trusted-host-key store, the saved-server list, and the connect wiring
  (`crates/cmdr-network/src/sftp_*.rs`) plus the IPC surface (`apps/desktop/src-tauri/src/commands/sftp.rs`); the crate
  itself asks the app nothing directly. What the frontend calls and what each answer means:
  `crates/cmdr-sftp/DETAILS.md` § "Connecting from the frontend". Its guardrails, the two crate hazards it is shaped
  around, and which side a test lives on: `crates/cmdr-sftp/CLAUDE.md`. Which crate it is built on and why:
  `docs/notes/sftp-crate-evaluation-2026-08-22.md`. Its Docker servers: `apps/desktop/test/sftp-servers/README.md`.
- `crates/cmdr-webdav/`: everything Cmdr says to a WebDAV server (Nextcloud, ownCloud, Synology, Fastmail, a generic
  NAS). `WebdavVolume` over `reqwest` + `quick-xml`: PROPFIND listings, ranged GET reads, one plain PUT per write onto
  the transfer engine's staging temp (the engine's landing MOVE gives it the user's filename), Basic or Digest sign-in
  out of the `CredentialStore` seam, TLS trust from the system roots (no host keys), and a three-valued connection state
  with one unattended re-probe before it asks a person. No watcher, no locks. The app-side halves are the saved-server
  list and the connect wiring (`crates/cmdr-network/src/webdav_*.rs`) plus the IPC surface
  (`apps/desktop/src-tauri/src/commands/webdav.rs`); reconnect and sign-in ride the backend-neutral commands. What the
  frontend calls and what each answer means: `crates/cmdr-webdav/DETAILS.md` § "Connecting from the frontend". Its
  guardrails and which side a test lives on: `crates/cmdr-webdav/CLAUDE.md`. Its Docker servers:
  `apps/desktop/test/webdav-servers/README.md`. What it still owes: GitHub issues
  [#173](https://github.com/getcmdr/cmdr/issues/173)–[#177](https://github.com/getcmdr/cmdr/issues/177).
- `crates/cmdr-s3/`: everything Cmdr says to an S3-compatible object store (AWS, Cloudflare R2, Backblaze B2, Wasabi,
  Hetzner, Google Cloud Storage, DigitalOcean Spaces, any other). Our own SigV4 signer, one request builder per S3 call,
  `quick-xml` parsers and typed `S3Error`s, the provider profiles, a `reqwest` transport, and an `S3Volume` per place (a
  bucket, or the account root that lists them): connect, list, stat, ranged reads, writes to the final key (one PUT or a
  multipart upload, with the unfinished-upload record under the host's state directory), server-side copy within an
  account, folders, delete (one node or a `DeleteObjects` batch), share links, reconnect. A folder or big object renames
  by copy (`Volume::rename_work`), which the app runs as a move (`crates/cmdr-operations/DETAILS.md` § "Renames that run
  as moves"). The app keeps the place list and the connect wiring (`crates/cmdr-network/src/s3_*.rs`), the IPC surface
  (`commands/s3.rs` plus the S3 arm of `commands/servers.rs`), and `s3://` redaction. Cost estimates: the price table
  and estimator in `cost/` (its server copy at `apps/api-server/src/s3-prices/`), wired to the dialogs by
  `apps/desktop/src-tauri/src/s3_costs/CLAUDE.md`. Decisions: `crates/cmdr-s3/DETAILS.md`; guardrails:
  `crates/cmdr-s3/CLAUDE.md`. Its Docker servers: `apps/desktop/test/s3-servers/README.md`.
- `crates/cmdr-nfs/`: everything Cmdr says to an NFSv3 server (QNAP, Synology, TrueNAS, any Linux `knfsd`), through our
  own user-space client, so a `secure` export opens without root or an OS mount. Our own XDR codec and ONC RPC transport
  (pipelined calls, a reserved source port, the silence ladder), MOUNT and portmap, and an `NfsVolume` per export:
  listings, windowed reads, `UNSTABLE` writes vouched for by `COMMIT`, claim-then-rename, folders, delete, and
  reconnect, with no secret anywhere (`AUTH_SYS` sends a uid and a gid, a setting of the place). Change detection is the
  one poll in the app: a `GETATTR` per folder a pane shows, every 3 s. The app keeps the place list and the connect
  wiring (`crates/cmdr-network/src/nfs_*.rs`) plus the add form's two questions (`commands/nfs.rs`: the export list and
  the uid guess). Decisions: `crates/cmdr-nfs/DETAILS.md`; guardrails: `crates/cmdr-nfs/CLAUDE.md`. Its Docker server:
  `apps/desktop/test/nfs-servers/README.md`.
- `crates/cmdr-adb/`: everything Cmdr says to an Android device over ADB. `AdbVolume` per attached device, rooted at the
  device's real `/`, spoken to the ADB server on loopback (the sync service for stat, list, and transfers, `shell,v2`
  for the verbs it lacks, `host:track-devices` for hotplug), with a typed errno-based error policy and a fake ADB server
  for its suites. The device-side twin of `cmdr-sftp`; the app-side half (tracker task, device provider, lazy connect,
  eject, IPC) is `apps/desktop/src-tauri/src/adb/`. Wire contract, `Volume` answers, and gaps:
  `crates/cmdr-adb/DETAILS.md`; guardrails: `crates/cmdr-adb/CLAUDE.md`
- `crates/cmdr-mtp/`: everything Cmdr says to an Android phone or a PTP camera over USB. Device discovery, the
  per-device PTP session layer (path ↔ handle caches, the priority gate, the interrupt-endpoint event loop, and the
  session-reset recovery a screen lock triggers), `MtpVolume` over one storage area, and the fixture-backed virtual
  device the E2E lane and a dev session drive. The app-side half (hotplug policy, the frontend events, the registrar
  wiring, ptpcamerad) is `apps/desktop/src-tauri/src/mtp/`. Where the boundary runs and which side a test lives on:
  `crates/cmdr-mtp/DETAILS.md`; the wire guardrails that keep a dropped future from wedging a phone:
  `crates/cmdr-mtp/CLAUDE.md` and `crates/cmdr-mtp/src/connection/CLAUDE.md`
- `crates/cmdr-git/`: everything Cmdr knows about a git repository. Repo discovery and info for the breadcrumb chip, the
  cached per-entry status walk behind the status column, the per-repo `.git/*` watcher (reporting a typed snapshot
  through a `GitStateSink`, never to a window), and `GitPortalVolume`, the read-only `Volume` that turns `.git`'s
  branches, tags, commits, stash, worktrees, and submodules into browsable trees a copy can stream out of. The app-side
  half (the route, the `.git/` listing overlay, the toggle, the `git-state-changed` event) is
  `crates/cmdr-drives/src/git/`. Where the boundary runs, the capped surface, and every decision:
  `crates/cmdr-git/DETAILS.md`; guardrails: `crates/cmdr-git/CLAUDE.md`
- `crates/cmdr-restic/`: browsing a restic backup repository wherever it lives (#422). `ResticVolume`, the read-only
  view of a repo's snapshots at `<repo>/Browse snapshots`, over a parked hub that holds passwords, indexes, and which
  folders are repos; `rustic_core` reads the repo through its parent `Volume`, every write refused. The app-side half
  (the route, the `Browse snapshots` listing overlay, the write guards) is `crates/cmdr-drives/src/restic/`; the pane
  kind and index progress are `apps/desktop/src/lib/file-explorer/restic/`. Guardrails: `crates/cmdr-restic/CLAUDE.md`
- `crates/cmdr-smb/`: everything Cmdr says to an SMB server. `SmbVolume` over a live smb2 session, with its change
  watcher, reconnect state machine, and refcounted scan-connection pool, plus the protocol layer under it (address
  building, `smb2::Error` classification, the share-listing vocabulary). The second backend in its own crate; what
  belongs on each side of the boundary, and why: `crates/cmdr-smb/CLAUDE.md`. SMB names are opaque bytes: server paths
  go out as listed, a foreign path resolves once where it enters, new names go out composed
  (`crates/cmdr-smb/DETAILS.md` § "SMB names are opaque bytes")
- `crates/cmdr-index/`: the index — everything Cmdr knows about what's on a volume, what's inside its images, and which
  of its folders matter — behind one `Index` handle the host builds and holds. Tauri-free: everything it needs from an
  application arrives through the traits in `host/`, and everything it reports leaves through an `EventSink`. Three
  subsystems inside, each with its own docs. Crate-level rules and the public surface: `crates/cmdr-index/CLAUDE.md`
  - `indexing/`: background drive indexing (SQLite, a guarded parallel walker, FSEvents), recursive directory sizes. A
    volume's FIRST index arrives in phases, in the order its owner cares about, add-only so a quit loses nothing
    (`crates/cmdr-index/src/indexing/lifecycle/phases/CLAUDE.md`); a completed one replays or rescans as before.
    Per-volume registry (one index DB per drive, not just local) with a per-volume freshness model (Fresh/Stale/gray);
    SMB and MTP drives index too and stay live via smb2 `CHANGE_NOTIFY` / PTP events, with an "admittedly stale" model
    on launch and disconnect; a phone over ADB indexes with no live watch, so it reads Stale between rescans. See
    `crates/cmdr-index/src/indexing/CLAUDE.md`
  - `importance/`: Deterministic folder-importance scoring (pure `scorer/`: values-in/score-out `Weights` + explain
    breakdown) that expensive features (agent, media-ML enrichment) consume. A read-consumer of `indexing/`, sibling to
    `search/`, with its own per-volume weights store in the cache dir, handed the visit counts by the host, a
    multi-volume kind-aware scheduler (Local + SMB scored, MTP excluded) that recomputes on scan completion (full) and
    on live listing changes (incremental) — both driven by a neutral lifecycle bus in `indexing/` — and the consumable
    `ImportanceIndex` read API consumers reach it through (queryable even for an unmounted volume). See its
    `crates/cmdr-index/src/importance/CLAUDE.md`
  - `media_index/`: Image-ML enrichment — makes a volume's images searchable by their content (OCR text, Vision scene/
    object tags, image-similarity "find similar" via feature-print embeddings, and natural-language semantic search via
    an on-demand on-device CLIP model — `clip/`, macOS Core ML, a SEPARATE vector space with independent two-part
    staleness). A read-consumer of `indexing/`, ported from `importance/`, with its own per-volume disposable `media.db`
    (path-keyed, FTS5 OCR + tags, structured tags, and a brute-force cosine vector store over feature-print embeddings),
    a scheduler that enriches on the lifecycle-bus scan-completion edge, importance-prioritized (high-importance folders
    first, below the settings slider threshold deferred, with "always index" overrides + a per-folder privacy exclude),
    inference behind a `VisionBackend` seam (real objc2-vision OCR + classify + feature print, a fake for tests),
    deletion-driven GC gated on a completed scan, and the consumable `MediaIndex` read API (OCR/tag search +
    find-similar, offline after unmount). Enriches local volumes plus opt-in network (SMB) volumes conservatively
    (priority-gated via `priority/`, bandwidth-bounded byte-fetch through the app's own smb2 session for Direct volumes
    with an OS-mount fallback; disconnect pauses without losing coverage; MTP never background-sweeps). Off by default.
    See its `crates/cmdr-index/src/media_index/CLAUDE.md`; faces are GitHub
    [#223](https://github.com/getcmdr/cmdr/issues/223) and [#224](https://github.com/getcmdr/cmdr/issues/224), captions
    [#225](https://github.com/getcmdr/cmdr/issues/225)
- `crates/index-query/`: developer CLI that queries the index DB with the `platform_case` collation `sqlite3` can't
  supply, plus the three importance measurement binaries. Depends on `cmdr-index` alone. See
  `docs/tooling/index-query.md`
- `crates/operation-log-dump/`: developer CLI that renders `operation-log.db` through the log's own read functions.
  Depends on `cmdr-operation-log` alone
- `crates/fsevent-stream/`: `cmdr-fsevent-stream`, our fork of the dead upstream FSEvents stream crate, giving the drive
  watcher event IDs and `sinceWhen` replay, and the panes' per-listing watch every event (lost-history flags anchored
  above the folder included). macOS-only. See `crates/fsevent-stream/CLAUDE.md`
- `fuzz/` (repo root, outside the workspace): libFuzzer targets for the parsers that read bytes someone else chose (ADB,
  WebDAV, S3, archives, PDF, image headers), plus `write_sequences`, generated write-engine sequences judged by the
  safety oracle (`crates/cmdr-operations/src/fuzzing/CLAUDE.md`), reached through each crate's `fuzzing` feature. Run by
  `pnpm check fuzz` and the slow CI lane. See `fuzz/CLAUDE.md`

## Other apps

- `apps/analytics-dashboard/`: Private SvelteKit dashboard, a Cloudflare Worker with static assets. Aggregates Umami, CF
  Analytics Engine, Paddle, PostHog, GitHub metrics, and carries the `/licenses` ledger view and the `?r=` code editor
- `apps/api-server/`: Cloudflare Worker + Hono, split into four documented areas — `src/licensing/` (Paddle, keys),
  `src/telemetry/` (crash/heartbeat/download/update-check, error reports, feedback), `src/website/` (beta signup, blog
  likes, `?r=` codes), and `src/admin/` (the dashboard's aggregations)
- `apps/website/`: getcmdr.com marketing site (Astro + Tailwind v4), including the dev-only `/dev/blog` Markdown editor
  for drafting posts
- `apps/website/public/hero/`: Hero illustration assets (frame + pane cutouts, dark/light)
- Homebrew: the official `cmdr` cask lives in `Homebrew/homebrew-cask`, outside this repo
  (`docs/guides/homebrew-cask.md`)
- `apps/desktop/packaging/group-policy/`: the Windows Group Policy and Intune template (ADMX/ADML), generated by
  `scripts/group-policy/` from the managed-policy definition. See `apps/desktop/packaging/group-policy/CLAUDE.md`
- `scripts/check/`: Go unified check runner (~140 checks, parallel with dependency graph)
- `.github/workflows/`: CI, plus the release: `release.yml` takes the `v*` tag and calls the reusable
  `release-pipeline.yml`, which builds, signs, and publishes. See `tooling/ci.md` and `guides/releasing.md`
- `scripts/release-assets/`: the release asset manifest (one row per published file) that the release jobs, the release
  tools, and `latest.json` derive from, plus a dry run of the release jobs. See `scripts/release-assets/CLAUDE.md`

## Search

Whole-drive file search powered by the index DB. The search index lazy-loads all entries into memory (~600 MB for 5M
files), scans them with rayon in parallel, returns results by recency, and drops after an idle timeout. Backend: the
Tauri-free core in `crates/cmdr-search/` (engine, matcher, ranking, arena, the seam, and a live run's reporting), hosted
by `src-tauri/src/search/` (routing, the SQL-backed `IndexSource`, arena loading and lifecycle, the live walk and what
it keeps in memory, history), with AI query translation in `cmdr_search::translate` (hosted by
`apps/desktop/src-tauri/src/search/ai.rs`). The browser demo runs the same core over its in-memory tree
(`crates/cmdr-demo/DETAILS.md` § Search). The dialog is the first `query-ui` consumer; "Open in pane" hands off to a
frontend-only virtual `search-results` volume (snapshot store, refcounted). Full detail:
`src-tauri/src/search/CLAUDE.md` and `apps/desktop/src/lib/search/CLAUDE.md`.

## Cross-cutting patterns

For detailed architecture patterns (data flow, navigation lifecycle, listing lifecycle, concurrency guards,
cancellation, volume mount/unmount, error recovery, persistence), see `architecture-patterns.md`. Read the relevant
section when working on navigation, file operations, or volumes.

### Platform constraints

The Rust backend's cross-cutting filesystem and IPC guardrails (synchronous commands block the IPC handler thread;
network-mount syscalls block 30-120s; the two-layer timeout defense; no rayon for macOS-framework calls) are must-knows
for backend work and live in `apps/desktop/src-tauri/CLAUDE.md` § Platform constraints.

### macOS specifics

- **Full Disk Access**: probed to detect grant state and to register Cmdr in the System Settings list (the two are
  separate jobs, and registration is macOS-version-dependent). The full mechanism lives in one place: the module doc of
  `src-tauri/src/permissions/platform/macos.rs`. Prompt on first launch. See `permissions/` and
  `apps/desktop/src/lib/onboarding/CLAUDE.md`.
- **Keychain**: stores network credentials and trial state. Uses `security-framework` crate.
- **copyfile(3)**: preserves xattrs, ACLs, resource forks. `COPYFILE_CLONE` for instant APFS clones.
- **ptpcamerad**: auto-claims USB devices. MTP shows workaround dialog with Terminal command.
- **File Provider integration**: `crates/cmdr-file-tools/src/cloud_actions.rs` evicts / downloads on iCloud Drive only
  (the `FileManager` ubiquity APIs). `crates/cmdr-file-tools/src/file_provider_actions/` offers every provider's own
  custom actions (Dropbox, Google Drive, MacDroid, …) in the file context menu through FileProvider.framework's private
  host API. `crates/cmdr-file-tools/src/open_with.rs` uses `NSWorkspace.URLsForApplicationsToOpenURL:` for "Open with"
  candidates. These descend into `fileproviderd` XPC for cloud-stub files, which can blow rayon's 2 MB worker stack, so
  they stay on dedicated 8 MB-stack OS threads. The Services menu (Quick Actions, third-party action extensions) is
  wired via `PredefinedMenuItem::services` in the `cmdr` app menu.

### Dev mode

- `pnpm dev` at repo root for hot-reloading Tauri app
- `pnpm dev --worktree <slug>` for a per-worktree isolated session (separate data dir, ports, Dock label)
- License mock via `CMDR_MOCK_LICENSE=commercial`
- MCP servers bind ephemeral ports on `127.0.0.1`; the actual port lives in `<CMDR_DATA_DIR>/mcp.port` and
  `<CMDR_DATA_DIR>/tauri-mcp.port`. `CMDR_MCP_PORT` still pins the Cmdr MCP server for clients that prefer that. See
  `tooling/instance-isolation.md` for the per-resource breakdown
- `withGlobalTauri: true` in dev mode (security risk if loading remote content)

### Checker script

Go-based unified runner (`scripts/check/`). Parallel execution with dependency graph. Coverage: 70% threshold enforced,
`coverage-allowlist.json` exempts Tauri/DOM-dependent files.

## Diagnostics

Two pipelines report what went wrong on a user's machine, both redacting payloads through the shared `redact/` module
first (see `security.md` for the privacy posture):

- **Crash reporter** (`crash_reporter/`): captures panics + signals, persists a report to disk, and offers to send it on
  the next launch. Targets `POST /crash-report`. A panic the app SURVIVES also goes out in the same session, through the
  error reporter's Flow B; the split is in `apps/desktop/src-tauri/src/crash_reporter/DETAILS.md`.
- **Error reporter** (`error_reporter/` + `error-reporter/`): everything else (MTP weirdness, network glitches, generic
  failures), user-initiated (**Help > Send error report…**) or auto-send opt-in. Bundles a redacted debug-log tail,
  uploads to R2 via `POST /error-report`, and returns a short `ERR-XXXXX` ID; the API server files it on the private
  reports board and mails it in its three-hour digest.

Detail in the colocated `CLAUDE.md` files.

A running app answers memory questions itself through the `memory_diagnostics` MCP tool
(`docs/tooling/memory-debugging.md`), and per-thread CPU and wakeups through `cpu_diagnostics` (`docs/tooling/mcp.md`).
Every resource-use investigation (idle CPU, RAM, wakeups, threads), the current baseline, and the open follow-ups are in
`docs/notes/performance/README.md`.

## Acquisition analytics / `?r=` tracking

Spans four surfaces. A short `?r=<code>` on a link expands to `utm_source` (+ `utm_medium`) client-side before analytics
runs, so downloads attribute to a channel without a consent banner:

- **api-server** (`apps/api-server/`): KV store for the code map + validation (`src/website/`) and the `/admin/funnel`
  aggregation (`src/admin/`). Serves `GET /r-codes.json` (edge-cached) and `/admin/r-codes` CRUD. See
  `apps/api-server/src/website/CLAUDE.md`.
- **website** (`apps/website/`) and the personal **blog** (separate repo, `~/projects-git/vdavid/blog`): client-side
  `?r=` expansion, with the logic mirrored (pure module + an inline copy that must run before deferred analytics). See
  `apps/website/CLAUDE.md` § Analytics.
- **analytics-dashboard** (`apps/analytics-dashboard/`): reads the admin endpoints (`/admin/funnel`, `/admin/r-codes`)
  and is where David edits codes day to day.

**Shared invariant:** the code/UTM charset is the cross-repo attribution contract. The download `ref` sanitizer keeps
`[a-z0-9._:-]`; the link-code/UTM sanitizer keeps `[a-z0-9._-]`. Every surface's sanitizer must normalize identically,
or a stored value and a pass-through value diverge and attribution corrupts. The api-server is the source of truth and
re-sanitizes; clients sanitize to reject bad input before a round-trip.

## Security

- `threat-model.md`: the whole-app view: assets, actors, trust boundaries with their mitigations, and the ranked
  residual risks
- `security.md`: the per-area mechanisms the threat model points to (entitlements, redaction, cloud AI egress, keys)
- `open-source-policy.md`: the public open source program (OpenChain license compliance and security assurance): policy,
  procedures, roles, and the requirement map. Human-facing, so David reviews its wording

## Tooling and infrastructure

Dev workflow docs and external service references. All in `docs/tooling/`.

### Dev workflow

- `tooling/logging.md`: Unified logging, `RUST_LOG` recipes for every subsystem
- `tooling/testing.md`: Testing tools inventory (Rust, Vitest, Playwright, Linux E2E, Docker SMB)
- `tooling/mcp.md`: MCP servers (`cmdr`, `tauri`) for agent-driven app testing
- `tooling/instance-isolation.md`: `CMDR_INSTANCE_ID` primer: per-resource isolation for parallel dev / E2E
- `tooling/css-health-checks.md`: Stylelint + Go-based unused CSS checker
- `tooling/git-hooks.md`: the `pre-commit` and `pre-push` hooks that apply `oxfmt`, `rustfmt`, and `gofmt` automatically
- `tooling/index-query.md`: `index_query`: query index DB with `platform_case` collation (`sqlite3` can't)

The check runner and E2E testing docs live colocated with their code:

- Check runner: `scripts/check/CLAUDE.md`
- Check authoring conventions (write a new check, registry, helpers): `scripts/check/checks/CLAUDE.md`
- E2E overview (all suites, fixtures): `apps/desktop/test/CLAUDE.md`
- Playwright E2E (tauri-playwright, cross-platform): `apps/desktop/test/e2e-playwright/CLAUDE.md`
- Linux E2E (Docker, VNC, legacy): `apps/desktop/test/e2e-linux/CLAUDE.md`

### Dependency management

[Renovate](https://docs.renovatebot.com/) (`renovate.json` in repo root) tracks every dependency (npm, Cargo, Go) and
automerges every lane on green CI, merging through its bypass of the approval rule.
`.github/workflows/renovate-finisher.yml` commits back what a bump leaves stale (the third-party notices, the fuzz lock,
formatting), so lockfile bumps go green unattended. The self-update path (every Tauri update, and majors of the
updater's trust chain) waits for dashboard approval; red PRs wait for a human or the weekly, user-level
`/weekly-upgrades` pass. A weekly lock file maintenance PR refreshes transitive deps (age-gated).
`guides/update-dependencies.md` has the procedure and the full rationale. For adding deps by hand, see
[add an npm dependency](guides/add-npm-dependency.md), [add a Rust crate](guides/add-rust-dependency.md), and
[update dependencies](guides/update-dependencies.md).

### External services

- `tooling/hetzner-vps.md`: Production VPS: SSH access, layout, deploy commands
- `tooling/umami.md`: Website analytics: API access, DB queries, troubleshooting
- `tooling/cloudflare.md`: Cmdr zones, workers, Pages, D1 telemetry
- `tooling/posthog.md`: Cmdr project ID and settings
- `tooling/monitoring.md`: UptimeRobot: uptime checks, alerts
- `tooling/analytics-dashboard.md`: Private dashboard at `analdash.getcmdr.com` aggregating metrics for the maintainer
- `tooling/remark42.md`: Self-hosted comments engine for the website (Docker on the Hetzner VPS)
- `tooling/listmonk.md`: Mailing-list manager: the Cmdr beta-tester double-opt-in list and the `/beta-signup` wiring
- `tooling/discord.md`: Community Discord: read-only bot access (tested cURLs) for summarizing channel activity
- `tooling/feedback-and-error-digest.md`: Read in-app feedback (D1) and error-report bundles (R2) straight from the
  source, behind the `/feedback-and-error-digest-from-app` command
- Paddle (payments): `guides/test-purchase-flow.md` walks the sandbox buy-and-activate test end to end

ONLY do read-only operations with these services unless specifically asked to make changes.
