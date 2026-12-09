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
mark), and the listed hazards, the listing host seam, and the bulk rename's typed rows (#1225 part 3, #1766), and the
text budgets nearly emptied, the serde pair, the viewer core, the suggestion binding, and most off-list hazards (#1768),
and the text budgets at zero, the in-flight ledger's volume records typed end to end, and Multi-Rename's rows joined
typed (#1225 part 3's last follow-up), and 10f's Phase B: escapes are LIVE (B1–B10, the escapes-live batch, 2026-12-09).
Left: § "What's left" below.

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
   lead. The deliberate exceptions each land as their own commit with a before/after pin (the last, the lossless
   non-UTF-8 name, landed in 10f's B7 and B8).
2. **❌ Never lossy past the OS boundary.** A native name or path the type can't hold losslessly is a typed refusal
   (`NotAnAppPath`, a counted skip in a walk), never a `to_string_lossy` spelling: a lossy path can name a DIFFERENT
   file. `FileEntry.name` carries the same spelling as the path's last name, because the listing protocols address rows
   by name (`crates/cmdr-listing/DETAILS.md`). Only SHOWN text is lossy (`shown()`, `shownName`, `displayPath`).
3. **The wire doesn't change.** `FileEntry.path`, every IPC DTO, and `bindings.ts` stay `string`.
4. **No store migrations.** Persisted formats keep their exact serialized shape.
5. **❌ No `From<PathBuf>`, `From<&Path>`, `AsRef<Path>`, `AsRef<OsStr>`, or `Deref<Target = Path>` on the app path
   types, ever**, not even "temporarily".
6. **Escapes are live since 10f** (`ESCAPES_LIVE` is `true`), one-way in practice (§ 10f): ❌ never ship an off build
   after an on one.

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
  the write engine's untyped `std::path` joins of a name onto a folder, the Windows `/share\name` trap. Native text
  stays off the meter three ways, each per site (David, 2026-12-07): a native PATH arriving as text crosses a named door
  (`cmdr_fs::native_text`, or the app's `src/native_text.rs`), text that isn't a path takes
  `// allowed-native-text: <reason>`, and a genuinely native write-engine join takes `// allowed-std-join: <reason>`; ❌
  never a path-wide exemption.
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

In one line each (2026-12-09), escapes live:

- **The type-level gate**: typed `FileEntry.path` / `.name`, then the `disallowed-methods` ban (§ 10f). Half 1 is in
  progress: the vocabulary and the flip are in (`cmdr-fs` converted, the rest of the workspace red), and its sites,
  classes, and waves are `docs/specs/app-path-gate.md`. Half 2 not started.
- **Bounded leftovers the gate would also catch**: `as_std_path_text`'s remaining uses (§ 10f, the list there), the two
  listed `seam_path` crossings (the archive edit's archive path, the destination anchor's fallback), and the "Found, not
  fixed" display labels (§ "The write engine"). Each needs its engine's values typed (the archive routes, the transfer
  tree's sources, the delete walker's entries, Quick Look's and the inspect tool's targets, `root_echo_at`, the promise
  drag's rows), so none is a per-site fix.
- The text budgets are empty and stay empty (the check refuses a new site).
- **Milestone 11's list** (§ 11): what the escapes-live batch left, each its own step.

### The write engine (10a's remainder)

- **Done** (10a's own work, #1225 part 2): every write-engine start takes app paths, the create and rename-validity
  entry points included (`create_*_managed`, `check_rename_validity_impl`, read at the command edge by `start_path`);
  the same-volume engine (`move_same.rs`, `rename_merge.rs`) holds its items as app paths; `ClaimedNames` keys a volume
  pick and its placeholder by app path; a same-volume move's, a volume rename's, and a create's journal row split by the
  app path (#1381); the rename name check and the bulk rename's `ends_in_dot_name` read a POSIX `foo\..` as one name.
  What still crosses (the progress tree, the index's search leaves, the host's announce, the look-alike check) crosses
  once per item at a named door.
- **Left, all 10f's**: the volume namer's lossy read of a non-UTF-8 name (`AppNameCandidates`). #1316's native namer is
  lossless now (`NameCandidates`).
- **The zip question** (decided by David, 2026-12-07: keep refusing, for now): a move of a remote `x\a.txt` into a zip
  on Windows once replaced and lost data (the pull's scratch split it into `a.txt`, an Overwrite replaced the zip's
  `a.txt`, and `x\a.txt` plus `y\a.txt` pulled onto one scratch file before the move deleted both originals), and a
  remote name that isn't UTF-8 was skipped by the pull yet deleted by the move on every host; both are refused per item,
  counted, and kept. macOS and Linux still land `x\a.txt` as its own entry, as fresh compress pins.
- **Found, not fixed** (display only, nothing written or refused): progress labels and summary names in
  `delete/volume_walker.rs` (`VolumeDeleteEntry.path`), `delete/already_gone.rs`, `summary.rs`, `left_in_source.rs`, and
  `transfer_tree/model.rs`' `components()` attribution (its `sources` and `TreeLanding` key both engines by `std::path`;
  `report.rs::fail_at` looks a failure up there under a reasoned `allowed-native-text`), all `Path::file_name` of a
  `std::path` value, so a POSIX `a\b.txt` reads as `b.txt` there on Windows; each goes with its engine's values going
  typed, since a per-site crossing would raise the bridge budgets. `types/leftovers.rs` is done: a volume leftover names
  itself by the app path (`LeftoverPath`), now that the volume engine's temps are app paths.
  `validation::first_shared_name` was listed here as refusing remote `x\a.txt` and `y\a.txt`; it runs only between two
  native roots (`check_own_names`), where `\` separates on Windows, so no remote name reaches it.

### The listing host seam (10c and 10d's remainder)

- **Done**: `cmdr_fs`'s `ListingHost` and the `Listings` methods behind it take and answer app paths, and each caller
  crosses once at its own edge (`crates/cmdr-listing/DETAILS.md` § "App paths at the engine's edge"). The index's change
  intake (`Index::apply_directory_change`) takes the app path too.
- **Left**: Multi-Rename's rows join onto the session's typed `folder` (`BulkRenameRow::in_folder` takes an app path),
  but the session still keeps a `std::path` `dir` (`session_dir`, one crossing) for the preview, the media reads, the
  local `capture_local`, and `MultiRenameHost::rename_place`; with it go `multi_rename/app_host.rs`'s
  `rename_dir_as_app_path` and its `row_route` join (`portal_serves` and `path_routes_over_its_parent` take
  `std::path`). `CoveredEntry.path` (the index's search walk) and `routing::lexical_spelling` (until
  `cmdr_git::portal_route` takes an app path, as `cmdr_fs::restic_view` does since #1308; `cmdr-git`'s surface is
  capped, David's call) aren't on this seam. Still `std::path`-shaped on the caller side, each crossing once:
  `look_alike`'s and `scan_oracle`'s walks, `archive_edit/engine`'s archive path, the demo's fold memo, and the restic
  snapshot watch's native `notify` folder.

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
- **The in-flight ledger** has its mark too, per line: a line holding a volume path is tagged live (`A2{…}`), and an
  untagged one reads its escape-range code points as literal text through its volume's namer once that volume is here
  (`crates/cmdr-operations/DETAILS.md` § "A line holding a volume path is tagged live"). Its launch sweep deletes and
  renames unseen, so it needed one.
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
- **The catch-all**: a Linux E2E (`apps/desktop/test/e2e-playwright/escape-catch-all.spec.ts`) lists a fixture folder
  holding `caf\xe9.txt` in both views, opens rename, the delete dialog, the operation log, and search on it, and asserts
  the DOM's text, attributes (but `data-*`), and field values hold no code point in U+10E800–U+10EFFF or
  U+10FE80–U+10FEFF and show `caf\u{FFFD}.txt`. A sink that forgot `shownName` fails it once B10 flips.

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
  and log exit. The first is under way (2026-12-08): its rulebook, site lists, and waves are
  `docs/specs/app-path-gate.md`, which also names `to_text` and `wire` as exits for the second. Their size, measured
  2026-12-07: `FileEntry` has about 1,200 Rust callers in about 290 files, and the files that name an app-path type hold
  about 1,100 `.as_str()` / `.into_string()` calls (an upper bound: many are `String`'s), so each is a multi-session
  effort of its own. The JSON exits are done (#1768): the serde pair is `to_text` / `from_text`, and a name `to_text`
  refuses writes its own escaped spelling (`crates/cmdr-fs/DETAILS.md` § "App paths", the Wire bullet).
- **Scope**: every escape producer, each in its own commit: every `from_native_unicode` / `from_native_os_unicode` that
  9, 10a, and 10b left becomes `from_native` / `from_native_os`; `cmdr-local`'s readers and walks spell a non-UTF-8 name
  (Linux bytes, Windows unpaired surrogates) losslessly, `FileEntry.name == path.file_name()`, with the frontend's name
  sinks (`shownName`, `nativeNameLength`) and the Linux DOM catch-all, which is loud rule 1's first exception (milestone
  9's text on it moves here, its pins (f) flip here; the order and decisions: Phase B below); SFTP's byte escapes (6);
  SMB's unit escapes (smb2 hands a lone surrogate up in its own NUL-led spelling since 0.43.3; `cmdr-smb` maps it at its
  boundary); NFS's choice (6). ❗ First, #1310: a literal escape-range name reaches the remote and device backends
  escaped from the app and literal from their own listings, so one door must make the two spellings one before any
  producer goes live.
- **Gate**: the type-level gate's two commits are in and clippy is green with them; `app-path-std-bridge`'s
  `appTextToPath` and `pathFromBareText` budgets are empty (the tripwire refuses a production escape producer
  otherwise); and 10a–10e are landed. **Where it stands** (2026-12-09): Phase B is done and escapes are live; both
  budgets are empty; the type-level gate's half 2 (the `disallowed-methods` ban) is still open (§ "What's left").
- **DONE**: #1236 closes; the escape gate's budget stays empty for good (the check keeps refusing a new site).
- **Phase A, done** (frontend and tests, landed while the gate's half 2 ran on another branch): the frontend name sinks
  call `shownName` (the list cells and their measurer, Brief's tooltips, a row's accessible name, the status bar, drag
  images, tab labels, the transfer and source-list dialogs through `shownFolderName`), rename prefills and compares
  `shownOriginalName`, and `lengthIn` measures every limit natively (`apps/desktop/src/lib/path/DETAILS.md` § "The
  escape"). The Linux catch-all is `apps/desktop/test/e2e-playwright/escape-catch-all.spec.ts`, guarding since B10.
- **Phase B, done** (2026-12-09, the escapes-live batch; each step's commit body is its record). What it found beyond
  the plan: the delete dialog drew a row's name raw (now `shownName`), a local copy named by the dialog joined its
  leaf's app text (`TransferLeaves` decodes it now, `crates/cmdr-operations/src/transfer/DETAILS.md` § "Named
  destinations"), and archive and repo rows read a literal escape-range code point as a live escape (each spells through
  its own alphabet now). The plan as executed, kept until the wipe (every decision below is made, so each step is
  apply-and-verify). B2–B6 are behavior-neutral on macOS and Linux (no escape exists while the producers are off) and
  land one by one. ❗ B1 and B7–B10 land TOGETHER, in one `pnpm land`, B1 first: `from_native` escapes whatever
  `ESCAPES_LIVE` says, so a producer on `main` without the flip makes escapes that every text door still reads as
  literal. Validation per step:
  `pnpm check clippy clippy-linux clippy-windows demo-wasm module-cycles app-path-std-bridge app-path-text-exit-ban` and
  `cargo clippy -p cmdr --all-targets --features virtual-mtp,smb-e2e,playwright-e2e`, plus the touched tests.
  1. **B1, #1310's single door: each backend's own alphabet, the batch's first commit.** Why not on its own (found
     applying it, 2026-12-09): while `ESCAPES_LIVE` is off, every text door (`from_text`, `from_literal_store`, the
     bridge, `wire`) spells a literal escape-range code point through the HOST's alphabet, so a backend spelling its own
     makes two app spellings of one server name, which fails `cmdr-smb`'s
     `paths_test::a_listed_escape_range_name_reaches_the_server_as_listed_through_every_door` (`own == sent`) on macOS
     and Linux, and the Bytes backends' twins on Windows. Once live, `wire` carries the escapes verbatim and the
     backend's spelling survives the round trip. Decision: a remote or device root declares its alphabet (`Bytes`: SFTP,
     NFS, ADB, WebDAV, S3; `Units`: SMB, MTP), a listed name enters through `AppNameBuf::from_native_bytes` /
     `from_native_units` from the protocol's raw name (which escape a literal escape-range code point as literal, as
     they do today), and every way back to the server is the exact inverse (`AppName::to_native_bytes` /
     `to_native_units`, beside the pure `to_native_posix` / `to_native_windows`). That replaces `listed_text`,
     `from_listed_text`, and `listed_row_name` in `RemoteRoot::to_remote`, SMB's `to_smb_path`, MTP's `device_name`, and
     the patch names. Why the backend's and not the host's alphabet: the listed-text door escapes through the HOST's
     units, so an SFTP name holding a literal U+10FEE9 would spell as unit escapes on Windows and as byte escapes on
     Linux, two spellings of one server name. `AppPath::from_listed_row` keeps its `ESCAPES_LIVE` switch (a walk's own
     row path, correct both ways). The per-backend cells keep their assertion (the server sees exactly the listed name):
     `remote_paths_test`'s `a_listed_escape_range_name_reaches_the_server_…`, `cmdr-sftp`, `cmdr-smb`, `cmdr-adb`
     `paths_test`.
  2. **B2, the index's spelling.** Decision: one key function, `paths::app_text::stored_text`, for every index key: row
     writes, `ScanContext::new`'s scan root (`store/mod.rs`, today `resolve_scan_root(conn, root.as_str(), …)`, which
     differs from the rows' `stored_text` for an escape-holding root: half 2's finding, a live bug for a bridge root on
     Linux today), a cover root (`lifecycle/cover/ground.rs`), and the read side (`index_read_path`). `stored_text`
     answers today's lossy text while `ESCAPES_LIVE` is off and the canonical escaped text (`wire()`) once it's on, so
     the flip changes one const and no row is migrated (loud rule 4: the index is a cache, one remove and one add per
     such name, then convergence). Pinned first by a cell keying a bridge-escaped root both ways.
  3. **B3, `as_std_path_text` retired** (then the function deleted). Decision per site: Quick Look's fallback
     (`quick_look/platform/macos/mod.rs`) crosses `AppPath::to_native` on the local volume (a remote target goes through
     the materializer, as now); the inspect tool's seams (`read/inspect/mod.rs`, `one_pass.rs` ×2, `archive.rs` ×2) take
     the typed `archive_boundary_candidate_at` and a materializer taking `&AppPath`, crossing at `to_native` only where
     a local file opens; the promise drag's rows (`commands/wire_path.rs::as_sent_std_path`, `drag/platform/macos.rs`,
     `windows/mod.rs`) carry `AppPathBuf` and join Finder's folder by `AppName::to_native` (the
     `native_drag/fulfillment.rs` model); `volume_copy.rs::root_echo_at` takes the typed root. The five test cells move
     to typed helpers.
  4. **B4, the arithmetic's text exits.** Decision: `PathArithmetic::file_name` and `file_stem` return
     `Option<&AppName>` (the same type a row's name is), and `extension` returns `Option<&AppName>` too, with
     `AppName::eq_ignore_ascii_case(&str)` for the `"zip"`-style checks; no caller gets the path's own spelling as a
     bare `&str`. `RelativeAppPath` follows `AppPath`: `Display` becomes `wire()`, and `as_str` joins
     `disallowed-methods` with a reasoned `expect` at its exits. Two commits.
  5. **B5, the agent surfaces.** Decision: the output DTOs (`ChildEntry`, `PaneListingEntry`, `SelectedEntrySnapshot`,
     `PaneSnapshot.path`, search hits) carry a path or name that holds an escape in its shown form plus
     `unaddressable: true`, a field serde skips when false, so every existing output and the tool fixture stay byte for
     byte. Input: `tools/agent_path.rs` lists the folder (once, only when the text holds U+FFFD) and refuses typed with
     a new `AmbiguousName` tool error when a sibling's `shown_name` equals the input while its real name differs, even
     when the literal name exists. Docs: `tools/DETAILS.md` § "An agent's path" and the MCP tool docs ("act on it in the
     app"). Cells build escaped rows by hand; nothing escapes live yet.
  6. **B6, the backend's display sinks.** Decision: Brief's text-width measure (`cmdr-brief-columns` `columns.rs`, now
     `listed_name()`) measures `shown_name`; the native context menu's labels show `shown_name` of the name the frontend
     sends (`MenuContext.filename` keeps the address for the archive check, the Open rule, and the stash); `open_with`'s
     label stops using `to_string_lossy`. Frontend, same step: the transfer dialog's destination box (Copy, Move,
     Compress) shows text a person can read and edit, so it holds the SHOWN form of its prefill (`displayPath` of the
     folder, `shownName` of the leaf), ❌ never an escape (an `<input>` would draw the raw glyph, and the catch-all
     reads field values). On confirm, one pure function maps the box back to an address,
     `addressOfShownPath(typed, prefillAddress, sourceName)`: walking components from the root, each typed component
     that equals `shownName` of the prefill's component at the same position takes the prefill's own (escaped)
     component, until the first that differs; the rest are the typed text; and a typed LEAF equal to
     `shownName(sourceName)` takes `sourceName`. So an untouched box sends the exact prefill, an edited leaf keeps the
     folder's address, and a retargeted folder keeps the file's own name: copying `caf\xe9.txt` never renames it
     `caf\u{FFFD}.txt`. An edited component lands its typed text, U+FFFD included, rename's rule. The compress name
     suggestion follows the same map. Shape in `TransferDialog.svelte`: the `<input>` binds a `boxText` state, and
     `editedPath` (every logic read) becomes `$derived(addressOfShownPath(boxText, …))`; each site that sets the box
     today (the initial path, an operation change, the compress format's suffix, the root echo, `~`, the volume picker)
     sets `boxText` to `withoutEscapes(address)`, ❌ never `displayPath` (its pick and S3-account removal would change
     the path). The references the map walks are the prefill's own address plus `sourcePaths` (for the leaf rule). With
     no escape in any reference the map is the identity, so today's behavior holds byte for byte (pin it).
  7. **B7, the producers** (the batch's first commits, one each). `from_native_unicode` / `from_native_os_unicode` →
     `from_native` / `from_native_os` at every production site, each `NotUnicode` fallback deleted (the app's `.ok()`
     skips, `cmdr-git`'s `display()` fallbacks, `journal_split`'s lossy split, `scan_walker`'s cache skip,
     `archive_edit`'s `seam_path` fallback, `dot_dot`'s "unspellable", the Windows-only sites), and the volume namer's
     lossy read (`AppNameCandidates`). `cmdr-local` spells a non-UTF-8 name losslessly (`reading/row.rs`'s lossy branch
     and `lossy` counter, `rows_can_carry`'s refusal, `Row::of`, `named_child`, `mutation.rs`' skipped patch,
     `links.rs`, the watch coverage), Linux bytes and Windows unpaired surrogates alike,
     `FileEntry.name == path.file_name()`. This is loud rule 1's exception, its own commit with before/after pins:
     `reading_parity_test`'s `a_non_utf8_name_lists_lossily` and
     `non_utf8_names_differing_only_in_invalid_bytes_list_as_one_spelling` flip to lossless and two rows, with
     `cmdr-operations`' `non_utf8_name_tests.rs` and `journal_split_tests.rs`, `cmdr-index`'s `non_utf8_names_tests.rs`,
     and `cmdr-listing`'s `reread_patch_race_test.rs`.
  8. **B8, the network producers.** SFTP lists `filename()`'s bytes through B1's `Bytes` door (`volume/query.rs`) and
     sends them back raw (`to_remote` already decodes once live); SMB maps smb2's NUL-led lone-surrogate spelling to
     unit escapes at `cmdr-smb`'s boundary and back, so the typed doors stop refusing it as `Nul`; NFS's choice
     (decided): list a non-UTF-8 name losslessly too (its client takes `&[u8]` names, so the round trip holds), dropping
     the counted skip. `cmdr-restic` keeps refusing an escape (its JSON tree holds text; out of scope).
  9. **B9, the catch-all's action half**: `escape-catch-all.spec.ts`'s rename-and-delete test drops its `test.fixme`
     (until the producers land, the row's lossy address names no file, so the rename pre-flight refuses "not found" and
     no editor opens: #1236 itself, seen on the Linux Docker E2E 2026-12-09), and a new step copies the file and asserts
     the operation log's row shows `caf\u{FFFD}.txt` and no escape.
  10. **B10, `ESCAPES_LIVE` flips to `true`** (one-way, accepted by David 2026-12-07; the operation log's mark stamps at
      the first live open). Then #1236 closes.
- **Left from the groundwork**: `tools/sensitive.rs` (#1371), `tags_io`, and `native_drag/fulfillment.rs` (#1310) cross
  typed since #1225 part 3 (`AppName::to_native` is the one-name door down). #1355 closed the trait-walk and MTP holes:
  the network walks list a row by its listed name (`network_scanner::row_path` / `child_of`), MTP's index feed hands
  over the app's spelling, and `MutationEvent`'s names are listed row text on every backend
  (`crates/cmdr-fs/DETAILS.md`, the `patching.rs` bullets). Still open in the index: its stored text is the LISTED text
  (`app_text`), while a cover root (`lifecycle/cover/ground.rs`) and the read side (`index_read_path`) take a pane's app
  text, so a frontier root or a pane path under a folder named with an escape-range code point still misses; 10f decides
  the index's spelling.
- **10f retires every `app_text::as_std_path_text` use first** (app text byte for byte into an engine keyed by
  `std::path` text; the escape gate can't see these, so they're listed here, and none may hand its value to the OS).
  #1768 took the git portal's (commit counts, `app_path_portal_serves`), the folder-size row check, the About card's
  snapshot and the operation log's lookup (`landed_at` takes an app path), the listing gate, the agent's rename and
  multi-rename tools and `file_ops`, `path_checks`, the git chip, and the scan preview (`start_scan_preview` takes app
  paths; `pre_check_rows` is gone). Left: Quick Look's fallback (`quick_look/platform/macos/mod.rs`), the inspect tool's
  seams (`tools/read/inspect/mod.rs`, `one_pass.rs` (two), `archive.rs` (two): `archive_boundary_candidate` and the
  materializer take `std::path`), `commands/wire_path.rs::as_sent_std_path` for the promise drag's rows
  (`drag/platform/macos.rs`, `windows/mod.rs`, #1310) and `volume_copy.rs`'s `root_echo_at`, and the cells
  `preview_target_test.rs`, `archive_tests.rs`, `materialize_test.rs`, `search/live/tests.rs`, `walked_tests.rs`, and
  `mtp_twins_test.rs` (two). The review on #1379 moved Open with, Services, a local drag's file URLs, the inspect tool's
  plain read, and a favorite's icon off these and the mount door onto `app_text::native`, and `open_mock` records text
  with no crossing at all.
- **If `ESCAPES_LIVE` went on and then back off** (answered 2026-11-23, from the code; the one-way switch accepted by
  David, 2026-12-07): the switch is one-way in practice; ❌ never ship an off build after an on build without first
  making every store below carry its own mark.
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
  - **The agent's proposal store and the drive index**: a live proposal row holding an escape reads in an off build as
    literal text (a missing or wrong destination, caught at approval as `TargetMissing` or the preflight); the index
    keys by `wire()` live, so an off build re-indexes such a name (a cache, loud rule 4).
- **The per-site list that gates 10f** (2026-11-23, this branch on top of `main` at `5b1c2b99ea`): every site the
  `app-path-std-bridge` tripwire counts, by the check's own regexes over its scanner roots (`apps/` and `crates/`, minus
  `examples/`, `build.rs`, and `crates/cmdr-fs/src/app_path/`). The budgets hold `appTextToPath` 42 and
  `pathFromBareText` 272: 314 sites, 57 of them in the app (1 + 56); 34 and 269 (303) after 10a's seventh pass, whose
  sites are off the list below. **Now** (2026-12-07, #1225 part 3 and its follow-up #1766, on top of the engine batch
  #1743): `appTextToPath` 25 and `pathFromBareText` 202 (227; 242 before #1766, 277 before part 3, whose exemptions and
  `cmdr-index` sites took 35), `stdJoin` 8 (74 before part 3: 66 native joins took a per-site `allowed-std-join`), and
  the bridge meter `files` 787 and `wrapperCalls` 174 (805 and 179 before #1766). **After #1768** (2026-12-07):
  `appTextToPath` 1 and `pathFromBareText` 4 (5 sites), `stdJoin` 8, `files` 738, `wrapperCalls` 170. **After the last
  follow-up** (2026-12-08): `appTextToPath` 0 and `pathFromBareText` 0, `stdJoin` 8, `files` 731 direct crossings in 237
  files, `wrapperCalls` 159. Each line names the site, its budget, its class, and whether it's a HAZARD (app text that
  can carry a live escape and reaches the OS or a volume as `std::path` bytes, so it opens a file literally named with
  the escape), then why it's still there, what removes it, and whether it needs an exemption.
  - **Classes**: 178 `test-fixture` (a cell or suite helper hands literal or app text to a `PathBuf`-taking helper; no
    hazard with ASCII literals, but the gate counts them), 45 `name-arith` (`extension`, `file_stem`, `parent`, a
    compare; nothing opened), 43 `engine-body` (production code keyed by `PathBuf`), 28 `native` (env vars, xattr keys,
    a DB or log file, mount tables, `hdiutil` output: not app text), 12 `demo` (`cmdr-listing-wasm` calling an engine
    API still keyed by `PathBuf`; no OS in a browser), 8 `pin` (`std::path` pins that go at milestone 11).
  - **The 5 sites left** (#1768; none a hazard): `cmdr-fs` `in_memory.rs::with_entries`' fallback key for an empty or
    climbing row (a test builder; no text door reads such a row but the bridge); `in_memory_test.rs`, a `..` handed to
    `canonicalize`, which takes `std::path` on purpose; `transfer_tree/report.rs::fail_at`, a failure's item text looked
    up in the tree model, keyed by `std::path` (goes with the model's typed sources and landing, the display labels'
    work in § "The write engine"); `transfer_error_tests.rs`, a relative path that has no app path (goes with
    `hard_abort_error` typed); `cmdr-operation-log`'s `landed/tests.rs`, a cell's literal. #1768 also gave reasoned
    `allowed-native-text` directives (for David's per-site review) to the agent store's shipped v12 migration (a frozen
    `Path::parent` rule), the two `std::path` pin files, a `Path::extension` oracle cell, `root_anchored_path_test`,
    `remote_paths_test`, `os_junk_files_test`, and `apple_double_test`. **Now empty** (2026-12-08): `with_entries` keys
    a row only through the listed-row door (an empty or climbing row gets no key), the three cells hand literals through
    `native_text::os_path`, app-path arithmetic, or a direct `Path` literal, and `fail_at` takes a reasoned
    `allowed-native-text` (a lookup key into the tree model, display only; goes with the model's typed sources).
  - **The HAZARD sites are 10f's real blockers**, all `engine-body`: 37 at the snapshot, 26 left after 10a's seventh
    pass (2026-11-23, which took the 11 walker and destination sites, listed there); **none on the list now** (#1766
    took the last 6, below). The preflight's sources, `leaf_validation`, `target_names`, and `transfer_leaves` went
    typed in 10a's eleventh pass, and #1225 part 3 routed `cmdr-index`'s 8 (stored frontier, branch, and rescan text
    handed to a walk, a stat, or the OS watcher) through `app_text::local_path`, which decodes a live escape
    (`crates/cmdr-index/src/indexing/paths/DETAILS.md`, "Stored text → local walker"). #1766 took the last 6: `tags_io`
    reads each tag path once through `app_text::parse_on_volume`; the drag-out walk joins a listed name typed under its
    source and by its native name under Finder's folder; `server_side::tally_by_listing` queues each listed folder by
    its name; `cmdr-local`'s sidecar filter and `scan_walker`'s cached walk cross each row's name at
    `AppName::to_native` (so the cached walk didn't need the lossless row); the sensitive gate crosses at
    `app_text::native` and fails closed (#1371). A walker's `legacy_unchecked(Path::new(&entry.path))` round trip isn't
    the identity once escapes are live: it re-escapes the escape as literal text, so the volume gets a mangled name,
    which is why none may come back.
  - **❗ The list is REGEX-SCOPED, so it undercounts the hazards.** The tripwire only sees an identifier named
    `path`/`name`/`dir`/`root` (or `*_path`…) or a `.path`/`.name` field on one line, so
    `PathBuf::from(&op.source_path)` and `Path::new(&expanded)` pass it. A sweep of every production `Path::new` /
    `PathBuf::from` / `OsStr::new` / `OsString::from` on a variable (2026-11-23, 173 sites off the list, read one by
    one; most are native: mount tables, env, CLI args, settings naming a binary, server roots) adds 27 hazards, plus 12
    `seam_path` crossings:
    - **Off the list, app or stored text reaching the OS or a volume** (1 now, re-derived 2026-12-07; 27 at the sweep):
      `app_text.rs::as_std_path_text`'s remaining uses (10f's own list, above). #1768 took the rest: the suggestion
      bridge's sources and leaf keys (`ExpectedSources` and `TransferLeaves::per_source` key by app path through
      `cmdr-operations`' `source_keys.rs`, and the fingerprint read crosses `to_native` only for a local volume);
      `wire_path::checked` (the single trash and the trash-folder lookup cross down once at the edge,
      `wire_path::local`; the rename pre-flight and the home-folder guard take app paths); and the viewer core (a host
      reads its wire text as an `AppPath`, and the core crosses at `to_native` only where a local file is opened,
      `crates/cmdr-viewer/DETAILS.md` § "App paths in, native paths only at the OS"). #1766 took the paste's target
      (typed through `create_numbered_file`), the viewer's materialize hint, a persisted pane path as an index priority
      root, the Services cursor row, the agent's `exists` probe, and the folder-size measure; `quick_look` had gone
      already. Re-read and not hazards: `cmdr-fs` `archive_format.rs`' boundary split (it splits whatever `std::path`
      value its caller hands it; the caller is the crossing) and `twin_path.rs` (`shown_path` is display, the join a
      test cell). `cmdr-index`'s three (`paths/app_text.rs`'s own door, `lifecycle/phases/stitch.rs`,
      `watch/event_loop/live.rs`) went escape-aware with the 8 on the list (#1225 part 3).
    - **The `seam_path` crossings** (a named helper over `legacy_unchecked`, counted once in `wire_paths.rs`), 14 at the
      snapshot, 2 left of the listed ones (2026-12-08): `archive_edit/engine.rs::archive_app_path` (the three archive
      routes, `pull_apply_upload_swap`, and `run_managed_edit` hold the archive as `std::path`, split by the `std::path`
      `archive_boundary_candidate`; the typed `archive_boundary_candidate_at` exists, so it goes when the routes take
      app sources), and `routing/destination.rs`'s fallback for a root or text the typed anchor has no reading for
      (Windows suites' native-rooted volumes; goes when those suites root typed). The in-flight ledger's
      (`in_flight_sweep.rs`, both routes and the never-listed `:632`) and the bulk rename's `in_folder` went in the last
      follow-up: a volume-space record holds `RecordPath::App` through the serde pair, the sweep's `Surface` takes its
      own path type, the volume engine's in-memory temps are `in_flight_volume_temps` (app paths), and Multi-Rename's
      rows join onto the session's typed folder. `create_numbered.rs` (typed `dir`), `conflict_preflight.rs` (the
      listing host seam), and the bulk rename's own three (`by_move.rs`, its rows typed) went in #1766. Also
      seam-shaped, never listed: `in_flight_sweep.rs:632`, `look_alike.rs:88`, `local_start.rs:542`,
      `archive_edit/copy_into.rs:307` (a label), and `rollback.rs`'s `std_seam_path` (four). A `std::path` value the
      engine made from a typed path round-trips losslessly on macOS and Linux, but on Windows a POSIX volume's byte
      escape has no OS spelling, so `as_std_legacy` keeps its code point as text and `seam_path` re-escapes it as
      literal: a mangled name. Each is off the list (`create.rs:55` is on it).
    - **Corrected hazard count: 3** after the last follow-up (2026-12-08): 0 on the list, 1 off it (the
      `as_std_path_text` uses left), 2 listed `seam_path` crossings (plus the never-listed seam-shaped ones above, less
      `in_flight_sweep.rs:632`). **6** after #1768 (2026-12-07): 0 on the list, 1 off it (the `as_std_path_text` uses
      left), 5 listed `seam_path` crossings (plus the never-listed seam-shaped ones above). **11** after #1766: 0 on the
      list, 6 off it, 5 `seam_path`. **45** after #1225 part 3: the 56 below less `cmdr-index`'s 11 (8 on the list, 3
      off it), with the engine batch #1743 not re-tallied. A re-read of the list now finds 6 sites on it (the app's
      three, `server_side`, `local_posix/scan`, `scan_walker`'s cached walk), so the eleventh pass's 22 likely ran high.
      **56** after 10a's eleventh pass (22 on the list, 25 off it, 9 `seam_path`: the preflight's sources,
      `leaf_validation`'s leaf join, `target_names`, and `transfer_leaves`' two went typed). **62** after 10a's ninth
      pass, milestone 1 (26 on the list, 26 off it, 10 `seam_path`: the two driver roots
      `journal.rs::record_volume_transfer_source` read are typed now); 64 after the eighth (26, 26, 12, those two new
      there); 62 before it (26, 26, 10); 76 at the snapshot (37, 27, 12), 15 gone with 10a's seventh pass:
      `resolve_dest_path` (off the list), the 11 walker and destination sites, and the `seam_path` crossings at
      `conflict_preflight.rs:142`, `routing.rs:686`, and `routing/destination.rs:41`, one new (the anchor's fallback).
      The demo's off-list sites (`cmdr-listing-wasm`'s `paths.rs:41`, `search.rs:263`, `tree.rs:129`) reach no OS, so no
      hazard. A regex can't make this list complete; the type-level gate (§ "Keeping it that way") is what can.
  - **The exemptions** (decided by David, 2026-12-07: all 17 picks as proposed; landed in #1225 part 3). The doors are
    `cmdr_fs::native_text` (`os_path`, `os_path_buf`, `env_path`, which also drops an EMPTY variable, so an empty
    `ANDROID_HOME` no longer makes a relative `platform-tools/adb` candidate); the directive is
    `// allowed-native-text: <reason>`, on the site's line or the one above, honored by both text budgets only, an
    unused one failing (`scripts/check/checks/DETAILS.md`, app-path-std-bridge).
    1. Doors (items 1–10): `cmdr-adb`'s `ADB` override, its env dirs, and its hardcoded search folders; `cmdr-fs`'s
       `sqlite_util::database_files` siblings and `disk_images/facts.rs`' `hdiutil` text; `cmdr-operations`'
       `in_flight_log_writer::swap_in` scratch; `cmdr-index`'s `CMDR_E2E_START_PATH` and its five env-reading benches
       and spikes (the "seven" counted two sites since gone); the SFTP fixture's key dir; the SMB fixture's mount point.
    2. Directives (items 11–16): the xattr keys in `cmdr-archive` (`apple_double.rs`, `read/tar.rs`, two tests),
       `cmdr-smb`'s `copy_xattrs.rs`, and `cmdr-fs`'s `caps_tests.rs`; `cmdr-restic`'s `tree_tests.rs` node names; the
       local trash's records in `delete/cloud_trash.rs` (two) and `trash_tests.rs`.
    3. `allowed-std-join` (item 17): 66 of the 74 joins, each read: the local copy, move, and dry-run engines, tempdirs
       and scratch dirs, the in-flight ledger and its claim file, the home folder, mount points, the local trash, the
       both-local transfer root, `unique_name`'s native fallback, the real-image cells, and the two benches. The 8 left
       in the budget aren't plainly native, so they stay counted: `archive_edit/conflicts.rs` (two) and
       `fresh_plan.rs:486` (an archive's conflict event text, on any volume), `journal.rs:327` and `journal_search.rs`
       (two; a volume op's journal leaves), `wire_paths.rs:52` (the non-UTF-8 trim fallback on any engine path), and the
       app's `operations_host/index.rs:127` (index names, which cover shares too).
  - **The per-site list's HAZARD entries are empty** (2026-12-07, #1766; 5 sites left after #1768, above). Re-derive it
    with the check's regexes before acting; line numbers drift.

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
- **Left from 10f** (the escapes-live batch, 2026-12-09), each its own step before the wipe:
  - `AppPath::to_text` and `AppName::to_text` answer a `Result` that never errs: make them infallible and drop each
    caller's off-state arm (`tags_io::refresh_rows`' left-out count, `cmdr-restic` `path::text_of`, the serde impl).
  - `ESCAPES_LIVE` stays only for the operation log's escape mark (`store/connection.rs`) and the index's compile-time
    pin; `AppPathBuf::from_literal_store` stays for the mark's pre-flip rows.
  - The archive write side crosses names as `std::path` text (#1832); `tar.rs` decodes a non-UTF-8 member name with
    `from_utf8_lossy`, so two such names can collide in the index.
  - SFTP can't list or write a name that isn't UTF-8: `openssh-sftp-client` deserializes names strictly and takes the
    session down (#193), so `RemoteRoot::to_remote` keeps refusing a byte escape there.
  - NFS doesn't follow a link whose target isn't UTF-8 (`paths::follow_link`, pinned); a git tree name that isn't UTF-8
    lists by its escape but answers `NotFound` inside the portal (`path::split_app_at_dot_git`); `cmdr-restic` keeps its
    lossy guard (its JSON tree holds text).
  - The type-level gate's half 2, the `disallowed-methods` ban (§ "What's left").
- **DONE**: `rg 'legacy_unchecked|as_std_legacy|#1225'` is empty; #1225 closes; #1232 holds only what's not paths.
