# cmdr-file-tools

What a person does with a file beyond copying it: open it (default app, Cmdr's own rules, F4, "Open with", "Send to",
terminal), tag it, share it, and ask its cloud service about it. No `tauri`; the menus and events are the app's.

- One module per tool, one line each in `DETAILS.md` § Module map. Per-OS work sits in each one's `platform/`.
- `from_app.rs`: what the app hands over at launch. `src/sync_status/` (cloud badges) has its own docs.

## Must-knows

- **Read `from_app()` only in a function the app calls**, and pass on what's below as arguments. A test in the app that
  reaches a tool calls `host_wiring::file_tools::connect()` first, or it panics saying so.
- **Every launch records in `open_mock` under `playwright-e2e`**, ❌ never starts an app there.
- **Log lines name their target**: filters and past reports know them.
- **Tag writes touch ONLY `_kMDItemUserTags`** (`FinderInfo` holds folder icons), as **binary** plist, through the
  volume (`tags_io`), merging via `read_for_merge`. **Clearing writes the empty array, ❌ never deletes**: a QNAP keeps
  what it's told to delete. § "Finder tags".
- **Never call macOS frameworks from rayon or any constrained-stack pool**: FileProvider XPC blows the 2 MB stack and
  can block forever. Use pooled, hard-capped 8 MB OS threads (`framework_pool.rs`). § "Threading".
- **"Open terminal here" probes known apps, ❌ never scans a folder.** Windows: the folder is the working directory, ❌
  never argv (`wt` splits on `;`). § "Open terminal here".
- **F4's editors come from LaunchServices' editor-ROLE plain-text query** (`text_editor/`): ❌ never the UTI crate
  (10.15 floor) or a made-up `.txt` URL (no apps). § "Text editor".
- **Windows' Open with and F4 use the Shell's `IAssocHandler`s** (`shell_handlers_windows.rs`): `app_path` holds the
  handler's id, ❌ not a file; files go as a data object, ❌ never a command line. § "Open with on Windows".
- **`cloud_actions.rs` is iCloud Drive only**, gated by `CloudProvider::supports_eviction`; the cross-provider-looking
  `NSFileProviderManager` methods need the bundled extension. Don't widen it. Provider identity lives once, in
  `cmdr_fs::cloud_provider`, which the volume switcher reads too.
- **Google Drive (`google_drive/`), three ❌:** never gate on a path prefix (mirror mode keeps real files outside
  `~/Library/CloudStorage` with no xattr: gate on a resolved item ID); never resolve a mirrored file by NAME; never read
  a mirror `stable_id` from the stream-mode `metadata_sqlite_db` (different id space). Read-only; every failure means no
  menu item, since a wrong link points at someone else's file. § "Mirror mode".

The public surface is capped (`index-crate-isolation`): argue a new item in `DETAILS.md` first. Read `DETAILS.md` before
any non-trivial work here.
