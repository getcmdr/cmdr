# Themes (Rust host): details

Read this before any non-trivial work here. The app side of custom themes (#1632). The pure half, the payload's shape,
and the feature's design decisions: `crates/cmdr-theme/DETAILS.md`.

## The selection

`theme.active` (registry: `lib/settings/definitions/appearance.ts`) holds `cmdr` (the house look, the default), a
built-in id (`retro-blue`, `classic-gray`), or `file:<name>.toml`. `Selection::parse` never fails:

- An id this build doesn't know (a newer built-in synced from another Mac, a typo) is `UnknownBuiltIn`: the house look,
  with that problem on the status line.
- A `file:` name must be one bare `*.toml` component: no `/`, `\`, `:` (a Windows drive or stream), NUL, `.`, or `..`.
  Anything else is `BadFileName`, which reports `NotAFile`.

Rust reads the value from `settings.json` through `managed_policy::overlay` (`selection::stored_value`), at launch
(`init`, off the main thread) and whenever `settings::store_watch` says `theme.active` moved
(`FreshKeyMove::ActiveTheme`, routed in `lib.rs`), and again on every policy change. All three read on
`spawn_blocking`, never on the caller's thread (the settings watcher's would stall every later settings move behind a
slow theme read). Each read publishes: it stores the theme for `get_active_theme`'s timeout fallback and emits `cmdr-theme-changed` to every window.

## Finding the file

`folder::locate` (themes folder: `<data>/themes`, from `config::resolved_app_data_dir`, so `CMDR_DATA_DIR` isolates dev
and E2E):

- The folder and the file are canonicalized with `dunce` (no `\\?\` prefix on Windows; one spelling for macOS' `/tmp` and
  `/private/tmp`), and the file's canonical parent must BE the canonical folder.
- A symlink the user placed in the folder is followed wherever it points (the target must be a regular file).
- Exact name first; then a name that differs only in case. macOS and Windows file systems fold case themselves; the
  fallback is for case-sensitive volumes (Linux, a case-sensitive APFS), where an exact match always wins.
- Outcomes: `FolderMissing`, `Missing` (a dangling symlink too), `NotAFile`.

## Reading it

`read::read_source`: open once, check the handle's metadata (a regular file, ≤256,000 bytes, `TooLarge` past it;
decimal on purpose, so the problem reads "256 kB": the frontend names the cap with `formatRoundSize(…, 'si')` whatever
the size setting, where `formatByteSize` gave "262.14 kB" for 256 KiB), read at most the cap plus one byte, drop a UTF-8 byte order mark (Windows editors write one; TOML refuses it), refuse blank text
(`EmptyFile`) and non-UTF-8 (`NotText`). Permission and other open failures are `Unreadable`.

**The one retry** (`read_with_retry`): a read that looks caught mid-save gets one more try after 150 ms (the watcher's
debounce): an empty file, broken UTF-8, a file renamed away for a moment (vim's `backupcopy=no`), a Windows sharing or
lock violation (`OsErrorClass::InUseByAnotherApp`), or a parse with a `SyntaxProblem` (a file cut off mid-write). A bad
value isn't a save in progress, so it reports at once.

## The last good theme

The newest MERGE that applied for the current selection, in memory and in `<data>/themes-last-good.json`
(`{ version, selection, theme }`, written through `private_file::write_atomically`). `last_good::merge`:

- A key that failed keeps its last good value, where it failed: a top-level color in each mode whose own section doesn't
  set it, a section's color in that mode, a font in the fonts, `appearance` as itself. No last good value: it's left out,
  so it derives (completion's house fill covers a failed `background`).
- A top-level color that failed keeps both modes present, as it would have had it parsed (a `[dark]`-only file whose one
  top-level color has a typo stays a two-mode theme).
- A syntax slip or a failed `extends`: every last good value the merge lacks stays, modes included, since the file may
  have said them in the part that didn't parse.
- A file that doesn't read at all keeps the whole last good theme; the payload then carries no parse (`statuses` and
  `problems` empty) and `ActiveTheme.problems` says why.

Decision/Why the persisted copy is a theme FILE (`ResolvedTheme::to_toml`) rather than a payload: it's re-validated on
load by the same parser, so a key-table or grammar change drops stale values instead of painting them, and the merge
needs the theme's own values (a payload has the house fill and the picks mixed in).

Scope: the last good belongs to one selection (exact value). Selecting the house look, a built-in, or an unknown id
clears it; another file overwrites it on its first good read. A missing file at launch paints its persisted last good
(`MissingAtStartup`), else the house look (the `settings.json`-synced-from-another-Mac case). The first read of a session
is the startup read; a later missing file is `FileMissing`.

## The wire

- `ActiveTheme` (`get_active_theme`, `reload_theme`, the event): `selection`, `payload` (`None` = the house look),
  `problems` (the host's: file-level), `accentOverridden`, `appearanceOverridden`. The payload's own `statuses` and
  `problems` are the latest parse's. Decision/Why the event is `cmdr-theme-changed` (`CmdrThemeChanged`): a theme
  carries fonts too, so not "color"; `-changed` matches the repo's events; and the `cmdr-` prefix keeps it apart from
  Tauri's own `tauri://theme-changed` (the OS appearance).
- `ThemeList` (`list_themes`): the house look, the built-ins, then up to 200 `*.toml` files sorted by name ignoring case
  (dotfiles skipped), each with its TOML `name`, its file name, `showFileName` when another entry shares the name (a
  built-in included), a built-in's typed id (`builtIn`, so the frontend names it in the user's language), and `clean`
  / `problems` / `unreadable` (a reserved-key note doesn't count). Past 200:
  `TooManyFiles`. A missing folder lists nothing: it's created on demand.
- `create_starter_theme` → `{ path, selection }`: `my-theme.toml`, then `my-theme-2.toml`, …, at the painting theme's
  values. Written to a temp sibling, then claimed with a hard link (fails rather than replace); a file system without
  hard links falls back to an exclusive create. Selecting it is the caller's move.
- `open_themes_folder` creates the folder and returns its path for the caller to show (in a pane, like the agent's memory
  folder). `ThemeFolderError`: `unwritable`, `timedOut`.
- `set_theme_support({ colorMix, forcedColors })` and `set_window_material(label, opaque, fill)`: fire-and-forget
  reports.
- File work runs under `blocking_with_timeout` (5 s); a timeout answers with the last published theme.
- The demo answers the house look and a house-only list, and leaves the two folder commands out
  (`lib/demo/coverage.ts`).

## Policy

`theme.active` reads through `managed_policy::overlay` like any lockable setting. `PolicyPins` (from `locked_settings`'
ids) marks a theme's `accent` overridden when `appearance.appColor` is pinned and the theme sets one, and its forcing
`appearance` overridden when `theme.mode` is pinned. The frontend's appearance applier and accent source give the policy
precedence, and Rust's own fill mode (`ThemeHost::mode`) reads an overridden `appearance` as `system`, like
`theme.ts::effectiveAppearance`, so the native fill matches the page. No MDM key pins any of the three, and none is
planned (decided; `managed_policy/DETAILS.md` § Key catalog): the policy only restricts, and a key that FORCES a look
would be a new kind. The marks are there so one needs no theme work.

## Native fills

`fill::Fills` plans; `mod.rs::paint` sets `set_background_color` after the lock is released.

- Opaque windows only: `main`, `shortcuts`, `viewer-*`, `compare-*`, and a glass window (Settings, the queue, Debug) only
  when its opener reports it opened opaque. A fill on a glass window would cover its material.
- Owner: the opener sets the CREATION fill and reports it with the hex it used (`set_window_material`, `None` for the
  house fill); Rust records that as reported, never its own current fill, and repaints at once (`refill`), then every
  later change. Decision/Why: the opener reads its fill from the frontend, which can trail Rust by a theme change
  between the read and the report; recording Rust's fill would mark a stale window as current and leave it wrong until
  the next change. A malformed hex counts as the house fill. Rust never touches a window that never showed a theme fill
  (the house look moves nothing); a themed window going back to the house look gets the house `background` (`#ffffff` / `#1e1e1e`).
- No fills until the main window's first `set_theme_support`; while forced colors are on or `color-mix()` is missing,
  the target is the house look. A theme with no payload for the current mode is the house look there.
- The mode: the theme's forced `appearance` (unless a policy pin overrides it), else the main window's
  (`Window::theme`). A scheme flip (`WindowEvent::ThemeChanged` on `main`) repaints (`on_scheme_changed`).
- Rust never sets the app's appearance itself (no `AppHandle::set_theme`): the frontend's appearance applier owns
  `setTheme` (`apps/desktop/src/lib/theme/DETAILS.md` § What other modules read), and a second caller would race it.
- Closed windows drop out of the plan by label (it only keeps open ones), so a reused label starts fresh.

Decision/Why the threading rule: `Window::theme` blocks until the main thread answers, and a window-event handler runs
ON the main thread, so a handler taking the host's lock while a reader holds it and asks `theme()` would deadlock. So
getters run before the lock, painting after it, and main-thread hooks only spawn.

## The watcher

`watch.rs`. Lifecycle: every `read` and every `set_theme_support` change asks `ThemeHost::watch_spec` what to watch and
hands it to the `WATCH` slot (`Watching::follow`), which keeps a matching watch, else stops it and starts the new one.
A watch exists only while a `file:` selection names a file in an existing themes folder and the main window reported
`color-mix()` support. Unknown support, no `color-mix()`, the house look, a built-in, and a missing folder (the
`settings.json`-synced-from-another-Mac case) all mean none; selecting the file again, or "Reload theme", after the
folder appears starts one. Forced colors don't stop it: the frontend only pauses the theme, and the author's saves
should be current when they end. A file still missing (but its folder there) is watched, so it's picked up when it
appears. Quit stops it (`app_lifecycle::stop_background_services`).

- **What's watched**: the themes FOLDER, non-recursively (editors save through temp + rename, which replaces the
  file), with `notify-debouncer-full` at 150 ms (`DEBOUNCE`, also the read retry's wait). A symlinked selection adds its
  canonical target's folder. Events count when they name the selected file or the symlink's target, by file name
  ignoring case on every OS (FSEvents may spell the folder `/private/tmp` for `/tmp`; an extra re-stat costs a stat).
  Access events never count (the read opens the file, and inotify reports opens to whoever asks; this watch doesn't).
  The watched folders' own names count too: when a folder is replaced whole, the debouncer drops what it held for the
  files in it, and the folder's own event is all there is.
- **Overflow**: an event with no paths or the rescan flag (FSEvents `MustScanSubDirs`, inotify `IN_Q_OVERFLOW`, a
  `ReadDirectoryChangesW` overflow), or a watcher error, means "re-stat".
- **The worker**: the debouncer's callback only classifies and forwards to the watch's own thread (`theme-watch`),
  which re-stats: a fingerprint (file id through links, size, mtime) that differs from the last look → `Changed` → a
  full re-read through `read`, which publishes. An unchanged fingerprint reports nothing, so a save burst (temp write,
  rename, attribute change) is one reload however the OS splits it into batches.
- **The grace**: a missing file gets `GRACE` (1 s) before it's gone, ending early when an event brings it back (vim
  with `backupcopy=no` renames the original away and writes a new one). Still missing: `Gone`, and the re-read finds it
  missing (`FileMissing`, keeping the last good theme). If a `.toml` named in the bursts since the last look is the same
  file (same file id) in the themes folder, it's `Renamed`, and the re-read marks `FileRenamed { new_name }` instead
  (status line only, the selection doesn't follow). A file already missing at the last look says nothing new.
- **Reactivation**: every main-window focus re-stats once (`on_app_focused`), since events can be lost across sleep. A
  stat is cheap enough that "after a while away" needs no clock. Unverified: that a sleep with Cmdr frontmost always
  ends in a focus event (a locked screen makes `loginwindow` active, so it should); a missed one waits for the next save.
- **Threading**: the slot is taken under the host's lock (order: host, then `WATCH`), so two reads can't arm out of
  order; the focus re-stat and quit take `WATCH` alone. Dropping a watch never waits (the debouncer's stop is
  non-blocking, and the worker ends when its channel disconnects), so a re-read on the worker that replaces its own
  watch is safe; a flag keeps a stopped watch's worker from reporting.
- **Per OS**: `watch_tests.rs` drives real FSEvents (macOS) and inotify (`desktop-rust-tests-linux`) for each save
  shape, and scripted batches for overflow, case variants, and reactivation. `ReadDirectoryChangesW` is covered only by
  a real-Windows run (`docs/notes/windows-port/`); note it holds the folder open, so the themes folder can't be renamed
  while watched.

## Tests

`host_tests.rs` (selection, last good across reads and relaunches, the startup and mid-session missing file, policy
marks, support gating, forced colors, one-mode fills, the hand-off) plus each file's own unit tests. The watcher:
`watch_tests.rs`. Windows paths: the `\\?\` containment case runs in `folder.rs` under `cfg(windows)` (compiled by
`clippy-windows`, run only on a real Windows machine, `docs/notes/windows-port/`).
