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
- `cut_paste.rs`: follows a cut's paste to its end; `commands/clipboard_rest.rs`: what it left.
- `pasteboard.rs` / `mock.rs` / `store.rs`: macOS FFI, E2E mock, statics.
- `own_files.rs`: text beside copied files.
- `payload.rs` / `paste_file.rs`: paste content (text, image, PDF) as a new file. `state.rs`: what this process wrote
  last. `left_places.rs`: which cut files Cmdr itself took since.

## Gotchas

- **NSPasteboard isn't thread-safe**: calls run on the main thread (`run_on_main_thread`).
- **The Windows clipboard is a lock another app can hold**: `windows.rs` retries, bounded, and the commands run every seam
  call in `spawn_blocking`, ❌ never on the main thread or the async runtime.
- **Clipboard paths cross as PLAIN native paths** (`to_native_plain`): other apps read `CF_HDROP` without `\\?\`. A row
  whose plain form names another file (long path, trailing dot, `CON`) refuses the whole set as `NoPlainPath`.
- **Paths come back as app paths** (`C:\x` → `C:/x`) in `read_clipboard_files`, so the move the paste starts names
  what `cut_paste.rs` noted. ❌ No native text to the frontend.
- ❗ **When a cut's move ends, the clipboard holds the rest of it** (`terminal_effects` settles). ❌ Never an item the
  move reported gone, whatever has its name now; ❌ never over a newer clipboard. `DETAILS.md` § "What a stopped move
  leaves".
- ❗ **What a stopped paste brought stays with that very cut** (`first_try`), ❌ never another: `DETAILS.md` § "Pasting it
  again".
- **A whole marked cut tells its source** `Performed DropEffect` = NONE and `Paste Succeeded` = MOVE (❌ never `Performed
  DropEffect` = MOVE: that asks Explorer to delete).
- **A marked cut whose files are all gone is used up** (Explorer pasted it). Gone needs the parent folder still there: a
  missing drive also reads "not found", and its cut must stay. `DETAILS.md` § Windows.
- **Paths coming IN pass the plain-form rule too**: a plain `C:\x\a.` or `C:\x\CON` from another app refuses the whole
  paste (`UnreadablePath`), ❌ never a subset. A refused cut disarms the earlier one.
- ❗ **The newest press wins**: a cut moves only from the very write that made it (`state.rs`: macOS' `changeCount`,
  Windows' cut mark). ❌ Never by paths alone. In doubt, copy or ask.
- ❗ **What Cmdr moves or deletes another way comes off a waiting cut** (F6, F8, F2, Retry, Undo, agents). A mutation
  reporting no sources says `EngineEvents::item_left`.
- **A scheme path never becomes a file URL**: `native_rows` refuses it. A server's or a phone's rows go through
  `remote.rs`; the frontend refuses archives and other routed panes.
- ❗ **An entry of `remote.rs` is outside input**, seal or no seal: any app can put an old one back. ❌ Never let it
  spell a volume or root, ❌ never put more in it than the pane shows. A move of any but this process's last asks first
  (`MoveDoubt`). `DETAILS.md` § "Files on a server or a phone".
- **Paste-content-as-file has its OWN static** (`ClipboardData`), or it would clobber a file copy.
- **Runtime `CMDR_CLIPBOARD_BACKEND=mock`** lives in `pasteboard.rs` (macOS): `docs/tooling/instance-isolation.md`.

Full details: `DETAILS.md`.
