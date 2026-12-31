# Clipboard details

Depth and rationale. `CLAUDE.md` holds the must-knows; this is the decision record.

## Copy-at-source, decide-at-paste

Follows Finder's model. Cmd+X sets an internal cut flag; the move-vs-copy decision happens at paste time. On macOS the
cut state is Cmdr-internal only, so pasting Cmdr-cut files in Finder does a copy (Finder doesn't know about our flag).
This matches third-party file managers (Path Finder, ForkLift). On Windows the clipboard itself carries the cut
(below), so Explorer moves a Cmdr cut and Cmdr moves an Explorer cut.

## Files on a server or a phone

An `sftp://…` or `mtp://…` path means nothing to another app, and as a file URL it would name a file that doesn't exist.
So SFTP, WebDAV, S3, NFS, MTP, and ADB rows, and those of an SMB share kept inside Cmdr, go on the clipboard as an ENTRY
in a format of Cmdr's own, with their names as text beside it for every other app (`remote.rs`, issue #116).

**Decision: the system clipboard, not one inside Cmdr.** Why: one clipboard has one newest copy, wherever it was made. An
entry replaces files and text, any other write replaces it, and nothing has to compare timestamps.

**What's in it**: 64 hex characters of seal, then JSON with a version, a nonce, a digest of the volume's id, copy or cut,
and the paths. Any app can read it, so the parts the pane doesn't show stay out: the id (it carries a phone's serial or a
server's account) and the `scheme://…/` every path starts with (an S3 one carries the access key id). The paths count from that root, ❌ not
from the volume's own: editing a server's folder moves the volume's root under the same id, and the same tail would then
name another file, which a cut deletes.

**A phone's rows over MTP read like local paths** (`/Documents`, counted from the storage). So the pane asks the volume as
well as the path before it picks the command (`clipboard-operations.ts::putOnClipboard`), and `remote.rs` puts such a row
under its storage's root. ❌ Never the path alone: ⌘C on a phone would put this computer's own `/Documents` there, and ⌘X
then ⌘V would move it.

**The key** (`install_id.rs::clipboard_key`, in `install-ids.json`) makes both the seal and the digest, HMAC-SHA256 each.
The digest needs it because an id is a public function of a host, a port, and a user name, so anyone could check a guess
against a plain SHA-256. An app that reads the person's own files can read the key too, and the server list beside it.

| OS      | Type                                    | Written through                    |
| ------- | --------------------------------------- | ---------------------------------- |
| macOS   | `com.veszelovszki.cmdr.remote-files`    | `NSPasteboard setData:forType:`    |
| Windows | `Cmdr remote files` (registered)        | the plain API, NUL-terminated      |
| Linux   | `application/x-cmdr-remote-files`       | GTK (`arboard` has no custom type) |

Every build shares the type, a dev build beside the installed one included, so a paste replaces any Cmdr's entry and says
why it can't use another's. On Linux the copying app keeps the data, so
an entry ends with Cmdr unless a clipboard manager kept it.

**What a paste believes.** Any app can write an entry too, so the format leaves little to believe:

- The seal comes first. An entry another app made up or changed, and one of another Cmdr (a dev build, another Mac over
  Universal Clipboard), is `UnreadableEntry` before anything in it is looked at. ❗ A seal says who wrote an entry, ❌ not
  when: an old one can be put back. The rules below hold without it.
- A path is a `RelativeAppPath`: no `..`, `.`, empty name, or leading `/`. It's joined under the server or device Rust
  looks up and has to land below that volume's root. So no text in it can name a local file.
- The volume is matched by digest against `location::facts::now()`, the volumes the app knows. The kind has to be one of
  the seven, and the root a scheme path. The second half matters for SMB, whose id stays the same once the OS mounts the
  share and its files get local paths.
- One bad path, an unknown field, another version, or more than 64 MiB refuses the whole entry (`UnreadableEntry`).
- A volume that isn't connected, or that nobody knows, is `SourceNotConnected`, and the cut stays for later. A server at
  a new address and a serial-less phone in another port have a new id, which proves nothing, so they read as unknown. A
  volume that's registered but lost its session or needs a sign-in passes: the transfer then says and offers what F5's
  does.

**A cut needs more.** It deletes, and nothing inside an entry can prove it's the latest. `state.rs` keeps the mark (a digest
of the whole entry, nonce included) of the last thing THIS process wrote and the count of that write, and
`doubt_about_entry` says whether the clipboard still holds it (§ "The newest press wins"). The frontend starts such a move at once, as for local files. Any other move of an entry (an
earlier run's, or an old one put back), a copy pasted with "move here" included, opens F6's dialog first. The mark goes
once a paste finds anything else on the clipboard, another entry or another write of the same one included, and once a
move used the cut up.

**The dialog says why it asks** (`MoveDoubt`). ❗ The person decides by it, so each reason claims only what's sure: a
process that never wrote an entry knows Cmdr restarted since; after that, an old entry is one another app put back or one
a refused cut left there, and nothing tells which. So that text says "may".

**On Linux a copy or cut of local files ends an entry** (`platform/linux.rs::write_file_urls`), though the files
themselves can't go on the clipboard there yet: else the next paste would take the server's files in their place.

**The end of a cut's move** goes through § "What a stopped move leaves". The rest is a new entry with a mark of its own.
It counts as this run's only if the cut did (`state.rs::hand_entry_on`): ❌ else a move stopped right after F6's dialog
would let an old entry somebody put back move the rest unasked.

## The newest press wins

**Decision (David, 2026-12-30, #2675)**: once another app wrote the clipboard after a cut, ⌘V copies. **Why**: a person who
copies the cut files in Finder has changed their mind, and the paths look the same. The accepted cost: with a clipboard
manager that rewrites the clipboard, a cut pastes as a copy.

How each clipboard tells (`WriteCount`, `state.rs`):

- **macOS**: `NSPasteboard.changeCount`, for local files and entries alike. A write's own count is what `clearContents`
  answers, ❌ not one read afterwards, which can be another app's.
- **Windows, local files**: the clipboard's own cut mark. Explorer's Ctrl+C has none, so the same files copy. ❗ It can't
  tell a manager that puts an old cut back, mark included, from a new Ctrl+X in Explorer: both move. The sequence number
  can't either, so nothing compares it here.
- **Windows, an entry**: `GetClipboardSequenceNumber`, read once the clipboard closed and only while it still holds that
  entry, since closing may add the formats Windows makes itself. An entry has no mark of Windows', and a write since
  makes the paste ask. That reading it leaves the number alone is pinned by `platform/windows.rs`'s CI test.
- **Linux**: no count. Another copy replaces an entry, so that pastes. An app that puts the very same entry back can't be
  told from Cmdr, and the cut moves. Local files aren't on the clipboard there.

## Files Cmdr took another way

F6, F8, or a Retry on a cut file empties its place, and whatever has that name later is somebody else's.

- Every operation's sink reports the sources that left (`terminal_effects::source_done`), and `left_places.rs` keeps the
  ones that are places of the last cut or folders above them. An instant rename and an Undo report none, so the engine
  says each place through `EngineEvents::item_left`, whoever asked; the single trash's command calls `note_moved_away`.
  A move Cmdr didn't make (Finder, a terminal) isn't seen.
- The paste's read leaves them out. Nothing left: the clipboard is emptied, and the paste finds no files.
- An operation that put everything back puts them back on the cut, unless another one took them since: every operation
  that emptied a place counts. A later Undo from the log doesn't put them back.
- While a paste's own move has the cut, the places are still watched, so a Retry that starts before the rest is back on
  the clipboard counts.
- **On Windows the clipboard is rewritten too** (`take_off_cut`), since its mark lets any app, and Cmdr's next run, move
  what has those names. An Explorer cut Cmdr hasn't pasted isn't followed. Once the clipboard no longer holds the cut,
  `state.rs::end_shrunk` ends it: Explorer's cut of a newcomer with an old name is told from Cmdr's by its paths alone.
- **A paste reads again when the last write changed while it read** (`state.rs::changes`, taken before the read,
  compared under `held_cut`'s lock). Else a cut read right before that rewrite no longer matches the one in `state.rs`,
  so nothing says which file left, while its mark still moves whatever has that name.
- Places compare as text, this computer's in either case where its disks do (a folder opened by a typed path keeps the
  typed case). Two spellings through a link (`/tmp/x`, `/private/tmp/x`) are two places. A phone's rows (`/DCIM/x`) look
  like this computer's paths, so an operation on one can take the other's off: the paste then leaves a file out, ❌ never
  the wrong one in.

## What a stopped move leaves

When the move of a pasted cut ends, the clipboard holds the items that stayed, as a cut, in the cut's order, so the next
paste takes the rest. Nothing left, and it's empty. The same on every OS for an entry of `remote.rs`, on macOS and Windows for local files.

1. **The read notes the cut** (`cut_paste.rs::note_read`), and the move that starts on exactly those paths claims it. Cmdr's
   own cut state goes then: while the move runs, a second ⌘V copies those files (Windows' own mark stays).
2. **The sink tells which sources left** (`terminal_effects::source_done`, on `source_removed`). ❗ Those are out for
   good. A file that has such a name later is somebody else's, and a cut that named it would move it. A move within a phone
   reports `/DCIM/x` for a cut's `mtp://…/DCIM/x`, so both spellings count (`RemoteCut`).
3. **The terminal event settles** with a `MoveEnding`. A move that took everything uses the cut up. One that stopped with
   some files at the destination says so (`SomeArrived`): a cut folder that arrived in part is still in its place whole,
   so what left its place can't tell. A cancel whose rollback
   undid everything clears the list of step 2: the reversal puts a file back only where nothing took its place.
4. **Every other item is asked for at its source** (`commands/clipboard_rest.rs`), off the terminal event: a stop can land
   between the removal and its report. It stays only if it's there, or if its server or phone
   can't say (unplugged halfway). Those are **unsure**: the next paste asks the source again, for up to 10 s, drops what's
   gone, and opens F6's dialog for the rest (`MoveDoubt::LastMoveUnclear`), ❌ never moves them unasked. A
   phone that's asked is told to the windows (`paste-checks-phone`), so the pane says "Checking your phone…" after a
   moment. A local file's
   missing answer (a pulled stick) counts as gone, except when nothing at all left: a local paste has no way to ask first.
   A local file is "gone" only from a folder that's still there (`moved_away`).
5. **The clipboard changes only while it still holds that very cut** (`platform::end_cut`, `end_remote_cut`), compared and
   written in one go: by the entry's mark, by `NSPasteboard.changeCount` on macOS, and by the files
   plus the cut mark under one open clipboard on Windows.
   Windows' clipboard can be another app's through every retry, and then it still marks the whole cut. So `state.rs` keeps
   that cut without what left (`keep_ended_cut`), Explorer's too. Only Cmdr's next run, or another app, can't know.
6. **The windows hear `cut-rest-left`** with the move's id, once the rest is on the clipboard (`RestIsOn`, which each arm of
   step 5 calls). The move's dialog then adds "Paste again to move the rest." (`apps/desktop/src/lib/file-operations/transfer/cut-rest.svelte.ts`). ❗ Never from
   the move's own ending, which comes before anybody knows; nor when the clipboard moved on, or the move brought nothing.
   A cut that stays whole counts once some of it arrived (step 3).
   Each arm calls it after `state.rs` has the write, since the sentence also needs an item that surely still waits
   (`state.rs::cut_waits`, `RemoteCut::waits`): ❌ not when Cmdr took the whole rest another way meanwhile (Retry, F6), nor when
   a phone that went away can't say whether any of it stayed.

A folder that merged, or kept files a Skip left in it, is still at its source, so it stays on the cut. On Windows the rest of
an Explorer cut becomes Cmdr's: Explorer gets no word, since `Paste Succeeded` speaks for every file.

Until step 5 lands, a paste reads the old entry, less what the ledger knows is off it (`cut_paste.rs::still_on`, from
the terminal event on). Two pastes of one entry share its line there: each end replaces whatever entry holds the rest by
then, and names nothing the other took. Paths compare composed: a paste from a share names its files as the server
spells them, and an unclaimed cut would stay armed on files that are gone. Until step 4's answer is in, a paste asks
first (`entry_is_asked_about`): a phone can take minutes, and nobody knows yet what's unsure. The questions of step 4
have no deadline (dropping a phone's answer wedges the phone); a late one finds the clipboard moved on and changes
nothing.

### Pasting it again

A stopped paste to another drive or a server leaves files in both places, since originals go late. The next ⌘V finishes
them as "Move the rest" does (#2681): it asks about none that arrived unchanged. How, and what the engine checks:
`crates/cmdr-operations/DETAILS.md` § "Pasting a cut again". Here it's decided which paste is that one:

- **The cut knows its last paste** (`state.rs`, `last_paste`): the operation that took this very cut over, or the last
  one that ended with some of an entry left. ❗ It goes with the write, so a new ⌘X of the same files, any newer write,
  and a restart start without it. The rest that goes back on the clipboard keeps it.
- **The read hands it to the noted cut**, and `move_between_volumes` names it to the engine when the frontend says the
  start is a paste of a cut (`VolumeCopyConfig::pastes_cut`): F6 on the same files goes through that command too. ❌ Not
  for a read with a `MoveDoubt`.
- **What that operation brought is the engine's to know**: nothing once a rollback took anything back, after a pulled
  drive, or for one that ran to its end. The paste then asks as a first one does.
- **Each paste takes the place of the one before**, and hands on what both brought. So after a paste into another folder,
  one into the first folder asks. An entry's is forgotten when a paste of it starts, since a second one can run beside it.
- **Not for an Explorer cut** on Windows until Cmdr put its rest on the clipboard, since `state.rs` knows no write of
  it. And Explorer's new cut of the very same files looks like Cmdr's there (§ "The newest press wins").
- **Once "Move the rest" started, the cut's next paste goes on from that one**: it asks about everything while it runs,
  and knows what both brought once it stopped. A paste that starts first takes the button's job in turn
  (`crates/cmdr-operations/DETAILS.md` § "The rest after a Cancel or a missing right").

## Windows

What goes on the clipboard (`platform/windows.rs`, the bytes in `platform/shell_formats.rs`):

- `CF_HDROP`: a `DROPFILES` header (`pFiles` = 20, `fWide` = 1) then each plain path, NUL-terminated, then a closing
  NUL.
- The registered `Preferred DropEffect`: `DROPEFFECT_MOVE` (2) on a cut, `DROPEFFECT_COPY` (1) on a copy. A read counts
  the files as cut when the move bit is set and the copy bit isn't: Explorer's Ctrl+X writes 2, its Ctrl+C writes 5
  (copy and link).
- `CF_UNICODETEXT`: the paths, one per line (CRLF), as macOS writes `public.utf8-plain-text`.

**Decision: the plain clipboard API (`OpenClipboard` / `SetClipboardData`), not `OleSetClipboard` with an
`IDataObject`.** Why:

- Explorer reads a cut from `Preferred DropEffect` whichever API wrote it: the paste target reads the formats, and the
  plain API renders them up front, so nothing has to stay alive to answer later.
- `OleSetClipboard` needs an STA thread that pumps messages for as long as Cmdr owns the clipboard, plus a hand-written
  `IDataObject`. What it buys is hearing `Paste Succeeded` back, which only matters to a source that ghosts its cut
  items until the paste lands. Cmdr doesn't ghost them (the frontend says "N items ready to move" instead).
- The cost: a delete-on-paste target that COPIES instead of moving (a zip folder, Explorer's phone or FTP namespaces,
  Outlook) tells the source through `SetData`, and Cmdr has no data object to hear it, so a Cmdr cut pasted there ends
  as a copy and the originals stay.
- No owner window: everything is rendered immediately, so nothing ever sends `WM_RENDERFORMAT`. This is what
  `clipboard-win` (under `arboard`) does too.
- Evidence: Microsoft's delete-on-paste procedure (learn.microsoft.com/windows/win32/shell/datascenarios § "Handling
  Delete-on-Paste Operations", read 2026-11-24) names the formats and who does what, and the round trip of these
  formats through the real clipboard is pinned by `platform/windows.rs`'s test on the Windows CI lane. Explorer itself
  honoring a plain-API cut is unverified on a real machine as of 2026-11-24 (issue #942, task 42a's checklist).

**The handshake after Cmdr pastes an Explorer cut**: a completion with nothing skipped (`files_skipped == 0`, no Locked
item kept) runs `settle_cut` on its own thread:

1. Confirm the clipboard still holds that very cut (a person who copied something since keeps their clipboard).
2. `OleGetClipboard`, then the sequence number again (a new cut that took the clipboard since step 1 mustn't hear a
   paste it didn't get), then `SetData(Performed DropEffect = DROPEFFECT_NONE)` and `SetData(Paste Succeeded =
   DROPEFFECT_MOVE)`, so Explorer clears its ghosted icons. Cmdr's move already took the files (an "optimized move"):
   `NONE` first, as Microsoft's optimized-move procedure does, so a source holding an earlier `Performed DropEffect` of
   move can't read `Paste Succeeded` as "delete now"; ❌ never `Performed DropEffect = DROPEFFECT_MOVE`. A source that
   wrote with the plain API has no data object to take it; that refusal is logged at debug and changes nothing.
3. If the clipboard is unchanged since step 1 (sequence number) and still holds the cut, empty it: a cut pastes once,
   as in Explorer, and a second Ctrl+V doesn't try to move files that are gone.

Any other end puts the rest on the clipboard (§ "What a stopped move leaves"). A one-file rename can finish before its
start returns, so the ledger remembers the last 64 unclaimed endings, as `drop_in/folders.rs` does.

**The other way round, nobody tells Cmdr** (#1478): Explorer pasting a Cmdr cut moves the files, but it ends a cut
through `Paste Succeeded` on the source's data object, and Cmdr's plain-API cut has none, so the cut stays on the
clipboard (seen on Windows 10 22H2, real-machine check, 2026-11-25). So the paste read (`commands/clipboard.rs::
read_for_paste`) treats a clipboard-marked cut whose every file is gone as used up. Gone means `NotFound` while the
parent still reads as a folder (`moved_away`): Windows answers `NotFound` for a missing DRIVE too (a pulled stick, a
volume not mounted yet), and a cut there must stay and fail honestly at paste, ❌ never vanish; any other stat error isn't
gone either. A used-up cut: it answers no files (the frontend's quiet "No files on the clipboard"), forgets the cut, and empties the clipboard
when the cut is Cmdr's own (`drop_cut_mark`); another app's cut stays that app's to end. A cut with any file left still
moves. Only the clipboard's own mark arms this, so macOS (no mark) is unchanged. Paste itself stays enabled on every OS,
as it always was: nothing watches the clipboard to grey it out. The `OleSetClipboard` route would hear Explorer's
`Paste Succeeded` too, but costs the STA thread and hand-written `IDataObject` above for the same visible outcome.

**A refused cut disarms the earlier one** (`commands/clipboard.rs::disarm_earlier_cut`): a Ctrl+X that ends `Busy` or
`NoPlainPath` leaves the clipboard as it was, so without this the next Ctrl+V would move the files cut BEFORE it. Cmdr's
cut state goes, and on Windows the clipboard is emptied when it still holds exactly that earlier Cmdr cut. An
Explorer cut is never touched (it isn't in Cmdr's cut state).

**Paths coming in are held to the same plain-form rule** (`platform/windows.rs::app_text`, the pure half
`platform/shell_formats.rs::names_its_file`): another app's
plain `C:\x\a.` is `C:\x\a` to Win32 and `C:\x\CON` the device, but the app path would keep the dot and the verbatim
crossing would move a different file. A plain path whose plain form fails `to_native_windows_plain`, a device path, a
drive-relative `C:foo`, a relative path, or a name needing an escape refuses the WHOLE paste as `UnreadablePath`,
naming it (a subset would paste under a toast saying the paste happened). A verbatim `\\?\` path names exactly its file
and passes. `CF_HDROP` blocks whose `pFiles` falls outside the block read as no files, and empty entries are skipped.

**Why plain paths**: `CF_HDROP` readers (Explorer, `DragQueryFileW`, most apps) take the classic form. A verbatim
`\\?\` path would reach some and break others, and stripping the prefix by hand can name another file (Win32 strips a
trailing dot, opens `CON` as a device). So the command crosses each row with `to_native_plain` and refuses the set as
`NoPlainPath`, naming the path, when one has no plain form. Long-path support in Explorer's paste is a later
improvement if it proves reliable.

**OLE vs COM apartments**: `OleGetClipboard` needs `OleInitialize` (an STA with OLE's extras), so `settle_cut` enters
and leaves one on its dedicated thread. The Shell helpers elsewhere (`crates/cmdr-os-shell/src/platform/windows/apartment.rs`) use
`CoInitializeEx`; OLE's clipboard functions are documented to need `OleInitialize` itself.

## Direct NSPasteboard via `objc2`, not a Tauri plugin

The codebase already uses `objc2` for drag image detection, and the official `tauri-plugin-clipboard-manager` only
supports text/images, not file URLs. Direct access gives full control without adding a dependency.

## Cut state in Rust, not the frontend

The backend is authoritative for file operations, so keeping cut state in Rust avoids frontend/backend sync issues. The
frontend queries via IPC when needed. On paste, the backend checks that the clipboard still holds that very cut
(§ "The newest press wins"); if not, it clears the stale cut state and falls back to a copy.

## E2E mock as a `#[cfg]` module swap, not a `dyn` trait

Three call sites already hop to the main thread via `app.run_on_main_thread()` and pass `PathBuf` values; a trait object
would add `Send` bounds the `objc2` types resist. A `cfg`-driven module swap keeps every call site byte-identical
between configurations and removes the prod-only `objc2` link cost from E2E builds. Acceptance: nothing that goes through
these commands changes `pbpaste`. That includes plain text: `platform::write_text` (`copy_to_clipboard`) uses the
clipboard plugin everywhere else, and writes the mock in this build. The viewer's `navigator.clipboard` copies aren't
covered.

## Runtime `CMDR_CLIPBOARD_BACKEND=mock` override

Lives inside `pasteboard.rs` (not `mod.rs`) because it's a debugging tool for prod-feature builds. Sampled once via
`LazyLock` at first access, so the hot path is a single atomic load. Both the compile-time mock path and this runtime
override share `store.rs`, so a test that flips the env in one process sees the same data the E2E mock module sees in
another. See the "Mock-backend convention" in `docs/tooling/instance-isolation.md`.

## Paste clipboard content as a file (issue #35)

When Cmd+V lands in a pane with no file URLs on the clipboard but some other pasteable content (text, image, PDF), the
backend writes that content to a new `pasted.<ext>` file. The pure core lives in `payload.rs` so precedence, the
markdown sniff, and the flavor mapping are unit-testable with no Tauri runtime or `MainThreadMarker`:

- **`ClipboardData`** (in `store.rs`) is the read bundle: `Option<Vec<u8>>` per image/pdf flavor plus `Option<String>`
  text. It has its OWN static, separate from the file-URL `ClipboardEntry`, so a content paste never clobbers a pending
  file copy (pinned by `payload_tests::injecting_clipboard_data_does_not_clobber_the_file_url_entry`).
  `read_clipboard_data` is the read side (used by both the `playwright-e2e` mock module and the prod
  `CMDR_CLIPBOARD_BACKEND=mock` env path). `write_clipboard_data` / `clear_clipboard_data` are `#[cfg(test)]`
  unit-test-only injection (no prod / E2E caller exists yet; add an admin surface if E2E ever needs to inject content).
- **`pick_clipboard_payload(ClipboardData) -> ClipboardPayload`** applies flavor precedence: image (`public.png` >
  `public.tiff` > `public.jpeg`) > pdf (`com.adobe.pdf`) > text (`public.utf8-plain-text`). Real clipboards are
  multi-flavor (a Finder image copy carries the URL as text; a browser image copy carries the page URL), so we pick the
  highest-intent one.
- **Why TIFF→PNG**: macOS screenshots and many apps put `public.tiff` on the pasteboard. We convert it to PNG
  (`tiff_to_png`, via `NSBitmapImageRep` — a data class, so no main-thread requirement) and write `.png`, because a
  `.tiff` file is a poor default (large, poorly supported). A failed decode falls through to the next flavor rather than
  writing a broken file. `public.png` is written verbatim (no re-encode); `public.jpeg` is written verbatim as `.jpg`
  (no recompression); `com.adobe.pdf` verbatim as `.pdf`.
- **Markdown sniff** (`looks_like_markdown`, conservative): text becomes `.md` only on a strong signal (fenced code
  block, or an ATX heading at line start) or ≥2 DISTINCT weak signal KINDS (link, emphasis pair, list marker,
  blockquote) — "distinct" is by KIND, so two links are one kind. When in doubt it stays `.txt`; a wrong `.md` guess is
  worse than a plain `.txt`.
- **The read path** (`pasteboard::read_pasteboard_data`) does the minimum on the main thread: NSPasteboard is
  main-thread-only, so it just copies each flavor's raw bytes (`dataForType:` per UTI + `stringForType:` for text) into a
  `ClipboardData`. Flavor precedence and the TIFF→PNG decode (`pick_clipboard_payload`, hundreds of ms on a big image)
  run OFF the main thread, in a `spawn_blocking` in the command, so the UI never janks (principle 3). The mock/env path
  returns the injected `ClipboardData`; both feed the same `pick`, so precedence is identical across configurations.
- **The write** is `paste_file.rs` (`write_payload_to_dir`): it maps the payload to content and hands it to the
  engine's numbered-create instant op (`crates/cmdr-operations/src/create_numbered.rs`), whose docs carry the write
  rules. The command (`commands/clipboard.rs::paste_clipboard_as_file`, its macOS half in `platform/macos.rs`) reads the raw flavors on the main thread,
  picks/converts off-main, then hands the payload to `write_payload_replying`: a slow write answers `stillRunning`
  and reports its end (the file, or the typed refusal) on `clipboard-paste-settled`, never a timeout that drops the
  write. The reply and event types (`PasteClipboardReply`, `ClipboardPasteSettled`) live in `mod.rs` beside
  `PastedClipboardFile`, so the non-macOS stub shares them.
- **Windows and Linux** read no content yet (`platform/unsupported.rs`), so their `paste_as_file` answers `Done { file:
  None }`, macOS's answer for an empty clipboard: a Ctrl+V with no files shows the quiet "No files on the clipboard"
  note. ❌ Never a `NotSupported` refusal: the frontend renders a refusal as a red "couldn't create a file" toast with a
  report button (#1477, seen on Windows 10 22H2, 2026-11-25).
