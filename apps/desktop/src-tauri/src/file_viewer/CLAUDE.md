# File viewer host (Rust backend)

The app's host for the viewer, whose core is `crates/cmdr-viewer` (read its `CLAUDE.md` first). Frontend: the
[route shell](../../../src/routes/viewer/CLAUDE.md) and [FE primitives](../../../src/lib/file-viewer/CLAUDE.md).

## Module map

- `app_host.rs`: the app's one `Viewer` (`app_viewer()`) and its answers to the core's seams. `events.rs`: the Tauri
  events for the core's facts. `mod.rs` re-exports the core.
- `media_protocol.rs`: the `cmdr-media://` scheme, over the core's `media_serve.rs`. `materialize.rs` (+
  `materialize_stream.rs`): pulling a file the OS can't open into a bounded temp, reused by "Open with"
  (`open_with_extract.rs`). `copy_cache.rs` + `source_stamp.rs`: the copies F3 and Quick Look share for two minutes,
  and `SharedCopies::copy_out`, the one pull both go through; `cmdr_local::space::budget_at` sizes their budget. `pull_watch.rs`: the stall rule both share. `cloud_wait.rs`: a cloud-only file's open waits for its provider.
  `markdown_image_fetch.rs`: a document's pictures. `analytics.rs`: `viewer_opened`; ❌ never a filename or extension.
  `stepping.rs`: next / previous file; forget a window on `Destroyed`, ❌ never in `viewer_close`.

## Must-knows

- **Every viewer call goes through `app_viewer()`**; ❌ never a second `Viewer` in the app: the scheme handler and the
  thumbnails resolve tokens from its table.
- **`viewer_set_encoding`, `viewer_set_tail_mode`, and `viewer_reload` are `async` + `spawn_blocking` + 2 s timeout**
  (`blocking_viewer_op`): a sync call freezes the viewer window's IPC thread. ❌ Don't revert to plain `fn`.
- **A session is freed on BOTH close paths**: the titlebar X never fires `viewer_close`, so
  `app_lifecycle::on_window_event`'s `Destroyed` branch calls `close_session_for_window` for `viewer-*` and `compare-*`
  (a compare window's compare, `../commands/file_compare.rs`).
- **The event structs keep their names and doc text** (`ViewerMediaLoad`, `ViewerPullProgress`): the event name and
  `bindings.ts` derive from them.
- **Pulls stop between chunks, ❌ never by dropping an in-flight `next_chunk`** (that wedges MTP), except an
  archive's (`unless_stopped`). Viewer pulls use a
  45 s stall rule; `inspect_file` uses its five-second path budget. `DETAILS.md` § "Watching a pull".
- **Never `std::fs`-open a path the OS can't open**: `COPIES.copy_out` is what the core's `pulls` seam reaches.
  ❌ Never an archive-only check, nor `supports_local_fs_access`.
- **A viewer or Quick Look temp is a lease on a kept copy**: dropping it starts the copy's two minutes, it doesn't
  delete. ❌ Don't pull around `copy_out` (no cache, no limit-before-reuse); open-with copies stay out on purpose.
  `DETAILS.md` § "Kept copies".

The host's flows and decisions: `DETAILS.md`. Read it before any non-trivial work here.
