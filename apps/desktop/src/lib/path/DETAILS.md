# Path module details

Depth and rationale. `CLAUDE.md` holds the must-knows that prevent silent breakage; this file holds the why.

## Why the `CanonicalPath` brand exists

`FilePane.svelte`'s `currentPath` is sometimes the literal string `"~"`: it's the default tab path and the home-shortcut
target, and the backend re-expands it on every IPC. Pressing Enter on the `..` row from `~` used to land at `/` because
`"~".lastIndexOf('/')` is `-1` and the fallback was `/`. Backspace had the same bug, and so did the `currentFolderName`
derivation (`"~".split('/').pop() === "~"`). Branding makes those derivations impossible without first canonicalizing.

## Why the brand is local, not viral

Only the few path-arithmetic operations (`parentOf`, `basenameOf`) require the brand; every other path-typed variable
stays `string`. `CanonicalPath` is assignable to `string`, so branded values flow outward freely; `string` is not
assignable to `CanonicalPath`, so the conversion has to be explicit. No `CanonicalPath | string` unions anywhere. This
keeps the brand from spreading into every signature while still gating the one operation that's actually unsafe.

## Virtual-volume URLs use slash arithmetic too

`mtp://device/storage/Music` becomes `mtp://device/storage` via the same `lastIndexOf('/')`. The brand exists to make
this safe to assume: anything that survived `toCanonical` is known to have a slash where the parent boundary lives.

## Canonical is not OS-resolvable

`CanonicalPath` answers "is slash arithmetic safe here", and that is all. `mtp://dev/65537/Music` passes, because the
parent boundary is where a `lastIndexOf('/')` says it is; nothing outside Cmdr can open it. The two questions look like
one and are not, so the outbound guard is a separate export rather than a stricter brand: paths flow through the app as
plain strings and only a handful of call sites hand one to an OS API.

## Volume membership is a component match

`isPathOnVolume(path, volumePath)` lives here rather than beside its first caller because three unrelated areas ask the
same question: pane navigation drops a path that doesn't belong to the volume it's pinned to, reveal-in-pane picks the
pane that can actually show a file, and the transfer dialog derives its volume-relative destination.

Two shapes make the naive `path.startsWith(volumePath)` wrong, and both reach real users:

- **A sibling root sharing a prefix.** `/Volumes/testshare` would claim `/Volumes/testshare-backup`, and a remote volume
  rooted at `/srv/data` would claim `/srv/data-1`. Appending the separator before comparing is what makes it a component
  match. `cmdr-fs`'s `RemoteRoot::to_remote_path` defends the same boundary on the Rust side, for the same reason.
- **A root that already ends in a slash.** A remote volume is rooted at `<prefix><server-side root>`, so one rooted at
  `/` spells itself `sftp://test_user_1@testnas.local:22/`. That is the DEFAULT for SFTP, WebDAV, and ADB, not an
  oddity.

The second shape is why `toVolumeRelativePath` trims the root before slicing. It used to slice by raw length, which ate
the separator and prefilled the copy destination with `home/test_user_1/…`; `validateDirectoryPath` rejected it as
relative and `handleConfirm` refused to dispatch, so Copy silently did nothing on every SFTP server rooted at `/`. A
volume rooted at a subfolder carries no trailing slash and worked fine, which made it look intermittent.

`isPlainFilesystemPath` is that guard. It answers false for every virtual-volume URL and for `~`-rooted and relative
paths, since none of them resolves without a base the OS API lacks. Its live caller is the search-results clipboard
refusal (`file-explorer/pane/file-operations/clipboard-operations.ts::snapshotClipboardRefusal`), where a snapshot row
can name a file on an MTP storage or an ADB device: `NSURL::fileURLWithPath` reads an unknown scheme as a RELATIVE path
and returns a file URL under the process working directory, so a missing check ships a mangled path rather than a
refusal.

## The app-path grammar

`grammar.ts` holds it, and its module doc is the canonical statement: an app path is a scheme URL, or a `/`-separated
absolute path whose first component is the root. The roots are `/` on macOS and Linux, and on Windows a drive (`C:/`,
letter uppercased) or a UNC share (`//server/share/`, ONE root component). Each drive and share is its own volume, so a
path names its volume the way a remote volume's `<scheme>://` path already does (`cmdr-fs`'s `remote_paths.rs`). The
decision and the rejected alternatives (volume-relative `/Users/test_user_1` plus a volume id, native `\` on the wire,
MSYS-style `/c/Users`) are D1 in `docs/specs/windows-port-plan.md`.

Choices the grammar makes, each pinned by a row in `crates/cmdr-fs/src/volume/path_grammar_cases.json`:

- **The flavor is the LOCAL backend's, so it follows the platform.** `C:/Users` is a relative POSIX path on macOS and
  Linux, where it stays unknown (a drive-shaped path typed there is rejected as relative, as before), and
  `//server/share` is POSIX `/server/share`. On Windows a bare `/x` is no app path, and neither is anything holding a
  `\`.
- **A root has no parent inside its volume.** `parentInVolume` answers `null` there; `parentOf` / `parentOrRoot` keep
  the old convention, a root being its own parent (`/` → `/`, `C:/` → `C:/`). What "up" from `C:/` shows is the pane's
  question, not the grammar's.
- **`.` and `..` resolve lexically, clamped at the root**, as `remote_paths.rs` does on the Rust side. No `stat`.
- **`//?/` and `//./` are refused**: they're Win32's device namespaces, not shares.
- **A scheme URL keeps plain slash arithmetic.** Where its root sits is its volume's business, so the grammar answers
  `null` for its root, root-ness, and segments. One floor: `parentOrRoot` never cuts into the authority, so
  `s3://k@host:443/bucket` → `s3://k@host:443/` (the backend's spelling of an authority root), which is its own parent.
  Below it the arithmetic gave `s3://k@host:443`, then `s3:/`, which the backend refuses as "a path with no root"
  (David's QA, 2026-11-26: `..` from an S3 account's bucket list). A bare `smb://` is its own parent.

## Showing and typing a path

`shownPath` is the one formatter from a wire path to what a person reads: `C:\Users\test_user_1`, `\\server\share\x` (a
share's root without its trailing `\`), and every other text unchanged. It reaches the screen through three doors:

- `#lib/utils/display-path`'s `displayPath` (every shown path: the breadcrumb readout, tooltips, dialogs, toasts, the
  operation log, `useShortenMiddle`), and `copiedPath`, so Copy path pastes `C:\Users\test_user_1` on Windows.
- `t()` runs it over each param its caller marked with `pathParam(…)` (`intl/messages.svelte.ts`), and over nothing
  else: a formatted message is prose, where a `/` may be "and/or", and a guess read a drive's name (`C:`) as `C:\` and
  an `a//b` as a share (#1118). An unmarked path param reads with `/` on Windows, which is honest; a guessed one mangled
  text. Off Windows it's a no-op.
- The breadcrumb's separator glyph and its segment tooltips (`shownSeparator`).

The other direction is `fromUserInput`: on Windows both `\` and `/` separate and a local path comes out normalized
(`c:\Users\` → `C:/Users`); on macOS and Linux the text is untouched, since `\` is a legal filename character there. Go
to path's resolver call and `validateDirectoryPath` use it. `typedSeparators` is its first half alone (separators
turned, nothing normalized), for the transfer destination, where a trailing separator means "into this folder".
`validateShareNamed` refuses `\\server` with no share there, which the grammar reads as no path at all.

## Case sensitivity is the volume's

`VolumeInfo.caseSensitive` comes from Rust (`LocationInfo.case_sensitive`, answered per OS arm behind
`crates/cmdr-volumes/src/discovery/platform/`: `crates/cmdr-volumes/src/discovery/DETAILS.md` § "Case sensitivity").
`isPathOnVolume`, `pathRelativeTo`, and `samePath` take it as `{ caseSensitive }` and fold case (and Unicode form) only
when it says `false`; without one they compare exactly.

Few call sites pass it, on purpose. Most frontend path comparisons compare two spellings the BACKEND produced (a
listing, a tab, a favorite, a volume root), and the backend spells one file one way, so the exact compare is right on
any volume. Where a person's typing meets a listing, the comparison is case-insensitive by design on every volume:
type-to-jump (a search) and `validateConflict` (a case-only twin is worth a warning even where it's legal).

Typed text meets a volume in one place, `listedOsVolumeHolding` (`file-explorer/pane/volume/volume-holding.ts`), which
the transfer dialog and navigation both ask. A drive or share root needs no fold: the grammar uppercases the drive
letter, so `d:\backup\x` lands on `D:/` (#1118). A volume mounted at a FOLDER (`C:/Mounts/Data`) does, and whether
`c:\mounts\data` names that folder is up to the disk the folder is ON, ❌ never the mounted volume: a FAT stick folds,
but at `/media/x/Data` on a Linux disk, `/media/x/data` is another folder. The match comes back spelled on the volume's
own root, so everything after it (`isPathOnVolume`, `toVolumeRelativePath`, `anchorOnVolume`) compares exactly.

## The escape

The backend spells a native name that isn't valid Unicode text (raw bytes from a Linux disk, SFTP, or NFS; an unpaired
UTF-16 surrogate from Windows or SMB) losslessly, one plane-16 private-use code point per rejected unit: byte escapes
U+10FE80–U+10FEFF, unit escapes U+10E800–U+10EFFF. The design and its rejected alternatives live in Rust's twin,
`crates/cmdr-fs/DETAILS.md` § "App paths"; this is the frontend's half.

- **It's an address.** `FileEntry.path` and `FileEntry.name` carry the escaped spelling, and the listing protocols
  address rows by name (the cursor, a resort's selection, rename validity, a transfer's known conflicts), so every
  string goes back to the backend exactly as it came. The frontend never makes or respells one: typed text is the
  backend's to escape as literal text.
- **It's never shown.** `shownName(name)` and `displayPath(text)` (via `withoutEscapes`) render each escape as U+FFFD,
  what the lossy spelling always showed. `displayPath` maps escapes over ANY text, and `t()` passes its whole result
  through it, so a name param (`{name}` in "Delete {name}?") is covered as well as a `pathParam`. "Copy path" shows
  U+FFFD too: no text clipboard can hold a raw byte. Copying FILES hands the OS file URLs the backend builds from the
  native path.
- **The name sinks** that read a row's `name` without `t()` or `displayPath` call `shownName` themselves: the Name and
  Ext cells (`getNameColumnText`, `extCellText`, so the column measurer agrees), Brief's name cell and tooltips, a row's
  accessible name (`fileRowName`), the status bar (`SelectionInfo`), drag images and the drag overlay, tab labels, and
  the transfer and source-list dialogs' folder labels (`shownFolderName`; `getFolderName` stays the row's spelling for a
  prefill or a default leaf). The native context menu's labels are built in Rust from the name the frontend sends (an
  address, which it also acts on), so Rust shows them through `shown_name` (`menu_label_name`), as it does Brief's text
  width measure and the "Open with" refusal's file name. The Linux catch-all
  `apps/desktop/test/e2e-playwright/escape-catch-all.spec.ts` fails on a sink that forgot.
- **Rename shows the shown name; the backend reads the edit.** The editor's prefill and its "unchanged" check are
  `shownOriginalName(target)`: an escaped `originalName` never equals its prefill, so comparing with the address would
  rename `caf\xe9.txt` to `caf\u{FFFD}.txt` on a bare Enter. The rename and its validity check send the source's address
  plus the edited TEXT, and the backend builds the name (`RenameTarget::edited`, over `AppNameBuf::from_edit`): what the
  person left untouched keeps its own code points, so renaming only the extension of `caf\xe9.txt` lands `caf\xe9.md`,
  and only what they typed is read literally. An extension never holds an escape (`file-extension.ts` takes ASCII
  letters and digits), so the extension checks read the address safely.
- **The transfer box shows; the backend maps back.** The Copy / Move / Compress destination box holds the shown form of
  its prefill, and the backend reads the text back to an address against the prefill and the sources
  (`edited_destination`), so an untouched or partly edited box never renames an escaped name. The frontend never maps
  shown text to an address itself. `transfer/DETAILS.md` § "The box shows text, `editedPath` is the address".
- **Arithmetic is safe.** An escape is one code point (a surrogate pair in UTF-16), never a `/`, so `parsePath`,
  `joinPath`, `parentInVolume`, `basenameInVolume`, and `pathRelativeTo` can't cut one. Private use has no case mapping
  or decomposition, so `foldedForCompare` leaves it alone. `shortenMiddle` runs on shown text, where every escape is
  already U+FFFD.
- **Length is native.** A 255-byte or 255-unit name limit counts one per escape (it stands for one byte or one unit):
  `nativeNameLength(name, 'bytes' | 'units')`. `TextEncoder` would count four bytes each. `filename-validation.ts`'s
  `lengthIn` measures every name and path limit through it, so a parent path holding an escape measures natively.
- **The shared rows**: `path_grammar_cases.json`'s `escapes` table runs here (`escape.test.ts`: parent, basename, join,
  `displayPath`, `shownName`) and in Rust, which also checks the canonical form and the refusals.
