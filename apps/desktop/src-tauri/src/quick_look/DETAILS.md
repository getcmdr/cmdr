# Quick Look details

Architecture and decisions for the native macOS Quick Look integration. `CLAUDE.md` holds the must-knows.

## Decisions

- **Singleton controller behind `Mutex<QuickLookController>`, no "new each time."**
  `+[QLPreviewPanel sharedPreviewPanel]` is process-wide; there is no per-instance panel in AppKit. "Open it" really
  means "install ourselves as data source + delegate, then `makeKeyAndOrderFront:`." The struct only holds bookkeeping
  (`current_url`, `is_open`).
- **Set `dataSource` / `delegate` directly, skip the responder-chain `QLPreviewPanelController` discovery.**
  Tauri's window-delegate ownership makes inserting ourselves into the responder chain awkward. Direct assignment is
  documented and is what Apple's sample code recommends when you own the panel's lifecycle.
- **Forward keys via a Tauri event, not direct AppKit forwarding.** WKWebView's keydown handling depends on the window
  being key, and ours isn't (the panel is, by design), so `[contentView keyDown:]` would silently lose events. Routing
  via Tauri event + re-dispatch through `explorerRef.routePanelKey(payload)` gives a clean IPC boundary, works
  regardless of which pane is focused, and avoids poking at Tauri internals.
- **`MainThreadOnly` `define_class!` for `QuickLookDelegate`.** Marking the class main-thread-only at the type level
  lets objc2 enforce the constraint at compile time rather than via runtime `MainThreadMarker::new().expect(...)` checks
  in every method. The marker still appears in the `_on_main` Rust methods because the controller itself isn't
  main-thread-bound (it's `Mutex`-guarded shared state), but the delegate construction (`Self::alloc(mtm)`) takes one,
  which is why `ensure_delegate` threads the marker through.
- **Never `removeObserver:` the close-notification observer.** The panel is process-wide and the delegate is retained by
  it through `setDelegate:`. The observer must outlive any specific open/close cycle. When `AppHandle` drops at process
  shutdown, the delegate (and observer) go with it. This is the documented pattern for singleton observers in AppKit.

## Opening and the close keys

`open_on_main` sets `NSWindowAnimationBehaviorNone` before ordering the shared panel front. Cmdr has no preview-item
source frame for a Quick Look zoom transition; AppKit's fallback is a visible fade. The setting requests no automatic
window animation. The panel still loads preview content through `reloadData`.

The close keys are Escape, Space, and ⇧Space, with no ⌘, ⌥, or ⌃ (`closes_panel` in `controller.rs`). Space closes like
it does in Finder, so the press that dismisses the preview never also toggles the selection behind it; the next Space
selects as usual (cmdr-reports#32). Two event paths cover the focus handoff:

- **While the main webview still receives keydown** (the panel is opening, or a click moved focus back), a capture
  listener in `+page.svelte` closes on plain Escape or plain Space via `shouldCloseFromMainWindowKey`. A foreground
  dialog keeps both keys, and a focused text field keeps its Space. ⇧Space there is the toggle command, which closes
  through the dispatcher.
- **Once the panel receives key events**, a process-local `NSEvent` monitor sees the close keys before the panel's
  event routing AND before AppKit matches menu key equivalents. It consumes the event only when its window number is
  the shared panel's and our delegate is installed. Consuming ⇧Space there is load-bearing: when the panel handled it
  AND the File menu's ⇧Space accelerator also fired `file.quickLook`, the late menu fire reopened the panel the press
  had just closed (seen in user logs as a close and a reopen ~200 ms apart from one press). The monitor reads
  `is_open`, drops the mutex guard, then calls `orderOut` so a close notification cannot reenter a locked controller.

The delegate's `handleEvent:` also closes on the close keys if the panel forwards one as unhandled, and the frontend's
`quick-look-key` listener sends the Quick Look shortcut (so a rebound key works) down the keyboard dispatcher, where
the central keyboard+menu dedup catches a menu duplicate, and closes on plain Space; neither path ever routes plain
Space to the pane. The close notification remains the native side's source of truth for state and
the frontend's `quick-look-closed` event.

Only keydowns cross (`handleEvent:` returns NO for the rest), so `QuickLookKeyEvent.repeat` (`NSEvent.isARepeat`) is
the one sign of a held key: the typing intercept needs it to keep a held Backspace that emptied a pattern from repeating
into "go to parent" (`apps/desktop/src/lib/file-explorer/pane/DETAILS.md` § type-to-jump).

`quick_look_open` and `quick_look_set_path` answer a `QuickLookOutcome`: `shown`, `notPreviewable`, `tooLarge { size,
limit }`, or `superseded`. A refused open (a file that couldn't be copied out, one over the limit) opens nothing and no close event
follows, so the frontend drops its optimistic `isOpen` on it; a stale `true` would make the next Space close a panel
that isn't there. `superseded` keeps it: the newer request answers for the panel (`quick-look-state.svelte.ts`,
`settleQuickLookOutcome`).

- **A refused re-target shows the row's no-preview state**, so the panel never keeps showing the previous file. The
  URL is a stand-in that never exists, `$TMPDIR/.cmdr-quick-look-no-preview/<row name>`
  (`preview_target::no_preview_stand_in`), and the panel shows the name with its type's generic icon, as Finder does for
  a file it can't preview. The answer stays the refusal, so the too-big toast still says why. (Verified on macOS 27.2.1
  with a Swift `QLPreviewPanel` harness, 2026-12-02: no crash, the panel stays open and key, the next real file
  previews; the panel shrinks to the icon card and grows back. A nil `previewItemURL` spins forever instead, zero items
  reads "No items selected", and QuickLook logs a private `getattrlist() … No such file` line for the missing stand-in.
  Its share button stays, with nothing to share.)
- **A slow first open follows the cursor.** Until something shows, the frontend's follow asks `quick_look_open` for the
  row the cursor rests on (same debounce), whose ticket stops the first open's pull; that one answers `superseded`. A
  re-target of a panel that isn't up yet shows nothing, which is why it's an open. Follow never re-asks for the row the
  open is already pulling (that would restart the pull).

## Copied-out files

A file inside a zip opened as a folder (or a blob in a repo's `.git` trees), and a file on a volume whose paths aren't
OS-visible (a phone over MTP or ADB; an SFTP, S3, or WebDAV server; NFS where not OS-mounted), has no file of its own,
so `apps/desktop/src-tauri/src/quick_look/platform/macos/preview_target.rs` copies it out through the kept copies F3
shares (`SharedCopies::copy_out`, `apps/desktop/src-tauri/src/file_viewer/DETAILS.md` § "Kept copies": the same locate, stat, and stream F3 and
`inspect_file` take) and hands the panel the copy. Decisions:

- **The viewer's temp family, reaper, and cleanup**: the copy is a `PreviewTemp` in `.cmdr-viewer-*`, held by the
  controller (`hold_copy`, a lease on the kept copy) while the panel shows it, let go on the next show or on close
  (`mark_closed`), and reaped at startup after a crash. No second temp family.
- **Kept two minutes for going back, shared with F3** (`apps/desktop/src-tauri/src/file_viewer/copy_cache.rs`, canonical in
  `apps/desktop/src-tauri/src/file_viewer/DETAILS.md` § "Kept copies"): letting go of a copy starts its two minutes, a copy on screen never
  expires, and going back to a file (or F3 on it, or Quick Look on a file F3 just showed) skips the pull while its
  `SourceStamp` matches. The panel's main-thread ticket check still gates a hit, and Quick Look's own (lower) limit
  still refuses a big file F3 kept: `copy_out` checks the caller's limit before the cache.
- **Its own size limit, 50 MB by default** (`apps/desktop/src-tauri/src/quick_look/platform/macos/size_limit.rs`, decimal MB, `advanced.quickLookSizeLimitMb`), far under
  the viewer's 256 MiB: cursor-follow previews whatever the cursor rests on, and a person waits on F3 but not on a
  cursor move. Refused from the declared size (an archive's central directory, a phone's or server's stat) before a
  byte is written; the frontend says so in one toast
  (`apps/desktop/src/lib/file-explorer/quick-look/quick-look-too-large.ts`), replaced in place while cursoring. Its
  second line suggests unpacking a file inside an archive and copying any other file to this Mac.
- **Phones and servers too, unlike Finder.** One pull covers both kinds (the viewer's must-know: never an archive-only
  check), so a phone's photos preview like a zip's.
- **Superseding, not queueing**: each request takes a `PULLS` ticket, which flips the previous ticket's cancel flag (the
  pull stops at its next chunk boundary, ❌ never mid-chunk: `file_viewer/CLAUDE.md`). The show runs only while its
  ticket is still the latest, checked inside the main-thread closure, where requests serialize. Resolves run on a
  two-permit `BlockingBudget`; one that waited its turn and was overtaken returns at once. `quick_look_close` takes a
  ticket too, so a pull on its way to a closing panel stops.
- **No total deadline, the viewer's stall rule instead**: a 50 MB file on a slow share or phone may take longer than
  2 s, and the next cursor move or a close is what stops it. A pull that gets no bytes for `PULL_STALL_LIMIT` (45 s,
  `apps/desktop/src-tauri/src/file_viewer/pull_watch.rs`, the same `PullWatch` the viewer's open uses) answers `notPreviewable` (logged without
  the path) and gives its `RESOLVES` slot back at once through `BlockingBudget::run_until_stalled`; the pull, detached
  rather than dropped, stops at its next chunk. Without that, two pulls hung inside a chunk held both slots for good
  and Quick Look stopped until a restart. Pinned by `platform/macos/resolve_test.rs`. The main-thread hop keeps its
  2 s `blocking_with_timeout`.
- **The copy-out reads the app path** (`resolve_preview_target` takes `&AppPath`), as F3 does, so a phone's or
  server's path (`mtp://…`), which has no native form, needs none. Only a file the OS opens where it is crosses
  (`to_native`, in `decide`), once, for the panel's NSURL.
- **The frontend debounces harder on a phone or server** (300 ms against 100 ms, `quick-look-follow.svelte.ts`,
  keyed on `rowIsOnPhoneOrServer`), so stepping through a phone's folder asks for the file the cursor rests on, not
  every one it passes: a superseded pull stops only at its next chunk, and an MTP chunk is up to 8 MiB. A file inside
  an archive keeps the normal 100 ms: a superseded zip pull stops within one 128 KiB chunk, and key repeat (~83 ms at
  macOS's default rate) beats 100 ms, so a held arrow still pulls nothing on the way.

## Coexistence with NSOpenPanel

`QLPreviewPanel` and `NSOpenPanel` are both AppKit panels that take main-thread key focus. Cmdr opens `NSOpenPanel` for
"Open with… Other" (`crates/cmdr-file-tools/src/open_with.rs`) and for save dialogs via Tauri's file plugin. Empirically, with no native
UI driving in test, AppKit serializes:

- While `NSOpenPanel` is the modal key window, our `makeKeyAndOrderFront:` on `QLPreviewPanel` runs but the panel
  doesn't visibly take key; it queues behind the open panel and becomes key/visible when the user dismisses the open
  panel.
- Opening `NSOpenPanel` while Quick Look is up demotes Quick Look to a regular floating window.

No crash either way; just the visual ordering you'd expect from AppKit modality. We don't pre-empt with explicit
detection: the cost of a heuristic that misclassifies a save dialog mid-flight outweighs the cost of the user closing
the open panel first. Document the behavior, don't gate it.

## Testing gap

The state-machine unit tests in `controller.rs` cover the bookkeeping half of every transition (`apply_open`,
`apply_set_path`, `mark_closed`, accessors): open → set_path → close → reopen, double-open is idempotent, set_path
before open is a no-op, `mark_closed` clears both fields. They do NOT cover the AppKit half
(`makeKeyAndOrderFront:`, `reloadData`, `orderOut:`, the `NSNotificationCenter` close observer): those need a real
main-thread runloop and a live `QLPreviewPanel`, neither reachable from `cargo nextest`.

We didn't add a trait abstraction over the AppKit calls because the gap is small (three single-line method calls) and
the cost of mocking would exceed the value: the AppKit calls are documented Apple APIs that don't change between runs,
and the only failure mode the trait could catch (wrong selector, wrong argument type) is also caught by `cargo check`.
The bookkeeping is what every other layer reads (the `paths_are_os_visible` volume gate, the close event emitter, the
frontend `isOpen` flag), so pinning the transitions there is enough. Manual / MCP-driven verification covers the AppKit
side: see `apps/desktop/test/manual/quick-look-mcp.md` for the smoke procedure.

## Extending to multi-selection

Finder shows a "carousel" of preview items when multiple files are selected. v1 deliberately shows only the cursor
item. To add carousel mode:

1. Change `DelegateIvars::url` from `Mutex<Option<Retained<NSURL>>>` to `Mutex<Vec<Retained<NSURL>>>`.
2. Return the vector's length from `numberOfPreviewItemsInPreviewPanel:` and look up by index in `previewItemAtIndex`.
3. Add a `quick_look_set_paths(paths[], volume_id)` IPC parallel to `quick_look_set_path`, fired by the frontend's
   cursor-follow `$effect` whenever the selection size > 1.
4. Wire the frontend listener so cursor changes within a multi-selection re-target the panel's highlighted item rather
   than firing a new `set_paths`.

The state-machine refactor in step 1 is the load-bearing one; the IPC and frontend changes follow from it.

## Dependencies

External: `objc2`, `objc2-app-kit`, `objc2-foundation`, `objc2-quick-look-ui` (all macOS-only). Internal:
`tauri::AppHandle`, `crate::volume_registry::get_volume_manager` (the volume gate in `preview_target`),
`crate::file_viewer::copy_cache` (a copied-out file's kept copy, shared with F3).
