# App path plan

App paths (`/`-separated and self-rooted: `/Users/x`, `C:/Users/x`, `//server/share/x`, `sftp://u@h:22/srv/x`,
`mtp://…`) used to travel through the Rust code as `std::path::Path`/`PathBuf`, so on Windows every `join`, `parent`,
`file_name`, `components`, `starts_with`, and `display` applied Windows rules: remote and virtual paths gained `\`,
`a:b` read as a drive, and drive paths got reparsed. This plan replaces them with a typed app path that the `Volume`
trait takes, so a native path can't go where an app path belongs.

- Issue: [#1225](https://github.com/getcmdr/cmdr/issues/1225) (the index's share, #1232, is closed). Part of #942, the
  Windows port. The live Linux data-safety bug it fixes on the way (an action on a non-UTF-8 name misses it or hits a
  `\u{FFFD}`-named sibling): [#1236](https://github.com/getcmdr/cmdr/issues/1236).
- Decided by David (2026-11-18): option (a) in #1225, a typed app path in the `Volume` signatures (D6 in
  `docs/specs/windows-port-plan.md`). Consumers that mean "this machine's local volume" name `cmdr_local::LocalVolume`.
- Shape of this doc: `docs/guides/multi-agent-refactors.md` § "The loop".

## Status

Shipped, each after an adversarial review: the type (`crates/cmdr-fs/src/app_path/`), the behavior pins, the neutral
`LocalVolume`, the trait flip (#1276), `cmdr-fs` internals (#1282), the network backends (#1294), the device backends,
the virtual volumes and leaf crates, `cmdr-local` (#1293), `cmdr-index` (#1232), `cmdr-multi-rename` and
`cmdr-listing-wasm`, most of the app (listings, file system, tools, the write engine's starts, #1406), and 10f's
groundwork (#1310's listed-text door, the per-volume namer, `to_text` / `from_text` #1524, the operation log's escape
mark). Left: § "What's left" below.

The durable design lives beside the code; this spec holds only what's still open:

- The type, its arithmetic, the escape, the native boundary, comparison, the decisions it rests on, and its invariants:
  `crates/cmdr-fs/DETAILS.md` § "App paths" (and its § "Typed `..`: the volume answers it").
- The frontend half (the escape on the wire, `shownName`, `displayPath`): `apps/desktop/src/lib/path/DETAILS.md` § "The
  escape".
- The IPC edge (`from_wire`, a trailing `/`, a refused `..`): `apps/desktop/src-tauri/src/commands/DETAILS.md` § "Sent
  paths". An agent's paths: `apps/desktop/src-tauri/src/tools/DETAILS.md` § "An agent's path".
- The listing engine's edge and why a row's name is an address: `crates/cmdr-listing/DETAILS.md` § "App paths at the
  engine's edge".
- The operation log's escape mark and root shapes: `crates/cmdr-operation-log/DETAILS.md`.
- The bridge meter and the text budgets: `scripts/check/checks/DETAILS.md` (app-path-std-bridge).

## Loud rules

These hold for every remaining step.

1. **macOS and Linux behave byte-for-byte as before**: same listings, same paths on the wire, same rows in every store,
   same sort orders. ❌ Never edit a pinned expectation to green a conversion; if a pin is wrong, stop and tell the
   lead. The deliberate exceptions each land as their own commit with a before/after pin (the lossless non-UTF-8 name in
   10f is the one left).
2. **❌ Never lossy past the OS boundary.** A native name or path the type can't hold losslessly is a typed refusal
   (`NotAnAppPath`, a counted skip in a walk), never a `to_string_lossy` spelling: a lossy path can name a DIFFERENT
   file. `FileEntry.name` carries the same spelling as the path's last name, because the listing protocols address rows
   by name (`crates/cmdr-listing/DETAILS.md`). Only SHOWN text is lossy (`shown()`, `shownName`, `displayPath`).
3. **The wire doesn't change.** `FileEntry.path`, every IPC DTO, and `bindings.ts` stay `string`.
4. **No store migrations.** Persisted formats keep their exact serialized shape.
5. **❌ No `From<PathBuf>`, `From<&Path>`, `AsRef<Path>`, `AsRef<OsStr>`, or `Deref<Target = Path>` on the app path
   types, ever**, not even "temporarily".
6. **Escapes stay off until 10f's gate is in** (`ESCAPES_LIVE` is `false`), and turning them on is one-way in practice
   (§ 10f).

## One file, several app paths (Windows)

App path `Eq` keeps a file's Windows aliases (`D:/x`, `//localhost/D$/x`, `subst`, junctions, 8.3) apart on purpose, so
nothing may decide "same file" or "inside" by app path. The rules, and the identity walk that closes the loopback-share
recursion (#1639), live in `crates/cmdr-operations/src/transfer/volume/DETAILS.md`.

## Keeping it that way

- **The type** does most of it: no `Volume` method takes a `Path`, and nothing turns a `Path` into an `AppPath` without
  a named constructor.
- **`app-path-std-bridge`** (new check, milestone 3, Go check runner): counts `legacy_unchecked` and `as_std_legacy` per
  file in a shrink-wrapping allowlist. It's the progress meter during the conversion; at zero, milestone 11 deletes both
  functions, and the check stays as a ban on `Path::new(<x>.as_str())` and `OsStr::new(<x>.as_str())`. Its
  `wrapperCalls` budget counts each call through a named wrapper over the bridge (`std_of`, `into_std`, `on_volume`,
  `seam_path`, `engine_path`), so the meter reads direct plus wrapper crossings (#1469), and its `stdJoin` budget counts
  the write engine's untyped `std::path` joins of a name onto a folder, the Windows `/share\name` trap.
- **The escape gate** (added in the type's review, 2026-11-18; rebuilt after its second review, the lead's decision 2).
  The hazard: app TEXT holding a live escape turned into a `std::path` value carries the escape's own UTF-8 bytes, so
  `std::fs` opens a file literally named with it (`/d/caf\u{10FEE9}` becomes four byte escapes, a "not found", or a
  write under a mangled name). For a non-UTF-8 name that's no worse than today's lossy text (which names the U+FFFD
  sibling), but for a valid-UTF-8 name holding a plane-16 code point it's a regression, so escapes must not exist until
  no app text can reach a `std::path` constructor.
  - **❗ A text scan can't be that gate, and doesn't pretend to be.** Review 2 (N2) found the first scan's 101 sites a
    fraction: no lexical rule sees app text arrive through a `let`, a closure, `.into()`, an `impl AsRef<Path>`
    parameter, or a `format!` join. So `app-path-std-bridge`'s text budgets are a TRIPWIRE and a meter: `appTextToPath`
    (a `FileEntry.path`/`.name` or an `.as_str()` handed to `Path::new`, `PathBuf::from`, `OsStr::new`,
    `OsString::from`, or `ChildName::new`; 101 when seeded) and `pathFromBareText` (a bare path- or name-shaped
    identifier, `PathBuf::from(&path)`, `Path::new(&dest_dir)`, or `.map(PathBuf::from)`; 973 when seeded in the second
    review, many native). While either is above zero the check refuses a production escape producer, whatever its
    spelling: a call, a function pointer (`.map(AppPathBuf::from_native)`), or a bare `escape_bytes(` after a `use`. It
    also refuses outright (production and tests) OS text handed to an app-spelling door on one line
    (`AppName::from_app_spelling(os.to_str()?)`, `from_normalized(&p.to_string_lossy())`; N5).
  - **The sound gate is the type's**, in two halves. (1) **No conversion**: no app-path type implements `AsRef<Path>`,
    `AsRef<OsStr>`, `AsRef<str>`, `Borrow<str>`, `Deref<Target = str>`, `Into<PathBuf>`, `Into<OsString>`, or
    `Into<String>`, held at compile time (`app_path/tests.rs`, `no_app_path_type_converts_to_std_path_or_its_text`), so
    `Path::new(&p)`, `PathBuf::from(p)`, `.into()`, and an `impl AsRef<Path>` parameter fed a TYPED value don't compile.
    That's sound for every carrier that is typed, so 10a–10e make every carrier of app text typed: `FileEntry.path` and
    `.name` (10f's first commit, before any producer), every IPC parameter (`from_wire` at the command edge, 10c), and
    every store read. (2) **The exits, banned by type**: the only ways back to text are `as_str`, `into_string`, and
    `Display`. 10f's second commit adds them to `clippy.toml`'s `disallowed-methods` (type-resolved, so a function
    pointer or a `let` hop can't hide one) and replaces `Display` with a `wire()` view under the same ban, with a
    per-site `#[expect(clippy::disallowed_methods, reason = "…")]` only at the IPC serializer, the store writers, and
    `LogPrivate`. With both halves on, an escape can reach a `std::path` constructor only through a reviewed `expect`.
  - **Until then, the non-escaping crossing**: `AppPathBuf::from_native_unicode` and
    `AppNameBuf::from_native_os_unicode` are `from_native` for a name that is plain Unicode text, and a typed refusal
    (`NotAnAppPath::NotUnicode`) for one that would need an escape. They make no escape, so they aren't producers.
    Milestones 9, 10a, and 10b cross with them; on `NotUnicode` the caller keeps that child native (its `PathBuf`, or a
    bridge value) and counts it, ❌ never drops it. 10f swaps each for `from_native`.
  - `legacy_unchecked` escapes a non-UTF-8 path too, so the bridge stays lossless, and it isn't counted as a producer:
    its escapes go back to the OS through `as_std_legacy`, the transition's only exit for a bridge value, and its text
    exits fall under (2). Counting it would block milestone 4, the flip, which is all bridge calls.
- **`app-path-native-crossing`** (new check, milestone 11): `to_native` and `from_native` only in allowlisted files (the
  native boundaries above), shrink-wrapping.

## What's left

### The write engine (10a's remainder)

- **Left**: the create and rename-validity entry points (`create_*_managed` and `check_rename_validity_impl` still take
  the parent as text, so `create.rs` holds 8 tripwire sites and `validity.rs` 2); the same-volume engine's `std::path`
  body (`move_same.rs`, `rename_merge.rs`); `ClaimedNames` and the placeholder release (`std::path` keys: on Windows
  `a\b (1).txt` and `a/b (1).txt` hash as one key, so a claim can shadow the other; a leftover placeholder at worst);
  `scan_walker`'s cached walk (10f's lossless row); the volume namer's lossy read of a non-UTF-8 name
  (`AppNameCandidates`, 10f). #1316's native namer is lossless now (`NameCandidates`).
- **The zip question** (David's call): a move of a remote `x\a.txt` into a zip on Windows once replaced and lost data
  (the pull's scratch split it into `a.txt`, an Overwrite replaced the zip's `a.txt`, and `x\a.txt` plus `y\a.txt`
  pulled onto one scratch file before the move deleted both originals), and a remote name that isn't UTF-8 was skipped
  by the pull yet deleted by the move on every host; both are refused per item now, counted, and kept. macOS and Linux
  still land `x\a.txt` as its own entry, as fresh compress pins; how a zip on Windows should name it is open.
- **Found, not fixed** (each a refusal, a label, or a design call): `validation::first_shared_name` refuses remote
  `x\a.txt` and `y\a.txt` as sharing a name, and `name_rules::ends_in_dot_name` reads `foo\..` as `..` (refusals);
  progress labels and summary names in `rename/bulk.rs`, `delete/volume_walker.rs`, `delete/already_gone.rs`,
  `summary.rs`, `types/leftovers.rs`, `left_in_source.rs`; `transfer_tree/model.rs`' `components()` attribution;
  `rollback.rs:275` and `fresh_compress.rs:252` refresh a pane by the `std::path` parent.

### The listing host seam (10c and 10d's remainder)

`cmdr_fs`'s `ListingHost` and the `Listings` methods behind it (`directory_changed`, `authoritative_listing`,
`cached_entries`, `listings_for_path_on_volume`, `location`, `open_listing_paths`, `refresh_archive_listings`) keep
`std::path` at one crossing (`cached_listing.rs::{from_host_seam, to_host_seam}`). Typing them puts a crossing in each
of `cmdr-operations`' oracle callers (`scan_walker`, `scan_oracle`, `conflict_preflight`, `look_alike`,
`scan_preview/volume`, `delete/volume_scan`, `archive_edit/engine`) and in multi-rename's `name_rules_at`, so it lands
with the write engine's typed starts. `CoveredEntry.path`, `rename_dir_as_app_path`, `counted_dir_as_app_path`, and
`routing::lexical_spelling` (until `cmdr_git::portal_route` takes an app path, as `cmdr_fs::restic_view` does since
#1308; `cmdr-git`'s surface is capped, David's call) wait on the same step.

### The escape on the wire and in the frontend (10f's scope)

Review round 2 followed the escaped string to every stop. Byte-identical for every path and name that's valid UTF-8 and
holds no plane-16 private-use code point: the escape function is the identity there (property-tested in milestone 3), so
99.99% of rows, every persisted value, and every fixture keep their bytes.

**The wire.** `FileEntry.path` and `FileEntry.name` both carry the escaped spelling (loud rule 2); every IPC string that
holds a path or name (`cursorFilename`, `selectedPaths`, `preKnownConflicts`, `oldName`, operation events, the operation
log's rows) carries what the backend spelled. Until now those strings held `\u{FFFD}` in place of each invalid byte
(`to_string_lossy`). `bindings.ts` is unchanged: every field stays `string`.

**Persisted values** made before the change hold the lossy spelling for those few names. Each keeps its bytes (no
migration, loud rule 4) and behaves as it does today, which is to point at a lossy name:

- **Tabs and closed tabs** (`path`, `cursorFilename`): a tab inside a non-UTF-8-named folder reopens at the nearest
  ancestor that exists, as it does today; a lossy `cursorFilename` finds no row, or, through `row_of_any_spelling`, a
  unique look-alike. Accepted: the cursor is a convenience, and nothing acts on it unseen.
- **Favorites and recents** (go-to-path's `RECENT_PATHS`, recents): an old entry naming such a folder opens what it
  opens today (nothing, or the `\u{FFFD}` sibling); re-adding the favorite stores the escaped path. Accepted.
- **The drive index and media index**: caches; one remove and one add per such name, then convergence (pinned in 10b).
- **Importance** (`visits.path`): the visit history of those few paths starts over. Accepted.
- **The operation log**: old rows for those names stay unrollbackable, as they are today; new rows roll back. ❗ The
  reverse case is a data-loss one (review 2's N7, decided by the lead, 2026-11-18): an old row can hold a plane-16 code
  point as LITERAL text, and read live `[U+10FEC3, U+10FEA9]` names `é`, a real, different file, so a rollback could
  delete it. So the log stamps an escape mark in its `meta` (`escape_mark_last_literal_op_id`, the newest op id on
  record, once, at the first open with `cmdr_fs::app_path::ESCAPES_LIVE` true), and rows at or below it read through
  `AppPathBuf::from_literal_store` (`crates/cmdr-operation-log/DETAILS.md` § "The escape mark"). Shipped with the type's
  second review; inert until 10f flips the const. Tag writes journal here, so the tags undo is covered too.
- **Why the other stores need no mark** (each checked in the type's second review): an old value read live names a
  different path only if it literally holds a plane-16 code point, and none of them acts on a file unseen. Tabs and
  closed tabs, favorites, recents, and go-to-path's recent list only NAVIGATE: the pane shows what it opened, and
  nothing is changed without a person seeing it. The drive index, media index, and importance are caches checked against
  the disk: a wrong key is one remove and one add, then convergence. Ask Cmdr transcripts hold shown text, which never
  re-addresses.
- **Ask Cmdr chat transcripts**: hold whatever text the agent saw (shown form, below); nothing re-addresses from them.

**Display.** Every surface renders an escape as U+FFFD; ❌ never the raw private-use glyph (a box, or nothing):

- Through `displayPath` (which every shown path already uses: the breadcrumb, tooltips, dialogs, toasts, the
  operation-log viewer, `useShortenMiddle`): it maps escapes to U+FFFD over ANY text, since a plane-16 code point never
  means anything in prose, before `shownPath`.
- `t()`: maps escapes in EVERY param, not only `pathParam`s (a name param like `{name}` in "Delete {name}?" is as
  likely), for the same reason.
- `shownName(name)` (new, `lib/path`): the listing's name column (Full and Brief), the Brief columns' text-width measure
  (`get_brief_column_text_widths` measures in Rust: it measures `shown_name`), the rename editor's prefill, search
  results, the selection summary, drag images, and the native menu labels the backend builds (`shown_name` in Rust).
- Copy path: `copiedPath` passes through `displayPath`, so the clipboard gets the U+FFFD text a person saw. It can't
  round-trip to the file (no text clipboard can hold a raw byte), as today. Copy FILES and drag-out hand the OS file
  URLs built from `to_native` (percent-encoded raw bytes in `text/uri-list`, `NSURL` from the native path), so other
  apps get the real file: built from the app path, ❌ never from the shown text.
- Logs and crash reports: `Display` is the escaped wire spelling inside `LogPrivate`; fine for a log, and reports redact
  paths anyway.
- **The catch-all**: a Linux E2E (`desktop-e2e-linux`, not built yet) lists a fixture folder holding `caf\xe9.txt`,
  opens rename, the delete dialog, the operation log, and search on it, and asserts the DOM's text holds no code point
  in U+10E800–U+10EFFF or U+10FE80–U+10FEFF and shows `caf\u{FFFD}.txt`. A sink that forgot `shownName` fails it.

**Frontend arithmetic.** `lib/path` splits on `/` and slices at `/` boundaries, so an escape (one code point, a
surrogate pair in UTF-16) can't be cut there. Checked, each safe: `parsePath`/`normalizePath`/`joinPath` (split and join
on `/`), `foldedForCompare` (private use has no case or decomposition), `pathRelativeTo` (slices at the ancestor's
length, which ends on a code-point boundary), sorting (the backend sorts; `localeCompare` on favorites puts escapes in
one consistent spot), and URL encoding (no path is URL-encoded: `cmdr-media://` carries tokens; a scheme path's `%XX` is
the backend's). Not safe: `shortenMiddle` slices by UTF-16 unit and can cut ANY surrogate pair, an emoji today (a
separate live bug, reported to the lead in review round 2); it runs on shown text, where every escape is already U+FFFD
(BMP), so the escape adds no new case, but the emoji one is live. The shared case table gains escaped rows (milestone
3): join, parent, basename, `shown` (U+FFFD), `normalized` (canonical), and a non-canonical row (`[U+10FEC3, U+10FEA9]`
normalizes to `é`), written as JSON `􏻃`-style surrogate-pair escapes so the file stays ASCII.

**Input.** Typed text never carries an escape (`crates/cmdr-fs/DETAILS.md` § "App paths"): go-to-path, rename, new file
and folder, the transfer destination, and the CLI go through `from_person_typed` (go-to-path), `from_external_text` (the
CLI), or `AppNameBuf::from_typed` (one name). Paste and drop of FILES arrive as native paths or file URLs and cross at
`from_native` (escaping). Deep links arrive as text: `from_external_text`. Rename's "unchanged" check compares the
edited text with `shownName(originalName)`, ❌ never `originalName` (an escaped original never equals its prefill, so
Enter would rename `caf\xe9.txt` to `caf\u{FFFD}.txt`); a real edit lands the typed text, U+FFFD included, which is the
honest outcome of renaming what the person saw (and the usual way to fix such a name). `validateFilename`'s 255-byte
rule measures the escaped name by its NATIVE length (one byte per byte escape), ❌ never `TextEncoder` over the escape
(four bytes each): a `nativeNameLength` helper next to `shownName`.

**Agent surfaces** (the MCP server's tool outputs, Ask Cmdr's context). A model can't be trusted to echo a plane-16 code
point back intact, and a mangled echo of `caf<escape>.txt` as `caf\u{FFFD}.txt` would hit the sibling. So:

- Outputs show a path or name holding an escape in its shown form, plus an `unaddressable: true` flag on that entry
  (`docs/` for the MCP tools say what it means: act on it in the app).
- An input path whose name holds U+FFFD is checked against its folder (one listing, only when U+FFFD is present): if a
  sibling's `shown_name` equals it while its real name differs, the tool refuses typed (`AmbiguousName`), even when a
  file with the literal name exists, since the agent saw both rows as one spelling. Not built yet.

### 10f. The escape lands

- **Size**: M. Added in the type's review (2026-11-18): the escape producers used to ride 6, 7, and 9, which land before
  the consumers stop turning app text into `std::path` values; an escape reaching one of those sites opens a file
  literally named with the escape code point (§ "Keeping it that way", the escape gate).
- **First, the type-level gate** (§ "Keeping it that way"), two commits before any producer: `FileEntry.path` and
  `.name` become typed (the last untyped carriers; IPC parameters went typed in 10c), then `as_str`, `into_string`, and
  the `Display` replacement go into `clippy.toml`'s `disallowed-methods` with a reasoned `expect` at each IPC, store,
  and log exit. The JSON exits too (#1524 follow-up): `AppPathBuf`'s `Serialize` still writes `as_str` and its
  `Deserialize` reads through `from_wire`, while the app's literal-reading doors read text through `from_text`, so while
  escapes aren't live a name literally holding an escape-range code point that crosses to the frontend and back can name
  another file. Make the serde pair `to_text` / `from_text` (`crates/cmdr-fs/DETAILS.md` § App paths, the `to_text`
  bullet), with a lossless fallback for a name that isn't Unicode, which `to_text` refuses.
- **Scope**: every escape producer, each in its own commit: every `from_native_unicode` / `from_native_os_unicode` that
  9, 10a, and 10b left becomes `from_native` / `from_native_os`; `cmdr-local`'s readers and walks spell a non-UTF-8 name
  (Linux bytes, Windows unpaired surrogates) losslessly, `FileEntry.name == path.file_name()`, with the frontend's name
  sinks (`shownName`, `nativeNameLength`) and the Linux DOM catch-all, which is loud rule 1's first exception (milestone
  9's text on it moves here, its pins (f) flip here); SFTP's byte escapes (6); SMB's unit escapes (smb2 hands a lone
  surrogate up in its own NUL-led spelling since 0.43.3; `cmdr-smb` maps it at its boundary); NFS's choice (6). ❗
  First, #1310: a literal escape-range name reaches the remote and device backends escaped from the app and literal from
  their own listings, so one door must make the two spellings one before any producer goes live.
- **Gate**: the type-level gate's two commits are in and clippy is green with them; `app-path-std-bridge`'s
  `appTextToPath` and `pathFromBareText` budgets are empty (the tripwire refuses a production escape producer
  otherwise); and 10a–10e are landed.
- **DONE**: #1236 closes; the escape gate's budget stays empty for good (the check keeps refusing a new site).
- **Left from the groundwork**: in the app, `tools/sensitive.rs` (#1371), `tags_io` (10f), and
  `native_drag/fulfillment.rs` (#1310) still cross text. #1355 closed the trait-walk and MTP holes: the network walks
  list a row by its listed name (`network_scanner::row_path` / `child_of`), MTP's index feed hands over the app's
  spelling, and `MutationEvent`'s names are listed row text on every backend (`crates/cmdr-fs/DETAILS.md`, the
  `patching.rs` bullets). Still open in the index: its stored text is the LISTED text (`app_text`), while a cover root
  (`lifecycle/cover/ground.rs`) and the read side (`index_read_path`) take a pane's app text, so a frontier root or a
  pane path under a folder named with an escape-range code point still misses; 10f decides the index's spelling.
- **10f retires every `app_text::as_std_path_text` use first** (app text byte for byte into an engine keyed by
  `std::path` text; the escape gate can't see these, so they're listed here, and none may hand its value to the OS):
  `file_system/git/commit_counts.rs` (two: the portal's rows), `listing_index_sizes/count/mod.rs` (the view-row check),
  `about/route.rs` (the snapshot's portal read), `about/history.rs` (the operation log's lookup),
  `tools/read/inspect/mod.rs` (the routed and materialize seams; its plain read crosses through `app_text::native`),
  `tools/read/inspect/archive.rs` (two: the archive seam, whose `std::fs::metadata` of the archive file is that seam's
  own crossing), `commands/wire_path.rs` (`as_sent_std_path`, which `commands/file_system/drag/platform/macos.rs` uses
  for a promise drag's rows, #1310), and the cells `tools/read/inspect/archive_tests.rs`,
  `file_viewer/materialize_test.rs` (three), `search/live/tests.rs`, and `search/live/walked_tests.rs`. The review on
  #1379 moved Open with, Services, a local drag's file URLs, the inspect tool's plain read, and a favorite's icon off
  these and the mount door onto `app_text::native`, and `open_mock` records text with no crossing at all.
- **If `ESCAPES_LIVE` went on and then back off** (answered 2026-11-23, from the code): the switch is one-way in
  practice; ❌ never ship an off build after an on build without first making every store below carry its own mark.
  - **The operation log**: the first live open stamps `escape_mark_last_literal_op_id` once
    (`crates/cmdr-operation-log/src/store/escape_mark.rs`), and an off build never stamps or clears it. So every op an
    OFF build writes after the mark reads `Live`. A row naming a file literally called with an escape-range code point
    (valid UTF-8, rare) then decodes to a DIFFERENT name: the N7 hazard the mark exists for. Rollback re-verifies each
    item against its snapshot and skips drift or a gone original, so a delete or overwrite can't hit the wrong file, but
    a put-back (trash, move) whose target is free restores under the decoded name. The rows written WHILE live read
    right in the off build (the mark says `Live`, and `to_native` decodes escapes whatever `ESCAPES_LIVE` says). The fix
    if a round trip is ever needed: the mark becomes a list of op-id intervals (stamped at each switch), still no
    migration of row shapes.
  - **Recents, settings, favorites, tabs, and the frontend's stores** carry no mark: their text reads through
    `app_text::parse` / `from_wire`, which follow the CURRENT build's `ESCAPES_LIVE`. An entry saved live (a Go to path
    history row for `caf\xE9`, spelled with a live escape) reads in an off build as literal text, so it names a folder
    literally called `caf` + U+10FEE9: it opens nothing (`NotFound`), or, if such a folder exists, the wrong one. Saved
    off and read live is the mirror image. None of these stores feeds a write without a person's click on what it
    resolved to, so the failure is a wrong or missing place shown, ❌ never a silent write.
  - **The agent's proposal store and the drive index**: proposals refuse escape-range destinations at creation while off
    (`agent/store/proposals/mod.rs::typed_place`), so a live row read off refuses as `TargetMissing`; the index's stored
    text (`crates/cmdr-index/src/indexing/paths/app_text.rs`) keeps today's lossy spelling until 10f decides it.
- **The per-site list that gates 10f** (2026-11-23, this branch on top of `main` at `5b1c2b99ea`): every site the
  `app-path-std-bridge` tripwire counts, by the check's own regexes over its scanner roots (`apps/` and `crates/`, minus
  `examples/`, `build.rs`, and `crates/cmdr-fs/src/app_path/`). The budgets hold `appTextToPath` 42 and
  `pathFromBareText` 272: 314 sites, 57 of them in the app (1 + 56); 34 and 269 (303) after 10a's seventh pass, whose
  sites are off the list below. Each line names the site, its budget, its class, and whether it's a HAZARD (app text
  that can carry a live escape and reaches the OS or a volume as `std::path` bytes, so it opens a file literally named
  with the escape), then why it's still there, what removes it, and whether it needs an exemption.
  - **Classes**: 178 `test-fixture` (a cell or suite helper hands literal or app text to a `PathBuf`-taking helper; no
    hazard with ASCII literals, but the gate counts them), 45 `name-arith` (`extension`, `file_stem`, `parent`, a
    compare; nothing opened), 43 `engine-body` (production code keyed by `PathBuf`), 28 `native` (env vars, xattr keys,
    a DB or log file, mount tables, `hdiutil` output: not app text), 12 `demo` (`cmdr-listing-wasm` calling an engine
    API still keyed by `PathBuf`; no OS in a browser), 8 `pin` (`std::path` pins that go at milestone 11).
  - **The HAZARD sites are 10f's real blockers**, all `engine-body`: 37 at the snapshot, 26 left after 10a's seventh
    pass (2026-11-23, which took the 11 walker and destination sites, listed there). Left: in the app `tags_io.rs:98`,
    `native_drag/fulfillment.rs:338`, `tools/sensitive.rs:184`; in `cmdr-fs` `volume/server_side.rs:102`; in
    `cmdr-local` `platform/local_posix/scan.rs:57`; 13 in `cmdr-operations` (the create, rename-validity, and
    conflict-preflight-sources entry points still take text, `scan_walker`'s cached walk (it flips with the lossless
    row), plus `leaf_validation`, `target_names`, and `transfer_leaves` holding a new name as `OsStr`); and 8 in
    `cmdr-index` (stored frontier, branch, and rescan text handed to a walk, a stat, or the OS watcher). A walker's
    `legacy_unchecked(Path::new(&entry.path))` round trip isn't the identity once escapes are live: it re-escapes the
    escape as literal text, so the volume gets a mangled name.
  - **❗ The list is REGEX-SCOPED, so it undercounts the hazards.** The tripwire only sees an identifier named
    `path`/`name`/`dir`/`root` (or `*_path`…) or a `.path`/`.name` field on one line, so
    `PathBuf::from(&op.source_path)` and `Path::new(&expanded)` pass it. A sweep of every production `Path::new` /
    `PathBuf::from` / `OsStr::new` / `OsString::from` on a variable (2026-11-23, 173 sites off the list, read one by
    one; most are native: mount tables, env, CLI args, settings naming a binary, server roots) adds 27 hazards, plus 12
    `seam_path` crossings:
    - **Off the list, app or stored text reaching the OS or a volume** (27):
      `agent/suggested_ops/bridge/mod.rs:146, 475, 482, 505` (the approval's sources, rename rows, and leaf keys);
      `commands/agent/bulk_rename.rs:202, 203` (the reviewed rename's rows); `commands/wire_path.rs:139` (`checked`: the
      single trash and the rename pre-flight); `app_text.rs:78` (`as_std_path_text`, whose engines answer the OS on some
      seams, listed above); `commands/file_viewer.rs:116`; `clipboard/platform/macos.rs:98` (a paste's target);
      `priority/roots.rs:444` (a favorite's text as an index priority root); `services_menu/selection.rs:179` and
      `quick_look/platform/macos.rs:40, 73` (OS exits); `tools/actions/mod.rs:417` (an agent path's `exists`);
      `listing_index_sizes/count/measure.rs:87`; in `cmdr-operations` `create.rs:500`, and
      `types/transfer_leaves.rs:108`; in `cmdr-fs` `archive_format.rs:228` (the archive boundary split) and
      `twin_path.rs:150, 160` (an MTP twin's join); in `cmdr-viewer` `session.rs:293`; in `cmdr-index`
      `paths/app_text.rs:89` (the door the 8 above route through), `lifecycle/phases/stitch.rs:94`, and
      `watch/event_loop/live.rs:140`.
    - **The `seam_path` crossings** (a named helper over `legacy_unchecked`, counted once in `wire_paths.rs`), 14 at the
      snapshot, 11 left: `in_flight_sweep.rs:287, 404`, `create.rs:55, 71`, `archive_edit/engine.rs:104`,
      `create_numbered.rs:44`, `conflict_preflight.rs:195` (the sources), `rename/bulk/by_move.rs:84, 85, 214`, and
      `routing/destination.rs`'s fallback for a root or text the typed anchor has no reading for (Windows suites'
      native-rooted volumes). A `std::path` value the engine made from a typed path round-trips losslessly on macOS and
      Linux, but on Windows a POSIX volume's byte escape has no OS spelling, so `as_std_legacy` keeps its code point as
      text and `seam_path` re-escapes it as literal: a mangled name. 10 of the 11 are new here (`create.rs:55` is on the
      list).
    - **Corrected hazard count: 56** after 10a's eleventh pass (22 on the list, 25 off it, 9 `seam_path`: the
      preflight's sources, `leaf_validation`'s leaf join, `target_names`, and `transfer_leaves`' two went typed). **62**
      after 10a's ninth pass, milestone 1 (26 on the list, 26 off it, 10 `seam_path`: the two driver roots
      `journal.rs::record_volume_transfer_source` read are typed now); 64 after the eighth (26, 26, 12, those two new
      there); 62 before it (26, 26, 10); 76 at the snapshot (37, 27, 12), 15 gone with 10a's seventh pass:
      `resolve_dest_path` (off the list), the 11 walker and destination sites, and the `seam_path` crossings at
      `conflict_preflight.rs:142`, `routing.rs:686`, and `routing/destination.rs:41`, one new (the anchor's fallback).
      The demo's off-list sites (`cmdr-listing-wasm`'s `paths.rs:41`, `search.rs:263`, `tree.rs:129`) reach no OS, so no
      hazard. A regex can't make this list complete; the type-level gate (§ "Keeping it that way") is what can.
  - **27 sites need an exemption**, and the check has no directive for one today: env vars (`cmdr-adb`, the `cmdr-index`
    benches, the SFTP fixture's key dir), xattr key names (`cmdr-archive`, `cmdr-smb`, `cmdr-fs` caps tests), the SQLite
    and in-flight log file paths, `hdiutil` output, the SMB fixture's mount point, `rustic_core`'s `OsStr` node names,
    and the local trash's native records. Each either moves behind a named native door the scanner doesn't match (as the
    app's `src/native_text.rs` did) or takes an `allowed-…` directive, which is a check change and David's call.
  - **The exemptions to decide** (2026-11-25, after 10a's eleventh pass; "door" = a named native door in `cmdr-fs`, like
    the app's `native_text::env_path`; "directive" = a new `allowed-native-text: <reason>` the scanner honors):
    1. `cmdr-adb` `server.rs::locate_adb_binary`: the adb path from an env var is OS text: door.
    2. `cmdr-adb` `server/binary_search.rs::env_dir`: `ANDROID_HOME`-style env dirs are OS text: door.
    3. `cmdr-adb` `server/binary_search.rs::resolve`: a hardcoded native search path: door.
    4. `cmdr-fs` `sqlite_util.rs::database_files`: a DB's `-wal`/`-shm` siblings are the app's own files: door.
    5. `cmdr-operations` `in_flight_log_writer.rs::swap_in`: the ledger log's own file on local disk: door.
    6. `cmdr-index` `manager/start.rs::start_scan`: `CMDR_E2E_START_PATH` is OS text: door.
    7. `cmdr-index` seven benches and spikes: a root from an env var is OS text: door (one `env_path`).
    8. `cmdr-sftp` `volume/testing.rs::fixture_key_path`: the fixture's key dir env var: door (`var_os`).
    9. `cmdr-smb` `volume/test_support.rs::make_test_volume_full`: a fixture's local mount point: door.
    10. `cmdr-fs` `testing/disk_images/facts.rs::image_named`: `hdiutil` output is OS text: door.
    11. `cmdr-archive` `apple_double.rs::push_unique`: an xattr key, not a path: directive.
    12. `cmdr-archive` `read/tar.rs::pax_xattrs`: a PAX record's xattr key, not a path: directive.
    13. `cmdr-smb` `volume/copy_xattrs.rs::source_xattrs`: a stream name used as an xattr key: directive.
    14. Three test xattr-key literals (`cmdr-archive` two, `cmdr-fs` `caps_tests.rs`), not paths: directive.
    15. `cmdr-restic` `tree_tests.rs::file`: `rustic_core` takes node names as `OsStr`, upstream API: directive.
    16. `cmdr-operations` `delete/cloud_trash.rs::facts_from` and `trash_tests.rs:363`: trash records are local only
        (`trash_files_start` runs only on the local `root` disk, else `TrashNotSupported`, verified 2026-11-25 from the
        code): directive.
    17. The write engine's native joins (`stdJoin`, 76: the local engine, tempdirs, the in-flight ledger): per-site
        `allowed-std-join`, ❌ not a path-wide exemption, which would silence remote-reaching code that lands there
        later.
  - **The HAZARD entries of the per-site list** (line numbers at `5b1c2b99ea` plus 10a's later passes; they drift, so
    re-derive the full list with the check's regexes before acting; the non-hazard rows are test fixtures, name
    arithmetic, native text, and the demo):
    - `apps/desktop/src-tauri/src/file_system/tags_io.rs`
      - :98 pathFromBareText, engine-body, HAZARD: IPC Vec<String> paths go Path::new then legacy_unchecked (re-escapes)
        into volume tag calls. Goes with: typing the tags IPC params as AppPathBuf via from_wire at the command edge. No
        exemption.
    - `apps/desktop/src-tauri/src/native_drag/fulfillment.rs`
      - :338 appTextToPath, engine-body, HAZARD: volume-listed entry.name becomes ChildName, joined under native
        dest_path, written via std::fs. Goes with: AppName join for the source, native door (to_native) for the Finder
        dest. No exemption.
    - `apps/desktop/src-tauri/src/tools/sensitive.rs`
      - :184 pathFromBareText, engine-body, HAZARD: tool path text goes to resolve_existing (std::fs::canonicalize); an
        escape misses the realpath check. Goes with: the native door: to_native on a typed AppPath before
        resolve_existing. No exemption.
    - `crates/cmdr-fs/src/volume/server_side.rs`
      - :102 appTextToPath, engine-body, HAZARD: server-side walk queues child.path as PathBuf, legacy_unchecked
        re-escapes it for list_directory. Goes with: typing the walk's pending queue as AppPathBuf (child.path typed).
        No exemption.
    - `crates/cmdr-index/src/indexing/lifecycle/cover/mod.rs`
      - :512 pathFromBareText, engine-body, HAZARD: stored frontier text opened by local cover walk; cover walk
        (ensure_walkable, local walker) takes &Path root. Goes with: route through app_text::local_path, made
        escape-decoding (to_native) at 10f. No exemption.
    - `crates/cmdr-index/src/indexing/lifecycle/manager/branch_watch.rs`
      - :206 pathFromBareText, engine-body, HAZARD: branch text becomes OS watch paths; BranchWatchStart.paths:
        Vec<PathBuf> for DriveWatcher start. Goes with: map via app_text::local_path (escape-aware) or typed branch
        paths. No exemption.
      - :238 pathFromBareText, engine-body, HAZARD: branch text handed to inotify/FSEvents;
        DriveWatcher::watch_branch(&Path). Goes with: app_text::local_path (escape-aware) at the watcher seam. No
        exemption.
      - :321 pathFromBareText, engine-body, HAZARD: covered branch text handed to OS watcher;
        DriveWatcher::watch_branch(&Path). Goes with: app_text::local_path (escape-aware) at the watcher seam. No
        exemption.
    - `crates/cmdr-index/src/indexing/reconcile/verifier.rs`
      - :516 pathFromBareText, engine-body, HAZARD: stored new-dir text opened by subtree scan;
        scanner::scan_subtree(&Path, ...). Goes with: app_text::local_path (escape-aware) or scan_subtree taking stored
        text. No exemption.
    - `crates/cmdr-index/src/indexing/scanner/exclusions.rs`
      - :122 pathFromBareText, engine-body, HAZARD: stored path's parent text stat'ed via symlink_metadata;
        has_pseudo_fs_trio does std::fs::symlink_metadata(Path::join). Goes with: app_text::local_path (escape-aware)
        before the stat. No exemption.
    - `crates/cmdr-index/src/indexing/watch/event_loop/replay.rs`
      - :505 pathFromBareText, engine-body, HAZARD: deferred rescan text becomes an OS rescan root;
        Reconciler::route_must_scan_sub_dirs(PathBuf). Goes with: app_text::local_path (escape-aware) or route takes
        stored text. No exemption.
    - `crates/cmdr-index/src/indexing/watch/event_loop/verification.rs`
      - :119 pathFromBareText, engine-body, HAZARD: stored new-dir text opened by subtree scan;
        scanner::scan_subtree(&Path, ...). Goes with: app_text::local_path (escape-aware) or scan_subtree taking stored
        text. No exemption.
    - `crates/cmdr-local/src/platform/local_posix/scan.rs`
      - :57 appTextToPath, engine-body, HAZARD: listed entry.name goes OsStr::new into is_sidecar, which
        symlink_metadata's the sibling. Goes with: the native door: entry's native name kept from the walk, or AppName
        to_native. No exemption.
    - `crates/cmdr-operations/src/conflict_preflight.rs`
      - :183 pathFromBareText, engine-body, HAZARD: IPC `source_paths: Vec<String>` to `PathBuf` for `seam_path`,
        `stat_source_paths(&[PathBuf])`. Goes with: taking `source_paths` as `Vec<AppPathBuf>` and typing
        `stat_source_paths`. No exemption.
    - `crates/cmdr-operations/src/create.rs`
      - :55 pathFromBareText, engine-body, HAZARD: IPC `parent_path: &str` to `Path` then `seam_path` (re-escapes) for
        the archive gate. Goes with: `create_*_managed` taking `AppPathBuf` parent. No exemption.
      - :70 pathFromBareText, engine-body, HAZARD: `parent_path` text joined as `Path`, `seam_path` into
        `route_serving`. Goes with: `AppPath` join on a typed parent. No exemption.
      - :300 pathFromBareText, engine-body, HAZARD: `archive_boundary_candidate(&Path)` splits text; archive path feeds
        the edit driver. Goes with: `archive_boundary_candidate_at(&AppPath)` on a typed parent. No exemption.
      - :414 pathFromBareText, engine-body, HAZARD: `cmdr_archive::path_crosses_archive_boundary(&Path)` stats via
        `std::fs`. Goes with: host `OperationVolumes::path_crosses_archive_boundary(&AppPath)`. No exemption.
      - :418 pathFromBareText, engine-body, HAZARD: `check_new_name`/`name_rules_at` take `&Path`; `probe_local` stats
        it. Goes with: typing `name_rules_at` to `&AppPath`, `to_native` at `probe_local`. No exemption.
    - `crates/cmdr-operations/src/leaf_validation.rs`
      - :234 pathFromBareText, engine-body, HAZARD: chosen leaf joined onto `destination: &Path`; `stat` (`file_id`)
        opens it in `NamesAndInodes`. Goes with: typing leaves as `AppName` and `destination` as `&AppPath`. No
        exemption.
    - `crates/cmdr-operations/src/rename/validity.rs`
      - :159 pathFromBareText, engine-body, HAZARD: IPC `dir: String` into `name_rules_at(&Path)`; `probe_local` stats
        it. Goes with: `check_rename_validity_impl` taking `AppPathBuf` dir. No exemption.
      - :172 pathFromBareText, engine-body, HAZARD: `new_path` to `validate_path_length` and
        `check_sibling_conflict_via_volume(&Path)`. Goes with: `AppPath` join on a typed dir; typing the sibling check.
        No exemption.
      - :185 pathFromBareText, engine-body, HAZARD: `old_path` to `check_sibling_conflict_via_volume`,
        `rename_by_move(&Path)`. Goes with: `AppPath` join on a typed dir; typing `rename_by_move`. No exemption.
    - `crates/cmdr-operations/src/scan_walker.rs`
      - :401 appTextToPath, engine-body, HAZARD: cached `entry.path` into `walk_dir_recursive(&Path)`, which
        `fs::read_dir`s it. Goes with: crossing typed `entry.path` with `to_native` (local walk). No exemption.
    - `crates/cmdr-operations/src/target_names.rs`
      - :40 pathFromBareText, engine-body, HAZARD: IPC rename text stored as `OsString` leaf, later joined onto the
        destination. Goes with: `TargetNames` holding `AppNameBuf`. No exemption.
    - `crates/cmdr-operations/src/types/transfer_leaves.rs`
      - :109 pathFromBareText, engine-body, HAZARD: chosen leaf `String` handed out as `OsStr`, joined onto the
        destination by the engine. Goes with: `TransferLeaves` holding `AppNameBuf`. No exemption.

### 11. Close

- **Size**: S.
- **Scope**: first flip `cmdr_fs::volume::conformance` to app paths, taking every backend's `conformance_test.rs`
  crossing with it; then delete `legacy_unchecked` and `as_std_legacy` (S3's `live_hostile_test.rs` `dotted` cells, the
  last to hand a volume `..` through one, become pins that a typed path refuses `..` before any request); turn
  `app-path-std-bridge` into the permanent ban; add `app-path-native-crossing` with its allowlist; remove every
  remaining `#1225` ignore; update D1 and tasks 34–36 in the Windows plan, `crates/cmdr-fs/DETAILS.md` § "App paths"
  (the durable home), `apps/desktop/src/lib/path/DETAILS.md` (a pointer to the Rust twin), and
  `docs/notes/windows-port/build-progress.md` with the builder's full run. Then wipe this spec per
  `docs/specs/DETAILS.md`.
- **Test plan**: the builder's full `cargo nextest run` over the workspace, totals logged; macOS/Linux full CI.
- **DONE**: `rg 'legacy_unchecked|as_std_legacy|#1225'` is empty; #1225 closes; #1232 holds only what's not paths.
