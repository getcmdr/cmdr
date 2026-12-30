# Clipboard

File clipboard (⌘/Ctrl+C/X/V) with Finder's NSPasteboard on macOS and Explorer's `CF_HDROP` on Windows. The
move-vs-copy decision happens at paste time: a cut is Cmdr's own flag on macOS (`state.rs`), and the clipboard's
`Preferred DropEffect` on Windows, so Explorer and Cmdr move each other's cuts.

## Module map

- `mod.rs`: re-exports, the shared types (`ClipboardIntent`, `ClipboardFiles`, `ClipboardFilesError`), and the `#[cfg]`
  switch between the prod NSPasteboard backend and the E2E mock.
- `platform/`: each OS's seam. `macos.rs` (main-thread hop), `windows.rs` (`CF_HDROP` + drop effect),
  `linux.rs`/`unsupported.rs`, `arboard_text.rs` (plain text on Linux and Windows), and `shell_formats.rs` (pure bytes
  of the Windows formats; tested on every OS).
- `remote.rs`: files on a server or a phone, in Cmdr's own format.
- `cut_paste.rs`: follows a paste of a cut from the read to the move's end; `commands/clipboard_rest.rs`: what it left.
- `pasteboard.rs` / `mock.rs` / `store.rs`: macOS FFI, its E2E mock, and their shared statics.
- `own_files.rs`: text that only stands beside copied files (⌘G doesn't prefill it).
- `payload.rs` / `paste_file.rs`: paste content (text, image, PDF) as a new file. `state.rs`: what this process wrote
  last, its cut included.

## Gotchas

- **NSPasteboard is NOT thread-safe**: all pasteboard calls dispatch to the main thread via `run_on_main_thread`.
- **The Windows clipboard is a system-wide lock another app can hold**: `windows.rs` retries a bounded number of times,
  and the commands run every seam call in `spawn_blocking`, ❌ never on the main thread or the async runtime.
- **Clipboard paths cross as PLAIN native paths** (`to_native_plain`): other apps read `CF_HDROP` without `\\?\`. A row
  whose plain form names another file (long path, trailing dot, `CON`) refuses the whole set as `NoPlainPath`.
- **Paths come back as app paths** (`C:\x` → `C:/x`) in `read_clipboard_files`, so the move the paste starts names
  what `cut_paste.rs` noted. ❌ Don't hand the frontend native text.
- ❗ **When a cut's move ends, the clipboard holds the rest of it** (`terminal_effects` settles). ❌ Never an item the
  move reported gone, whatever has its name now; ❌ never over a newer clipboard. `DETAILS.md` § "What a stopped move
  leaves".
- **A whole marked cut tells its source** `Performed DropEffect` = NONE and `Paste Succeeded` = MOVE (❌ never `Performed
  DropEffect` = MOVE: that asks Explorer to delete).
- **A marked cut whose files are all gone is used up** (Explorer pasted it): the paste reads no files. Gone needs the parent
  folder still there: a missing drive also reads "not found", and its cut must stay. `DETAILS.md` § Windows.
- **Paths coming IN pass the plain-form rule too**: a plain `C:\x\a.` or `C:\x\CON` from another app refuses the whole
  paste (`UnreadablePath`), ❌ never a subset. A refused cut disarms the earlier one, so Ctrl+V never moves stale files.
- **Cut state lives in Rust.** A clipboard that no longer matches it clears it and pastes as a copy.
- **A scheme path never becomes a file URL**: `native_rows` refuses it. A server's or a phone's rows go through
  `remote.rs`; the frontend refuses archives and other routed panes.
- ❗ **An entry of `remote.rs` is outside input**, seal or no seal: any app can put an old one back. ❌ Never let it
  spell a volume or root, ❌ never put more in it than the pane shows. A move of any but this process's last asks first
  (`written_by_this_run`). `DETAILS.md` § "Files on a server or a phone".
- **Paste-content-as-file uses a SEPARATE `ClipboardData` static**: merged, it would clobber a pending file copy.
- **Runtime `CMDR_CLIPBOARD_BACKEND=mock`** lives in `pasteboard.rs` (macOS): `docs/tooling/instance-isolation.md`.

Full details (why `objc2`, why the plain Windows clipboard API over `OleSetClipboard`, the E2E mock
as a `cfg` swap, the cut handshake): `DETAILS.md`.
