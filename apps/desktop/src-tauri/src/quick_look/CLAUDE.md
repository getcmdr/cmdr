# Quick Look

Native macOS Quick Look (`QLPreviewPanel`) integration. Shift+Space opens a real AppKit preview panel over Cmdr; arrow
keys keep navigating the file list while the panel tracks the cursor.

## Module map

- **`mod.rs`**: module root, `init_state()`, and the `QuickLookKeyEvent` serde payload. **`platform/`**: each OS's
  three command bodies and `QuickLookState` (`Mutex<QuickLookController>` on macOS, `Mutex<()>` elsewhere).
- **`controller.rs`**: macOS-only. `QuickLookController` (bookkeeping, plus the temp copy it shows), `QuickLookDelegate`
  (data source + delegate + close observer), `define_class!` glue, key-event translation, and state-machine unit tests.
- **`platform/macos/`**: the panel's arm. `preview_target.rs` decides what the panel shows for a path (itself, or a
  temp copy of an archive entry or of a file on a phone or server) and holds `PULLS`, the tickets that let a newer
  request stop an older pull;
  `size_limit.rs` holds the copy-out limit (`advanced.quickLookSizeLimitMb`).

The three Tauri commands (`quick_look_open`, `quick_look_set_path`, `quick_look_close`) live in `commands/quick_look.rs`, one
each, over `platform/`. Two events flow out: `quick-look-key` (keyboard events the panel didn't want, payload
mirrors a DOM `KeyboardEvent`; the FE re-routes through the focused pane) and `quick-look-closed` (fires whenever the
panel leaves the screen: our `orderOut:`, the ✕ button, or Esc; the FE flips `isOpen = false`).

Full details (decisions, NSOpenPanel coexistence, the testing gap, multi-selection extension, deps): `DETAILS.md`.

## Must-knows

- **The panel is process-wide (`sharedPreviewPanel`), behind a singleton `Mutex<QuickLookController>`.** Don't "new one
  each time"; opening installs ourselves as data source + delegate and orders the shared panel front.
- **What needs a copy is `Volume::paths_are_os_visible()` plus routing, ❌ never `Path::exists()` nor
  `supports_local_fs_access()`.** `QLPreviewPanel` needs an `NSURL` to a local file; an MTP path answers `false` from
  `exists()` though the file is real. Direct SMB reads over smb2 (`supports_local_fs_access() == false`) but stays
  OS-mounted, so its paths preview as they are; keying on the other flag silently killed Quick Look on an SMB pane. The
  viewer's `materialize_cancellable` makes that call; don't re-derive it here.
- **An archive entry, or a file on a phone or server, is copied out first**, under the size limit. A request shows
  only while its `PULLS` ticket is current, checked ON the main thread; ❌ drop that and a late pull overwrites the newer
  preview. `DETAILS.md` § Copied-out files.
- **All three commands hop to the AppKit main thread** via `app.run_on_main_thread()` + a one-shot `mpsc`, wrapped in
  `blocking_with_timeout` (2 s) so a wedged AppKit pump can't freeze the IPC pool. Keep new entry points on this
  pattern.
- **The close keys (Escape, Space, ⇧Space) have two owners.** The main webview's capture listener catches them before
  Quick Look takes key focus; a local AppKit monitor catches them once addressed to our panel, before the panel's
  routing and the menu's ⇧Space accelerator (which would otherwise reopen the panel). Keep the monitor scoped to the
  panel's window number and our delegate so other windows keep their keys. See `DETAILS.md` § Opening and the close
  keys.
- **The close observer is the single source of truth for `is_open`; don't add a parallel flip.** `panel.orderOut(nil)`
  makes `QLPreviewPanel` post its close notification. A second flip in `close_on_main` would race the observer's and
  break a quick reopen.
- **Never hold the controller mutex across `orderOut`.** With the open/close animation off, the close notification
  can arrive in the same event turn, and the observer locks the same non-reentrant mutex: a deadlock. That's why
  `close_on_main` takes `&Mutex<Self>` and reads `is_open` in a scoped guard.
- **`#[unsafe(method_id(...))]` bodies need a single tail expression**: no early `return`, no `?` (both produce
  intermediate `Option`s the macro can't coerce). Compute the value once and let the macro wrap it. See
  `previewItemAtIndex`.
