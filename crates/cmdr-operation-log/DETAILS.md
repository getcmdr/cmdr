# Operation log — details

Depth for the `cmdr-operation-log` crate. Read this before any non-trivial work here: editing, planning, reorganizing,
or advising. Must-knows and the module map: `CLAUDE.md`. This doc captures what shipped and the durable rationale a
future agent needs on hand, including every decision behind it. App paths named here (`commands/`, `mcp/`,
`operation_log_host/`) are under `apps/desktop/src-tauri/src/`; the write engine that journals into the log is
`crates/cmdr-operations/`.

**Clocks and timers go through `crate::rt`** (`src/rt.rs`, over `cmdr_fs::rt`): the journal's wall clock (`now_secs`),
the retention tick, and the rollback pacing. `clippy.toml` refuses the direct calls, because the log also runs in the
browser demo, where `std`'s clock and tokio's timer trap; natively each is the same call.

## Must-knows, in full

`CLAUDE.md` keeps each of these as one line; this is the full text, with the why each line compresses.

- **The log never names its host**: values or traits come in. Planner end-to-end cells:
  `crates/cmdr-operations/src/rollback/planner_tests/`. § "The crate boundary".
- **DURABLE and MIGRATES; never delete-and-recreate on a version bump.** The ladder (`store/migrations.rs`) is the
  template future durable DBs follow: append a `Migration`, NEVER edit or renumber a shipped step. A downgrade is
  refused; only an unparseable file is rebuilt (typed sqlite code, ❌ not a string).
- **NO `platform_case` collation.** A precomputed `name_folded` column (Unicode-lowercase + NFC) plus plain b-tree
  equality keeps the file `sqlite3`-openable.
- **One writer thread, one cross-volume DB, NO per-volume registry.** `record_items` BLOCKS under backpressure
  (lossless); a DB error drops that ONE row, and the completeness check degrades the op rather than under-reversing it.
- **The flush timer holds the lock every op records under, so ❌ it never blocks on the writer.** It offers rows, and
  waits for a writer that's behind only with nothing locked (§ "When a waiting row reaches the writer"). Nor does an op
  hold it while a chunk of its rows commits (§ "A metadata write is recorded before it happens").
- **A `pending` row is in no read but the undo's.** It says a metadata write was about to happen, and nobody knows
  whether it did, so a person or an agent must never see it as done. Every SQL read of `operation_items` that answers
  them takes `store::IS_HISTORY_SQL`, and `ItemOutcome::Pending` refuses to be serialized, so a read that forgets it
  fails rather than lies.
- **Classification is typed end to end**: every `kind`, `initiator`, status, `row_role`, `outcome`, and
  `rollback_skip_reason` is a `types.rs` enum with a stable token, mapped ONLY there. Renaming a token is a schema
  change; renaming a variant is free.
- **The writer stores terminal state; it does NOT compute eligibility.** That reasoning lives in `capture.rs`. A driver
  may also NOTE a reason the rows can't express (`note_not_rollbackable`, say a directory merge), and a note beats the
  per-kind rule.
- **Capture is the operation's `OpJournal`, fixed at `journal_open` and carried in the write engine's op scope** (❌
  never extend `OperationEventSink`).
- **Recording on/off is decided ONCE per op, at open** (`recording.rs`); ❌ never mid-op (half-journaled lies).
- **A multi-operation undo reverses NEWEST FIRST** (`undo_order`): a later rename batch can take a name an earlier one
  freed. Callers pass ids in APPLY order.
- **Rollback FAILS SAFE** (data-safety-critical): recheck each item against its snapshot AND its restore target (a copy:
  its original; any row that recorded one: the node it landed as); drift, unverifiable, or occupied target ⇒ SKIP (→
  `partially_rolled_back`), never operate, and a restore-move never overwrites. `verify_snapshot` + `SkipReason` +
  `SkipTally` are SHARED with the in-flight reversals (`crates/cmdr-operations/src/reversal.rs`): ❌ don't fork them.
  `rolling_back` guards double-rollback and the retention race.
- **The engine PLANS; an injected `RollbackRunner` acts** (this crate can't reach the executor). Pause parks BEFORE the
  item is verified (a stale verification must never authorize a destructive act), and a reversal's "should I stop?" is
  NOT `is_cancelled` (`StopMeans`). § "Planner here, executor injected".
- **Which agent did it is a side table the host fills** (`operation_agents`), before or after the operation's row opens.
  The engine never hears of an agent, and a self-declared name is stored only as `client_name`. § "Which agent did it".
- **Op ids are UUIDv7 (`new_operation_id`), never v4**: same-second ops order by `op_id`, and only v7 sorts by time.
- **The journal records what SURVIVES an operation, whatever its terminal state**: a canceled copy's files AND the dirs
  it created, never the mid-write partial (both terminal paths remove it).
- **Search spans every `row_role`; retention prunes whole ops only.** Name search matches `source_name_folded` across
  `rollback_unit` AND `search_only` rows, so a leaf hits inside a trashed folder. Retention never prunes a
  `rolling_back` op or its target.

## What this is

A durable, cross-volume journal of every file mutation Cmdr performs: one `operations` row per user-level batch (1:1
with the pipeline's `operation_id`), many `operation_items` rows beneath it. It answers "what did I do to my files, and
can I undo it?" — provenance, rollback, indexed name search, and retention. Shipped: the durable store, capture at the
chokepoint, the rollback engine, the read/search API + retention enforcement, and the MCP tools (`operations_list` /
`operations_get` / `operations_rollback` — see `crates/cmdr-agent-tools/DETAILS.md`). The UI (the Debug panel and the
alpha dialog) builds on the read side.

## Why a separate durable DB

The index's stores are per-volume and delete-and-recreate on any schema change; the biggest, the drive index, lives in
`~/Library/Caches/` (Time Machine skips it, the OS may purge it; `crates/cmdr-index/DETAILS.md` § "Where the stores
live"). A mutation history is the opposite — valuable user data that must survive for years and span volumes (a copy
from disk A to disk B is ONE operation with one identity). So it's its own `operation-log.db` beside the durable app
data (`resolved_app_data_dir`), which Time Machine backs up normally.

The heavy-churn backup cost is accepted; retention (default 3 GB) bounds it. The named escape hatch, if it ever bites,
is a future "exclude operation log from backups" toggle (an exclusion attribute on the file) — not built, just the
identified reversible lever.

It is itself sensitive: a map of the user's file activity. It stays local, never transmitted (noted in
`docs/security.md`).

## The migration ladder — the reusable template

This is the codebase's **first forward-migration system**, and the template every future durable DB should copy. It
lives in `store/migrations.rs`.

- **Shape.** `MIGRATIONS` is an ordered `&[Migration]`, each `{ version, description, up: fn(&Transaction) }`. `up` for
  version N transforms the schema from N-1 to N (create tables, `ALTER TABLE`, backfill, add an index).
- **The runner (`run_migrations`).** Bootstraps the `meta` anchor table, reads the stored `schema_version` (absent ⇒ 0),
  and for each step newer than the stored version runs `up` + stamps the new version **in one transaction**, oldest
  first. Stepwise commits mean a crash between steps leaves a consistent intermediate version the next open resumes
  from.
- **Never destroy on a version gap.** A stored version _older_ than the ladder migrates up. A stored version _newer_ (a
  downgrade — the user ran a newer build, then an older one) is refused with a typed `SchemaDowngrade` error and the
  file is left untouched, because it may hold data this build can't represent. Recreating is reserved for a genuinely
  **unparseable** file, classified by the typed sqlite error code (`NotADatabase` / `DatabaseCorrupt`), never a message
  string. The file goes to the host's `set_aside` first (the app keeps a copy and tells the person, `state_recovery`); a
  caller that keeps nothing (tests and tools pass `&|_| None`) lets it be deleted.

Rules for adding a migration: append a step with the next version; **never edit or renumber a shipped step** (users' DBs
already ran it — editing it silently diverges their schema); write `up` against the schema the prior steps produce, not
the latest Rust structs.

**v2 (`migrate_v2_rollback_skip_reason`) is the ladder's first appended step**, and the worked example of the rules: one
`ALTER TABLE operation_items ADD COLUMN rollback_skip_reason TEXT`, nullable, no default, **no backfill**. Not
backfilling is the decision, not a shortcut: a v1 row's skip has no recorded reason, so any value picked for it would be
a fabricated fact in the user's own history. NULL reads as "reason not recorded" everywhere (`Option<SkipReason>` on the
read side), which is what actually happened.

**Ten columns are outside the ladder**: `operations.items_skipped`, `operations.items_brought_before`,
`operations.ways`, `operations.originals_kept`, `operations.files_not_transferred`, `operations.retried_as`,
`operations.job`, `operations.job_run`, `operations.stopped_on_purpose`, and `operations.left_out`
(`migrations.rs::BESIDE_THE_LADDER`, Decision/Why), and one table, `operation_not_transferred` (§ "What a job left
behind"). A version number makes every older build refuse the whole log after going back (0.66.0 is on v12), and a
column nobody has to understand is no reason for that. Each is added at open where it's missing, with no version: 0.66.0
names its columns, so it skips these, and leaves them NULL ("not known") on rows it writes. How many items were skipped
can't come from the rows instead: an item the operation left out has none. (Verified on a log this build wrote, read and
written by the code at tag `v0.66.0`, 2026-12-26.) ❗ Only a nullable column that no earlier version has to understand
may go this way.

**v13 says the journal holds an `edit`, and is no step** (`migrations.rs::HOLDS_AN_EDIT`, Decision/Why). An older build
fails its whole History on an operation kind or a not-rollbackable reason it doesn't know, so it has to refuse such a
file. As a step, the number would hide the history of everybody who goes back a version, most of whom never edited a
server's file. So this build reads v13, and the transaction that writes the first `edit` entry stamps it
(`writer/edits.rs::create`), so a crash leaves both or neither. The number stays once retention has pruned the entry.
The ladder's next step is 15. ❌ Don't store any other new token without a step or a number of its own, ❌ nor as no
reason the way `NothingToUndo` is (`types.rs`): that trick was for a build that had to keep opening the file. Pinned by
`src/writer/edits_tests.rs::an_older_build_opens_the_log_until_it_holds_an_edit` and the crash test beside it.

**v14 says the journal holds an operation that ended `partly_done`** (`HOLDS_A_PARTLY_DONE`), the same way and for the
same reasons: the transaction that writes the first such ending stamps it (`writer/op_state.rs::finalize_in`), so an
older build refuses the file. It leaves the file as it is, records nothing and offers no undo meanwhile, and a newer
build finds everything again. ❌ Never store such an ending as `done` or `failed` with a mark beside it: an older build
would read "done" over missing files. Pinned by
`src/store/not_transferred_tests.rs::an_older_version_opens_the_log_until_it_holds_a_partly_done_job`.

**Why no delete-and-recreate here** (the whole point): the index/importance caches wipe on a `SCHEMA_VERSION` mismatch
because their data is regenerable derived state. The operation log's data is the user's history — wiping it loses
undo-ability, which is exactly what makes the log valuable. So it migrates.

**The escape mark** (`src/store/escape_mark.rs`, Decision/Why): since the app path's escapes went live
(`cmdr_fs::app_path::ESCAPES_LIVE`, one-way), a stored path's plane-16 private-use code points mean raw bytes or units.
A row written before then can hold one as LITERAL text, and read live, `/d/\u{10FEC3}\u{10FEA9}.txt` names `/d/é.txt`, a
real, different file, so a rollback could act on it (APFS too, not only Linux). So the first write open with escapes
live stamps one `meta` row, `escape_mark_last_literal_op_id`, the newest op id then on record (`INSERT OR IGNORE`: once,
ever), and `stored_path_reading(conn, op_id)` answers `Literal` for an op at or below it (UUIDv7 ids sort by time as
text) and for every op while no mark exists. A reader turns a stored path into an app path with
`StoredPathReading::app_path`, which for `Literal` goes through `AppPathBuf::from_literal_store`: the file the row
named, exactly. No row changes shape, so it's no migration step. ❗ Every reader that turns a stored path into a typed
path goes through it; a `from_wire` of a stored row skips the mark. Tag writes journal here too (`OpKind::Tag`), so
they're covered.

**The planner reads every row typed** (`src/store/rollback_unit.rs`, Decision/Why; David, 2026-11-21). `UnitReader`
holds an op's `StoredPathReading` (read once per run) and the host's namer per volume, and turns each row into a
`UnitReading`: `Read(RollbackUnit)`, whose `AppPathBuf` paths every check (size, date, node) and every act reads, so an
undo acts on exactly what its checks read; or `Refused { unit, reason }`, the row with its stored text, which the loop
records as skipped with `reason` and ❌ never acts on (no pause, pace, or deepest-first turn; it still credits the bar).

- **A stored path no app path takes** (a `..` name, a NUL, anything `AppPathBuf::parse` refuses) is
  `SkipReason::UnreadablePath`. No operation Cmdr journals writes one (the journal interns every folder from a root, so
  relative text can't reach a row); it guards a damaged or hand-edited log. Why skip, not migrate or rewrite: the
  theoretical case gets the cheapest safe answer, and the stored row stays the evidence. A live root a rebase lands on
  that can't hold the names refuses the unit the same way (`rollback/live_roots.rs`).
- **The namer comes from `VolumeLookup::namer`** (default: the registered volume's own `Volume::namer` in `cmdr-fs`,
  which defaults to `BackendKind::namer`: a local disk is the host's, SMB and MTP units, the rest bytes; an archive
  volume answers per format, a 7z's UTF-16 as units), asked only for literal text holding an escape-range code point:
  every other text spells the same through either namer, so a row on a volume nobody registered reads exactly as it did.
  An unknown volume for text that needs one is the planner's "can't tell", `SkipReason::Failed` (the verdict an
  unregistered volume gets at the act), ❌ never a guessed namer. With escapes live each backend decodes its own
  alphabet (#1310), which is what `Volume::namer` names, so a pre-mark row read through the wrong namer would name
  nothing on that server.
- **On Windows a row reads by its own shape** (`StoredPathReading::app_path_as`, which a cell runs under either host's
  rules). A drive or UNC row reads `\` as a separator, as Win32 did when the engine acted: the engine journals an end
  that isn't a native path (a remote volume's text) as `std::path` split it, `to_string_lossy` of a `PathBuf` that
  `Path::join` built, so such a row can hold one (`C:/src\sub\a.txt`), and a name on a Windows disk can't. Refusing
  those (`Backslash`) would turn every folder copy's undo partial. A POSIX `/` row (the in-memory volume's, a POSIX
  server's) reads by POSIX rules, its `\` a name character. On macOS and Linux every row reads POSIX, byte for byte as
  before.
- **The writer stores app text, `/` between names** (`cmdr-operations`' `journal::journal_split`): a native end crosses
  up through `from_native` (a name that isn't Unicode text with its escape), so a Windows drive row stores `C:/Users/x`.
  The dir interning (`store/dirs.rs`) splits by `/` only: a native `C:\Users\x` interned as ONE name under `/` and read
  back as `/C:\Users\x`, a POSIX-shaped path no Windows volume answers, so every local undo there skipped as `Failed`
  (#1351, reproduced on Mami, Windows 10 22H2 NTFS, 2026-11-22). macOS and Linux rows keep their bytes (pinned by
  `journal_split_tests.rs`).
- **The books keep the journal's spelling**: the inverse op's rows, a skip's example name, the progress line, the
  dispatch summary, and the folder sweep's depth all read `rollback/target.rs`' `StoredPath`, split by `std::path`
  exactly as every row was made. A typed path writes its own spelling (`wire()`), escapes and all (Gotcha/Why, #1831):
  the inverse op is written after the escape mark, so it reads `Live`, and the literal text it used to write turned a
  name that isn't Unicode text into its U+FFFD look-alike and a literal U+10FEE9 into the byte `E9`, so the undo's own
  history named other files. A person reads that text through `shown()` / `shownName`. Pinned by
  `crates/cmdr-operations/src/rollback/planner_tests/escape_names_tests.rs`.
- **Evidence** (throwaway differential on macOS, 2026-11-21: the old `PathBuf` reading against the typed one over
  1,000,000 generated rows through a real store; POSIX, scheme, MTP, and drive-shaped dirs; names with `..`, `.`, NUL,
  `\`, `:`, NFC/NFD, U+FFFD, and literal byte- and unit-escape code points): with the host's namer every canonical path
  (908,891) is byte-exact in its act path, inverse-row split, skip name, sweep depth, in-place test, and root rebase;
  non-canonical text (`/./`, `//`, a trailing `/`, which no journal row holds) names the same place respelled; every
  `..` or NUL row is refused. With SMB's units namer, only text holding a literal escape-range code point differs (unit
  escapes where a `std::path` caller spelled byte escapes); SMB decodes its own alphabet (#1310), so the volume's namer
  is the reading that addresses the file.

## Case folding, not a collation

The index and importance stores register a `platform_case` collation for case-insensitive `UNIQUE`, which is why the
`index-query` tool exists at all (stock `sqlite3` can't read those columns). The operation log wants
`sqlite3`-inspectability, so it stores a precomputed `name_folded` column instead: `fold_name` lowercases (Unicode) then
NFC-normalizes, once in Rust at insert. It's a _record_ key, so it may differ slightly from a given filesystem's exact
case rules — acceptable for search, not a live mirror. Search queries the folded column with a plain b-tree index.
**Folding is never an identity**: the log can't know a volume's case or normalization rules, and on a case-sensitive one
(SFTP to Linux, S3, Samba with `case sensitive = yes`, case-sensitive APFS) `Media` and `media` are two folders. So the
`dirs` identity is the exact `name` (below), and the rollback's self-collision guard compares exact spellings (§ "The
two data-safety guards").

## Schema

Six tables plus `meta` (the migration anchor). Full DDL: `store/migrations.rs` (`migrate_v1_initial`, then each appended
step). The shape and its non-obvious choices (the fourth, `operation_tree_dirs`, has its own § "Tree summary", the
fifth, `operation_originals`, § "A compress's originals must still be there", and the sixth, `operation_agents`, §
"Which agent did it"):

- **`dirs` — interned directory prefixes.** `dir_id`, `volume_id`, nullable `parent_dir_id`, `name`, `name_folded`. A
  1M-file operation under one tree shares a handful of directories; interning stores each hot dir once, forever (reused
  across operations), and item rows reference a `dir_id` + a leaf name — so the DB and its backup don't bloat with
  repeated path prefixes. A **volume root** is a single row with `name = ''` and NULL parent, so a file directly at the
  root still has a dir to reference; `reconstruct_dir_path` walks `parent_dir_id` to it.
  - **Identity gotcha.** SQLite treats NULLs as distinct in a plain `UNIQUE`, so
    `UNIQUE(volume_id, parent_dir_id, name)` would fail to dedupe root-level dirs (NULL parent). The identity is a
    **unique expression index** on `(volume_id, IFNULL(parent_dir_id, 0), name)` instead — dir ids start at 1, so 0 is a
    safe stand-in for a NULL parent. `intern_dir` inserts with `ON CONFLICT` on that expression, then reads the id back.
  - **The identity is the EXACT name, never `name_folded`** (schema v3). A folded identity merged `/srv/Media` and
    `/srv/media` into one row spelled whichever came first, so on a case-sensitive volume a rollback looked in, or
    deleted from, the wrong twin (#527). `name_folded` stays as a plain column for search. On a case-insensitive volume
    two spellings of one folder now intern twice, which costs a row and nothing else: both resolve to the same folder.
  - **A `volume_id` that starts with `/` is a path, read as the drive at that path** (`filed_source_drive`, the source
    side only). Up to 0.66.0 a compress out of an archive or a snapshot on a local disk filed its originals under the
    disk's queue lane (`/`), and its undo then asked for a drive nobody could connect. A server's lane text
    (`sftp:host:22:user`) names no one place, so those rows stay refused. **Rows merged before v3 stay merged**: only
    the first spelling was kept and nothing recorded which items meant the other, so there's nothing to split them by.
    An item recorded under the lost spelling still resolves to the first one. Pinned by
    `intern_dir_keeps_case_and_normalization_twins_apart` and
    `v3_migration_keeps_merged_dirs_and_stops_merging_new_twins`.
  - **A remote volume's root is ONE name.** A remote path is rooted at `scheme://authority` (`adb://serial/…`,
    `sftp://test_user_1@nas:22/…`, `smb://nas/share`), and `intern_dir` keeps that head whole as the first name under
    the volume-root row (`split_scheme_root`); `reconstruct_dir_path` renders a chain led by such a name without the
    leading `/`. Splitting it on `/` like the rest drops the empty segment inside `://`, so `adb://serial/x` came back
    as `/adb:/serial/x`: a path no volume answers to, in the item views AND in the `RollbackUnit` the rollback hands to
    the volume. No real folder name can hold `://` (a name has no `/`), so the rule can't misfire on a local path. Rows
    written before it keep their mangled chain. Pinned by `intern_dir_round_trips_a_scheme_rooted_path`.
  - **On Windows a drive and a UNC share are ONE name each too** (`store/dirs.rs`, `split_root`): `C:/` (the letter
    uppercased, as the app path spells it) and `//server/share/`, each ending in `/`, which no real name can, so
    `reconstruct_dir_path` renders `C:/x/y` and `//srv/share/x` again, and a folder NAMED `C:` under `/` stays `/C:`.
    Split on `/` like the rest, they came back as `/C:/x/y` and `/srv/share/x`, paths a rollback would hand a volume
    that never held them. Only under the Windows rules (`PathFlavor::HOST`): on macOS and Linux `C:/x` is relative text
    and a leading `//` is the `/` root, so every POSIX row keeps its bytes. No migration: no Windows install has rows.
    The leaf joins by `join_leaf_text` (`Path::join`'s rule over `/` alone; `Path::join` wrote `C:/x\a` there), and the
    item tree by `tree/read.rs`'s `join_path`, which answers as `reconstruct_dir_path` does. Pinned by
    `a_drive_or_unc_path_is_one_root_name_on_windows` (on every OS, through `intern_dir_as`) and its POSIX twin.
- **`operations` — one row per batch.** `op_id` (the pipeline UUID), typed `kind` + nullable `archive_subkind`,
  `initiator`, the two-axis status (`execution_status` + `rollback_state` + nullable `not_rollbackable_reason`),
  `rolls_back_op_id` (the rollback linkage), source/dest volume ids, timestamps, `item_count` (the **planned** total, or
  what it did once finished; informational — NOT the completeness yardstick), `items_done`, `items_skipped` and `ways`
  (outside the ladder), `bytes_total`, `search_coverage` + `search_coverage_reason`, and an optional dev-only
  `dev_summary`. **No stored rendered summary**: the UI label is formatted client-side from the typed fields so it
  localizes per viewer; `dev_summary` is dev-only and never shown in the alpha dialog. Two v6 columns serve the item
  tree (§ "Tree summary"): the nullable `tree_summary` (`TreeSummaryState`, `built` or NULL) and `outcome_generation`.
- **`OperationRow.inverse_op_id` is read-side only, and every reader fills it.** It's the mirror of the stored
  `rolls_back_op_id` (the newest operation reversing THIS one), resolved through the partial `operations_rolls_back`
  index by `store::fill_beside_the_row` right after the mapper runs, because the mapper holds a `Row` and not the
  connection. Every reader that hands an `OperationRow` out calls it, so a `None` always means "nothing reverses this"
  rather than "this reader did not look". While a row reads `rolling_back` the field names the LIVE reversal, which is
  what lets the history dialog offer it Pause and Cancel without a second round trip. A reversal that still waits in the
  queue isn't journaled yet, so until it runs the field names an earlier try, or none.
- **`operation_items` — per-item rows.** `seq` (order within the op, for grouped display and reverse-order rollback),
  typed `entry_type` (file/dir) and `row_role` (`rollback_unit` / `search_only`), interned `source_dir_id` +
  `source_name` (+ folded) and nullable dest equivalents, `size`, `mtime`, typed `outcome`, `overwrote`, and the
  nullable typed `rollback_skip_reason` (v2). That last column has exactly ONE writer — the rollback engine, on the
  original op's rows, alongside `outcome = skipped` — so its vocabulary can't drift: a `Skipped` outcome written by a
  mutation path means something else entirely and correctly reads NULL, as do pre-v2 rows and the inverse op's mirror
  rows (the reason is a property of the item the engine examined, and the inverse row reaches it via
  `rolls_back_op_id`). The plain name `skip_reason` stays free for a future "why did the OPERATION skip this item". No
  index: read per row, never filtered on. The nullable `dest_inode` + `dest_birth_ns` pair (v4) is the
  `cmdr_fs::volume::NodeIdentity` the item landed as at its dest, both set or both NULL, the inode bit-cast to a signed
  integer; a trash writes it, and a copy or move onto a local disk (§ "A landed item must still be the node that
  landed"). The nullable `tags_before` + `tags_after` BLOB pair (v5) is a tag write's Finder-tags value around the
  write, both set or both NULL, only on a `tag` op's rows (§ "A tag write restores the exact prior value"). The nullable
  `attrs_before` + `attrs_after` TEXT pair (v7) is an attributes change's values, same rules (§ "An attributes change
  restores the exact prior state"). The nullable `source_mtime` (v9) is a copied file's ORIGINAL's own date, beside
  `mtime`, which on most rows is the landed copy's (§ "A copy's original must still be there"). The nullable `came_home`
  TEXT (v10) is both files' looks after a move back that couldn't remove the moved copy (§ "A move back that's half
  done"). An `outcome` may read `pending` (v12, a step that changes no table and is there so an older build refuses the
  file): § "A metadata write is recorded before it happens". A `kind` may read `edit` (v13, stamped with the first one),
  and an `execution_status` `partly_done` (v14, the same way). Directories the op created are **first-class `dir` rows**
  sequenced after their contents, so a `seq DESC` rollback removes files before the dirs that held them. Names are
  indexed folded (search) and, unlike dirs, **not interned** — a b-tree handles the massive duplication across a large
  op fine, and names must stay directly queryable. The nullable `self_dir_id` (v6) is a DIR row's own folder on the op's
  tree axis (§ "Tree summary"). Indexes: `(op_id, seq)`, `(source_name_folded)`, partial `(dest_name_folded)`, and
  `(op_id, source_dir_id, source_name_folded)` plus partial `(op_id, dest_dir_id, dest_name_folded)`, which serve "this
  folder's files of this op, in name order" and which the writer builds after open, outside the ladder (§ "Tree
  summary").

## What a job left behind (`src/store/not_transferred.rs`)

A copy or move that carries on past what fails (`crates/cmdr-operations/DETAILS.md` § "Carrying on past a file that
fails") hands its list to `OperationJournal::record_not_transferred` before it finalizes, and the finalize writes it in
the transaction that writes the status.

- **`partly_done` is for one that went through.** One that stopped or was canceled keeps `failed` or `canceled`, with
  the same list, and stamps no version: an older build reads its row truthfully and skips the list.
- **`operations.files_not_transferred` is how many files stayed**, NULL where there's no list.
  `operation_not_transferred` has a row per listed item: the path, folder or file, the files in it, why
  (`NotTransferredReason`), and whether what it was to replace still stands. A row with a `place` is one nobody can tell
  about, and has no reason.
- **The engine caps the list, the count beside it is the real one.** `files` can be more than what the rows add up to.
- **An item here has no `operation_items` row**, so an undo never touches one. A "not sure" item may be at its `place`
  all the same, so the undo names it: `RollbackReport::not_sure`.
- **Paths are plain text, ❌ not interned**: an older build's retention collects the folders nothing it knows of names.
- **The rows go with their operation** (`ON DELETE CASCADE`), whichever build deletes it.
- **A reason this build doesn't know reads as `Other`**: a newer build may add one without a number of its own.
- `query::get_operation` answers it as `OperationDetail::not_transferred`; the list's rows don't have it.
- **`operations.left_out` is everything a job left out, whyever** (`src/writer/left_out.rs`, #1995): what the list above
  has no place for, like a pipe, an archive's unsafe names, what a move left in the old place, and last writes no drive
  confirmed. A JSON text that only its host reads (`cmdr_agent_tools::SettledOp::for_the_log`), written after the
  finalize, since the ending's last part comes later. ❗ NULL is "nobody knows" (an older build's row, or a crash in
  between), ❌ never "nothing". ❌ No backfill.
- **`operations.retried_as` is the operation a Retry started in this one's place** (`OperationLogWriter::note_retried`,
  `src/writer/retried.rs`), whether this one failed or was partly done. NULL where nobody retried it.

## The writer (`writer.rs`)

One dedicated OS thread owns the single write connection; the cloneable `OperationLogWriter` handle is the only way in.
Message surface: `OpenOperation` (insert the header, `Running`, its tree summary `built`), `RecordItems` (batched insert
of a slice in one transaction, interning dirs + folding names), `IntendItems` (a chunk of pending rows, all or none, a
barrier) and `SettleItems` (what became of them; `src/writer/intend.rs`), `FinalizeOperation` (write terminal state,
return per-`row_role` durable counts), `SetRollbackState` and `SetItemOutcomes` (the rollback engine's two writes, each
a barrier), `FillSelfDirs` and `WriteTreeSummary` (a tree backfill's two writes, each a barrier,
`src/writer/backfill.rs`), `BuildTreeIndexes`, `Prune` (retention), `Flush` (barrier), `Shutdown`. `RecordItems`,
`SettleItems`, and `SetItemOutcomes` carry the op's tree-summary delta in their own transaction
(`src/writer/tree_summary.rs`, § "Tree summary").

- **Lossless with backpressure.** The channel is a bounded `sync_channel`; `record_items` blocks briefly if the writer
  falls behind rather than dropping. Safe for "logging never slows an op": a batched row insert is far cheaper than the
  per-item file I/O the op already does, so the writer outpaces every real op and the block is a theoretical backstop. A
  DB _error_ on one row (not fullness) logs and drops THAT row — the op never fails for a journal problem.
- **Completeness accounting is the writer's contribution, not its judgment.** `finalize_operation` returns
  `FinalizeOutcome { rollback_unit_rows, search_only_rows }` — the durably-written counts per role. The **capture
  layer** compares them against the `record_item` calls it actually _issued_ (items reached — NOT the planned
  `item_count`, which a canceled op never reaches) and, on a shortfall, degrades: a missing `rollback_unit` row ⇒
  `not_rollbackable(journal_incomplete)`; a missing `search_only` row ⇒ `search_coverage = top_level_only`
  (`search_row_incomplete`). The writer supplies the numbers; it does not itself compute eligibility.
- **Eligibility lives upstream.** The net-new flag and `archive_edit` subkind the capturing driver knows feed the
  capture layer's eligibility computation, which passes the already-typed `rollback_state` + reason + subkind into
  `FinalizeOperation`. `writer.rs` stores what it's given — keeping data-safety-critical business logic in the TDD'd
  capture/rollback layers, not the writer. (This is a deliberate divergence from a "finalize computes eligibility"
  reading of the plan: storing the terminal state the caller computed keeps the writer single-responsibility and avoids
  a dead net-new field it would ignore.)

## Capture — journaling every mutation at the chokepoint

`capture.rs` is the journal half of the pipeline observer seam; the write pipeline's glue lives in
`crates/cmdr-operations/src/journal.rs`. Together they make every managed mutation journal itself with per-item rows,
two-axis status, and computed rollback eligibility — without measurably slowing the op.

### The seam: an operation's journal, fixed at open

**The journal lives in an `OperationLog` handle** (`handle.rs`): its slot, the recording gate, and the writer. The app
builds ONE (`operation_log_host::install`, first thing in `setup`), hands it to the write engine
(`host_wiring::operations::install`), and opens it late (`OperationLog::open`, from `operation_log_host::start`).
`OperationLog::journal_open` returns an `OpJournal`, the operation's journal fixed at open, and the write engine keeps
it in the operation's scope (`OpScope`, `crates/cmdr-operations/src/scope.rs`) for every record, note, and the finalize.

- **`open` publishes last.** It migrates the store, spawns the writer, reconciles the operations a crash left
  `rolling_back`, and only THEN puts the journal and the writer in the slot, in one write. So nothing can journal, and
  no rollback can be dispatched, into a reconcile. Once per handle: a second `open` is `AlreadyOpen` and starts no
  second writer, and a failed one leaves the handle without a journal (the app runs without history rather than refusing
  to start).
- **An operation is journaled wholly or not at all, decided at open.** One opened before the journal was (or while
  recording is off) holds an empty `OpJournal`, so every later record, note, and finalize no-ops even if the journal
  arrives mid-op: a tail and a finalize sent to a journal that never opened it would be rows with no header. The type
  carries it, so nothing has to remember. Pinned by `handle/tests.rs`.
- **Why it rides the operation's scope, not the sink.** The write engine already carries one `OpScope` per operation
  (its seams and status cache), so the journal joins it there and reaches every record point the state reaches. The hard
  constraint holds: the sink stays a sink, and nothing here extends `OperationEventSink`.
- **Testability holds.** Every test builds its own handle, so none needs a lock. A test of the operation log builds an
  `OperationLog` directly; a write-pipeline test builds an engine journaling into a temp-DB log of its own
  (`cmdr_operations::testing::TestOperationLog`, `crates/cmdr-operations/DETAILS.md` § "Test isolation: an engine of the
  test's own"). A test that drives an engine function directly opens the journal on the same state's scope it passes in.
- **Lifecycle.** `journal_open` is called when the op actually STARTS (inside the manager's deferred), not at
  registration, so a queued op that's canceled before admission never journals and leaks no accumulator. The finalize
  removes the per-op accumulator.
- **Header aggregates (`item_count` / `items_done` / `bytes_total`).** `open` writes a provisional `item_count` (the
  top-level source count, known before the scan) plus the destination volume; finalizing then refines the three
  aggregates from the engine's record of how each item ended (`finalize_op_recorded`,
  `crates/cmdr-operations/DETAILS.md` § "One ending per item"), ❌ never from the live status the queue UI drives. An op
  that stopped before it knew its totals keeps the open value of `item_count`. An archive op reports entries
  (`finalize_archive_op`), and a compress that stopped reports none done, since no archive holds them. A compress's
  header also names the SOURCE volume (`open_compress_op`), where an in-ZIP edit names the archive's volume on both
  sides. **The unit differs by kind, matching that kind's row granularity**: a copy or cross-FS move reports scanned
  LEAF files, a same-FS move reports top-level ITEMS (one rename-back reverses a whole subtree, so that's what its rows
  count). These fields are informational (the dialog's title words them, `operation-log-labels.ts::operationSummary`),
  NOT the rollback yardstick — completeness still compares ISSUED vs written per `row_role` (above).
- **`items_brought_before` says how many of the skipped ones an earlier run of the same job had brought already**, which
  the UI words as "already there". NULL is none.
- **A finished op counts what it did, and `items_skipped` says what it left out** (#2549). `item_count` and `items_done`
  agree there. An undo is the exception: its `item_count` keeps the items it left alone, and the title reads
  `items_done`. ❗ **NULL means "not known"**, ❌ never 0: a row still running, one a crash cut off, a Finder tag edit,
  and every row by 0.66 or earlier, whose counts held the skipped ones too. Nothing in such a row says how many those
  were, so it keeps its count and claims nothing. Undo reads the items, ❌ never these numbers for what to take back
  (`an_undo_does_the_same_whatever_the_header_counts`).

### The decisions the capture layer owns (the writer doesn't)

- **Eligibility, `compute_eligibility`** — pure, tested in isolation: copy/move rollbackable iff nothing overwrote;
  delete never (`permanent_delete`); trash/rename/create-folder/create-file/tag open rollbackable (rechecked at rollback
  time, in the rollback engine); compress rollbackable iff net-new (`archive_overwrite` otherwise); zip-inner edit not
  yet (`zip_edit_unsupported`). `execution_status` is deliberately NOT an input — a failed/canceled op stays
  rollbackable for what it reached.
- **A driver's note beats the rule, `note_not_rollbackable`** — some reasons aren't derivable from the item rows at all,
  so the DRIVER states them and `finalize` takes the note over `compute_eligibility`. Two are move-shaped:
  `directory_merge` and `staged_conflict_resolved` (see §§ "Why a directory merge isn't reversible" and "A staged write
  records where the file will LIVE"). `trash_location_unknown` is a trash row with no in-trash location to restore from
  (`cmdr-operations` `journal::record_trashed`; Linux's XDG trash when the layout doesn't show it). `overwrote` is noted
  too where a FOLDER took a file's place: its rows each name a file in the folder, and none replaced anything. Only once
  the file set aside is dropped for good (`transfer/copy/settle.rs::commit_journaling_created_dirs`,
  `transfer/volume/displaced_destination.rs::replaced_for_good`): one put back, or kept beside the folder after a stop,
  isn't lost. First note wins, and it's op-wide, like every other eligibility input: one merged item makes the whole
  operation unreversible.
- **Its own rollback, `record_own_rollback`** — a Cancel that rolls back is no operation of its own, so the driver hands
  over what that did, and `finalize` writes it on the rows and picks the state (§ "A rollback that was part of a
  cancel"). A note or an overwrite still wins over it, and completeness is checked after it.
- **Completeness, `apply_completeness`** — the per-`row_role` issued-vs-written check. The `WriterJournal` accumulates
  the count of `record_item` calls it ISSUED per role; `finalize` compares them to the writer's durable counts and, on a
  shortfall, downgrades: a missing `rollback_unit` row ⇒ `not_rollbackable(journal_incomplete)` (a lossy journal must
  never claim rollbackability); a missing `search_only` row ⇒ `search_coverage = top_level_only`
  (`search_row_incomplete`). Compared against ISSUED, never the planned `item_count`. The correcting re-finalize fires
  only on a real drop, so it's rare.

- **Something to undo, `only_with_something_to_undo`**: an op stays `rollbackable` only while a durable row of it awaits
  an undo (`FinalizeOutcome::awaits_undo`, the rows a reversal streams). ❗ Without one, `FinalizeInputs::landed` (what
  the engine's ending record says took effect) picks the reason: nothing landed ⇒ `nothing_to_undo` (stopped or refused
  before its first item, or every item left out), something did ⇒ `journal_incomplete`, since the rows miss it. A batch
  rename that copies, cancelled between a landed copy and its original, is one. ❌ Never `items_done`: a finished op's
  counts what was in place already. Any other state, and its reason, stands. Last, after completeness.
- **`nothing_to_undo` is stored as NULL** (`NotRollbackableReason::stored` / `as_read`): an ended operation, no undo
  itself, that's `not_rollbackable` with no reason. **Why:** an earlier version with the same schema opens the log after
  someone goes back to it, and one row with a token it doesn't know fails its whole History list. NULL reads there as
  "no Roll back button". ❗ So a new token in a column an earlier version reads is a schema step, or it's stored as
  something that version knows.

The `WriterJournal` also **batches** rows and **auto-assigns `seq`** in recording order, so record points never track it
(§ "When a waiting row reaches the writer").

### When a waiting row reaches the writer

A recorded row waits in memory (`src/capture/open_ops.rs`), and whichever of these comes first hands it to the writer,
with every other row its op has waiting:

- **512 rows wait** (`RECORD_BATCH`), so a huge op coalesces into batched writer transactions. A row costs the op a
  buffer push, never a transaction: at 200,000 moved items the journal was ~1.6% of the rename loop's thread, the rest
  the writer's own (`docs/notes/move-start-200k-2026-12-13.md`, #1968).
- **250 ms passed since the first of them was recorded** (`FLUSH_INTERVAL`), on the timer's own thread
  (`operation-log-flush`), so it holds for an op that stands still too: a big file, a clash waiting for its person, a
  server that hangs (#2154). With no row waiting the thread sleeps with no timeout and costs nothing.
- **The op finalizes.**

**A staged move's rows wait longer: until its files are in place** (`OpJournal::hold_rows`, then `release_rows`;
`transfer/move_op/cross_fs.rs`). It records each file under its final path while the copy still sits in
`.cmdr-staging-<op_id>/` (§ "A staged write records where the file will LIVE"), and a crash there throws the copies away
with every original still home. Written early, those rows would list files as moved that never left. So neither the
timer nor a full batch takes them; the op's end does, less what a retraction took back. A release goes over in batches
of 512, so a crash right after it keeps those already written. ❗ Only up to 65,536 rows (`HELD_BATCH`), which keeps a
move of millions from holding a row in memory for each: a bigger one that crashes while it copies does list some. It's
never undoable, so only the list is wrong.

**So a crash loses the rows of the last 250 ms or so, and nothing else** (a staged move's: all it held): the next launch
finds whole committed batches only, and ends the op as rollbackable as missing rows allow (§ "Operations a crash
interrupted": a move never, a plain copy for what it kept). A writer that's behind (a long prune, an index build,
another program holding the write lock) widens that by however far, and macOS lets the timer run late for a process it
treats as background (400–450 ms measured, not 250: macOS 27.0, `taskpolicy -b`, 2026-12-23). Like any SQLite commit
under WAL with `synchronous = NORMAL`, a flushed row survives the app dying; after a power cut the newest commits can be
gone.

**A batch waits for a program that holds the write lock** (a database browser, `sqlite3`) up to the 5 s busy timeout,
since every write transaction begins IMMEDIATE (`store/connection.rs`). ❌ Not a deferred one: it reads before it
writes, so SQLite refuses its first write at once and the batch loses every row. Pinned by
`writer/tests.rs::a_batch_waits_for_another_program_to_let_go_of_the_history`.

**What the timer can't see: rows the write engine hasn't recorded yet.** Two record late, and a crash before that loses
more than the last moment: a volume transfer (a server, a phone) records a top-level source's files when that source is
done, so ONE big folder's rows all come at its end; and a copy's created folders come after its files.

How the timer, a full batch, the op's end, and a retraction stay out of each other's way:

- **One lock over every open op's rows.** The timer takes rows and queues them without letting go of it. So whoever
  takes rows next finds each one either still waiting or already queued ahead, and nothing is written twice, lost, or
  out of `seq` order. A finalize removes the op under that lock, so the timer can't reach an op that ended.
- **The timer only OFFERS** (`writer/offer.rs`, a `try_send`): ❌ never a blocking send, since every op records under
  the lock it holds. Without room the rows go back and wait on.
- **After offering it waits, with nothing locked, until the writer has caught up.** ❗ Else a writer that stands still
  for minutes would find a message per op per tick in its bounded queue, and once that's full an op's own batch blocks
  on the database.
- **A row for an op that isn't open is dropped with a warning**: its counts are settled, and a fresh accumulator would
  start `seq` at 0 again and get flushed.

The browser build has no timer: no thread to run it on, and its database lives in the page's memory anyway.

Pinned by `src/capture/flush_tests.rs`, whose clock moves by hand (`WriterJournal::stepped`), with the timer's thread
run against a writer that only queues (`writer/offer.rs`'s `HeldWriter`); by
`capture/tests.rs::a_crash_mid_batch_keeps_whole_batches_and_no_move_claims_a_rollback`; and through the real engine by
`cmdr-operations`' `journal_capture_tests.rs::a_copy_waiting_on_a_clash_has_its_landed_files_in_the_history`.

### A metadata write is recorded before it happens

A tag write or an attributes change destroys the one thing its undo needs, the value before, and nothing left on disk
says it was there. So their rows don't follow the write, they lead it (`OpJournal::intend`, `src/capture/intended.rs`):

1. The caller hands over a chunk of up to 256 rows (`OpJournal::INTENDED_CHUNK`), in the order it's about to write their
   items, each with the value before and the one the write is to leave.
2. The journal gives them their `seq`s, and the writer commits them as `pending`, all of them or none. `intend` returns
   once they're committed.
3. The caller writes the items, and reports each write that landed, with what it LEFT (`IntendedRows::wrote`).
4. `settle` says the rest in one message: a reported row turns `done`, with another result than intended where there was
   one, and a row nobody reported goes, as if it had never been recorded.

**A row stays `pending` when nobody can say whether its write landed**: the app died in the chunk, or the volume left in
the middle of that one write (`IntendedRows::in_doubt`). The undo finds out by looking at the item (§ "A tag write
restores the exact prior value", § "An attributes change restores the exact prior state"):

- It holds exactly `after`: the write landed, and is undone like any.
- It holds `before`: the write never happened. The row goes, and no count, report, or inverse row mentions it
  (`bookkeeping.rs::never_happened`). A pass that met only such rows finishes a partly undone op.
- Anything else is skipped with its reason, as ever, and is history from then on.

**Until then no read shows it**: not the item list and its count, not a search, not the tree, its summary, or its
backfill, nor "where an item landed" (`IS_HISTORY_SQL`). Decision/Why hidden rather than worded: the person can't act on
"maybe", and the detail of an interrupted op already says it may be missing something. The op offers its undo all the
same, also with nothing else in it. An undo of PICKED items leaves the pending ones alone (`PageFilter::admits`), since
nobody could pick them, so the op stays partial and "Roll back the rest" takes them.

- **The caller's half is one per host**: `crates/cmdr-operations/src/journal_in_place.rs` for Change attributes and the
  tag rename, `tags_journal.rs` beside the app's tag writers. Both wait for the commit on a blocking thread. ❗ The two
  walks read each item AGAIN right before its write: the rest of the chunk, or a pause, sits between. The app's writers
  don't: they have no pause, and write from the one read of the whole selection their action decides on (a toggle asks
  what ALL files carry), so a tag another app sets in between is overwritten.
- **❌ No lock is held while the chunk commits.** The `seq`s are taken under the ops lock, the wait comes after it, and
  the counts after that.
- **A history that can't take the chunk costs one wait** (up to the 5 s busy timeout), ❌ never one per chunk: from
  there on the op records each write after it (`OpAccum::records_after`), like every other kind. What doesn't go in then
  ends the op as `journal_incomplete`, through the completeness check. A chunk goes in whole or not at all, so nobody
  writes on half a promise.
- **The completeness check counts a pending row as written.** A settle the database refuses leaves its rows pending,
  which is still true of them, so the op stays undoable. The writer keeps what was refused and says it again before an
  operation ends (`writer/intend.rs::settle_again`), so a file another program holds for a moment leaves nothing in
  doubt.
- **It covers the app dying, ❌ not a power cut.** `synchronous = NORMAL` commits without flushing the disk, so after a
  power cut the newest commits can be gone, a chunk's rows with them, while its writes are on disk. Those files then
  have no undo. Flushing per chunk would cost every edit a disk flush per 256 files for that.
- **Not for a kind whose items say what happened.** A copy, a move, or a trash leaves its evidence on disk, and its rows
  aren't the only record of what was there.

Pinned by `src/capture/intended_tests.rs` (durable before the first write, unseen, settled three ways, settled at the
end after a refusal, a file that takes no rows, nobody else waiting), `planner_tests/pending_tests.rs` (what the undo
does with each), and end to end, a crash before, inside, and after a chunk:
`crates/cmdr-operations/src/attributes/crash_tests.rs` and `tag_rename/crash_tests.rs`.

### Why a reader waits for `write-settled`

**A reader can only trust an op's rows once `write-settled` has fired**, and that is a consequence of the batching
above, not a nicety. An op's newest rows sit in memory until `finalize` flushes them (all of them, for an op quicker
than `FLUSH_INTERVAL`), and every write path emits its terminal event (`write-complete` / `write-cancelled` /
`write-error`) from inside the handler, BEFORE `journal::finalize_op` runs. `finalize_operation` then blocks on the
writer thread's reply, so it doubles as the durability barrier, and only after it returns does the `WriteSettledGuard`
drop and emit `write-settled`. So a frontend reading `get_operation_log_detail` on a terminal event sees a page that
misses its last rows, and an EMPTY one for a quick op. The frontend side of this contract lives in
`apps/desktop/src/lib/file-operations/settled-operations.ts`.

### A rollback that was part of a cancel

A cancelled copy or move that rolls back reverses its own in-memory ledger
(`crates/cmdr-operations/src/transfer/DETAILS.md` § "What a reversal does with that identity"), and starts no inverse
operation. It hands the journal an `OwnRollback` right before `write-cancelled` tells the person the same
(`cmdr-operations`' `journal_own_rollback.rs`): how it ended, and each item it decided by where that had LANDED. So the
history ends up as after a Roll back of its own: `rolled_back` and `partially_rolled_back` in the same sense, each row's
outcome with its skip reason, "Roll back the rest" for what stayed. ❗ Without it the operation still reads as undoable
with every row `done`, and an undo pressed days later takes back whatever a later operation put at those paths.

- **It waits until `finalize`** (`capture/own_rollback.rs`). The rows of the folders the operation made are only
  recorded after its rollback, and rows can still sit in the journal's buffer.
- **The writer finds the rows by destination** (`writer/own_rollback.rs`), one pass over the operation's rows by
  interned folder, and changes them through `apply_set_item_outcomes`, so the tree summary moves in the same
  transaction. An item with no row (a merge's child) changes nothing.
- **`rolled_back` takes two words for it**: the rollback's own, and no row still waiting for an undo. A rollback stopped
  before it did anything leaves the operation `rollbackable`.
- **A reason against undoing it stands** (`overwrote`, a merge): what was replaced isn't back. The rows still say what
  became of each item.
- **Outcomes that couldn't be written end as `journal_incomplete`**: rows that say `done` about items that are home are
  the very thing this is for.
- A staged move that stopped with nothing at the destination took its rows back already, so it hands over the outcome
  alone (`transfer/move_op/cross_fs_stop.rs`).

Pinned by `crates/cmdr-operations/src/own_rollback_tests.rs` (a copy and a move on the disk, a copy between volumes) and
`src/capture/own_rollback_tests.rs`.

### Per-kind record points and granularity

Each point is where the op already stats the item, so journaling is near-zero marginal cost (no new syscalls, but for
the one `lstat` per file a volume transfer onto a local disk reads its landed node with). The row SHAPES below (which
side each row's source and dest sit on, created-in-place folder rows, a folder unit's `size` being its inode length) are
pinned through the real capture paths, resolved to full paths, in
`crates/cmdr-operations/src/journal_row_shape_tests.rs`. Three facts a reader of rows trips on:

- **Dest presence**: every `rollback_unit` row carries a dest except a delete's (source only). A `search_only` leaf
  carries one only when its top-level item's landing is known (a trash the OS reported no in-Trash path for records them
  source-only).
- **Only a batch rename writes non-`done` rows of its own** (`skipped` / `failed`, no `rollback_skip_reason`), each
  naming the destination it was MEANT to reach, so a dest never proves a row landed. Copy, move, delete, and trash
  journal only what landed: a file skipped on a conflict, or a folder that already existed, has no row.
- **`search_only` rows include `dir` rows**: the drive index enumerates every descendant, folders included
  (`apps/desktop/src-tauri/src/host_wiring/operations/index.rs`, `enumerate_from_id`).

The per-kind record points:

- **copy** — per-leaf `rollback_unit` rows at `transfer/copy/single_item.rs` (right where each file commits to the
  `CopyTransaction`, carrying the overwrite flag, the landed file's own `mtime` and node, off the ledger's own `lstat`,
  and the original's date off the stat the copy made), plus the **created-directory rows** from
  `CopyTransaction::created_dirs`. Files record during the op, dirs after, so dir `seq` > their contents' `seq` the
  rollback engine removes files before dirs. The dir rows land on EVERY terminal path, not only the successful one — a
  canceled copy keeps the directories it created, and without their rows a reversal puts every file back and leaves the
  destination's empty skeleton standing. `copy/mod.rs` routes all its terminal arms through one
  `commit_journaling_created_dirs`, so the next arm added can't forget; `volume/copy.rs` journals once post-loop, before
  it branches on the terminal state.
- **delete** — per-leaf at `delete/walker.rs` and `delete/volume_walker.rs`, one row per file, deliberately (a 1M-file
  delete journals ~1M rows on the order of tens-to-~150 MB — leaf search is the requirement, and retention (§
  "Retention") manages the cost, NOT a row cap). Delete is never rollbackable, so these rows exist purely for "when did
  I delete `dog.jpg`".
- **same-FS move + trash** — the **top-level** `rollback_unit` row (one rename-back / one restore reverses the whole
  subtree) at `transfer/move_op/` / `delete/trash.rs`. A move records where the item LANDED (a conflict can send it
  aside to a fresh `name (N)`), for the unit row and the search-leaf rebase alike; recording the name that was taken
  aims the reversal at a file the operation never touched. A moved, copied, or trashed LINK's row has no size, since a
  volume lists none for a link and the undo's recheck would read one as a change; its date and node still prove it. A
  merge is not reversible at all — see § "Why a directory merge isn't reversible". Trash also captures the OS
  `resultingItemURL` (the in-trash location) as the row's dest, so the rollback restore knows where to move it back
  from. The subtree's `search_only` leaves come from the **drive index**, not a filesystem walk — see § Search-leaf
  enumeration.
- **cross-FS move** — per-leaf via `copy_single_item` (it stages a copy), same as copy; the op's `kind` is `move`. The
  rows name the FINAL destination, never the staging path, and a phase-3 conflict makes the op not-rollbackable — see §
  "A staged write records where the file will LIVE". It records **created-directory rows** too, rebased through the same
  `staging_dir → destination` arithmetic phase 4's flush already uses; without them a reversal restores every file and
  leaves the moved folder's empty skeleton at the destination. **An EMPTY folder it moved is no such row**: nothing in
  it would bring it home, so its row names where it came from, like a file's, with its landed node and no size or date
  (`transfer/move_op/cross_fs_folders.rs`; between volumes `transfer/volume/held_sweeps.rs::record_folders`). Empty
  means the scan found no file and no folder in it (on a volume: the copy put nothing in it), and it landed as itself:
  one merged into a folder that stood there gets no row at all, as before.
- **batch rename** (Ask Cmdr's reviewed plans, `rename/bulk.rs::record_bulk_rename_outcomes`) — one `rollback_unit` row
  per APPLIED row, source → destination, with the size + mtime the review preflight already fingerprinted (no new stat).
  **The mtime crosses a unit boundary here and `journal_snapshot` owns the conversion**: a local fingerprint holds
  NANOseconds (`Metadata::modified` as `u128`), while this column and `verify_snapshot`'s live counterpart
  (`FileEntry::modified_at`) are whole Unix **seconds**. Floor-divide, matching `Duration::as_secs` on the read side,
  and convert with `try_from`, never a saturating `as` cast. Journal nanoseconds and every undo reports drift and
  refuses, silently disabling undo; journal `None` and identity rests on size alone, so a same-size replacement file
  gets renamed back in place of the original. A remote fingerprint already holds seconds and passes through untouched; a
  backend that reports no mtime records `None` and falls back to the size-only check. ❗ A folder's row says `dir`
  (`recorder.rs::entry_type_of`): it has no size or mtime, so recorded as a file it was `UnverifiablePrecondition` and
  undo left every renamed folder under its new name.
- **tag** and **attributes** — a chunk at a time, before its files are written (§ "A metadata write is recorded before
  it happens"). The app's own tag writers aren't an engine op: they open one `tag` op through
  `OperationLog::journal_open` with their first write (§ "A tag write restores the exact prior value").
- **compress** (`archive_edit`) — spawns directly (not through `start_write_operation`), so `copy_into.rs`'s deferred
  carries its OWN open/finalize bracket. The compress driver supplies the `archive_edit` subkind + a net-new flag
  (probed before the seed overwrites the target) via `ArchiveProvenance`. The subkind is written when the row OPENS, so
  a running compress reads as one, and one a crash cut off keeps its name; finalize writes the same. The journal can't
  derive either: both compress and zip-inner edit share durable `OpKind::ArchiveEdit`, while live progress identifies
  compress separately. A net-new compress records the created archive as its single `rollback_unit` item (with a
  size/mtime snapshot for the rollback drift recheck), lists what it packed beside the items for the undo to check (§ "A
  compress's originals must still be there"), and finalizes `rollbackable`; an overwrite of a prior archive is
  `not_rollbackable`; a plain into-archive edit journals its header only (not rollbackable in v1).

### Search-leaf enumeration (`crates/cmdr-operations/src/journal_search.rs`)

For same-FS move + trash, the subtree's descendant leaves are read from the DRIVE INDEX (zero extra filesystem I/O,
through the engine's `OperationIndex::search_leaves`, whose app answer and its gates live in
`host_wiring/operations/index.rs`) and recorded as `search_only` rows so "when did I trash `dog.jpg`" hits inside a
trashed folder. Two hard ordering rules:

- **Enumerate BEFORE the OS mutation**, buffered in memory: the index reconciler prunes the subtree the instant it sees
  the trash/rename FSEvent, so a later read would find the rows gone and wrongly stamp `full`.
- **Persist only AFTER the top-level item succeeds**: both loops process per item with partial failure, so a failed item
  must record no leaves (search has no per-item outcome filter — leaves for a never-trashed subtree would return a trash
  that never happened).

`search_coverage = full` is gated on the subtree being PRESENT + CURRENT (`min_subtree_epoch > 0` AND
`== current_epoch`, read via the sanctioned `ReadPool` — never a raw rusqlite dep on the index DB) AND the volume index
`Live` (active + `Fresh`); otherwise it downgrades to `top_level_only` with a typed reason
(`index_absent | index_stale | volume_not_live | capped`). The leaf read is bounded by `SEARCH_LEAF_CAP` (50,000) via
`IndexStore::list_children_on_limited`'s `LIMIT cap + 1`, so a 1M-child folder pays a bounded (~59 ms) synchronous read
before the sub-second rename, not a 1M-row one; over the cap ⇒ top-level row only + `capped` (rollback unaffected — the
top-level row is the undo unit regardless). Numbers + the cap-tuning rationale:
`docs/notes/operation-log-capture-bench.md`.

### Turning recording off (`recording.rs`)

`operationLog.enabled` (default on) is the user's opt-out from recording file activity (CRA Annex I, Part I, (2)(l)).
The registry entry and its Settings row live in `apps/desktop/src/lib/settings/definitions/behavior.ts`; Rust seeds the
gate from `settings.json` in `operation_log_host::start` (`settings::load_operation_log_enabled`, absent ⇒ on) and the
frontend pushes every change through `set_operation_log_enabled` (`OperationLog::set_recording`).

- **The gate sits in the handle, not in a journal.** `OperationLog::journal_open` reads the switch; an op opened while
  off gets an empty `OpJournal`, so every later record / note / finalize through it returns early. The journal stays
  installed, so production and the test journals see one gate, and nothing about the writer or `WriterJournal` changes.
- **Decision/Why: decided once, at open, held to finalize.** An op that opened while on journals every item even if the
  switch flips mid-way; one that opened while off journals nothing even if it flips back on. Gating each record call
  instead would leave a header with only some of its rows, and the completeness check can't catch that: it compares rows
  written against rows ISSUED, and a gated row was never issued. The op would read `rollbackable` while its reversal put
  back only part of what happened. Pinned by `recording/tests.rs`.
- **An edit's entry is the exception**: it's never open, so each save reads the switch, and one that's there is still
  refreshed (§ "An edit is one entry per session").
- **What keeps working while off**: the writer, retention (it prunes on its own timer through the writer), every read,
  and rollback of operations already in the log. Rollback opens its inverse op through the writer directly, so undoing
  an old entry still records the reversal and moves the original to `rolled_back`; that's the history's own state
  machine, not a new recording.
- **Undo for an unrecorded op is refused, never wrong**: `rollback_operation` finds no row ⇒ `UnknownOperation`. The
  surfaces that offer Undo right after an op (the trash toast and Edit > Undo move to trash, Undo rename, Ask Cmdr's
  rename undo) don't offer it while recording is off (`apps/desktop/src/lib/operation-log/recording.ts`), and the
  history dialog says recording is off.
- **The record path stays cheap while on**: an operation's `OpJournal` already holds its journal, so a record call reads
  no switch and takes no lock of the handle's.

### The bypass boundary

- **`run_instant` ops (rename / mkdir / mkfile)** don't flow through the sink; capture hooks the managed functions
  directly as single-item ops.
- **`paste_clipboard`** (paste-as-file) now runs INSIDE `manager::run_instant` with a `CreateFile` descriptor, so it
  journals a one-item `CreateFile` op for free (the write loop is unchanged, just bracketed by the managed op).
- **The single `move_to_trash_sync` in `rename.rs`** goes through `trash::trash_single_journaled`, journaling a one-item
  trash op that mirrors the batch path (in-trash dest + drive-index search leaves).
- **Volume (SMB / MTP) copy/move/delete + volume `run_instant`** journal through the same seam, but under the REAL
  volume id (not `"root"`). They spawn through their own `volume/copy.rs` / `volume/move.rs` / delete-walker deferreds,
  so each deferred brackets the op with `journal::open_volume_op` / `finalize_op` and the per-item record points call
  the `record_volume_*` siblings of the local helpers. The record points inside the shared `copy_volumes_with_progress`
  / `move_volumes_with_progress` bodies read the `(source_volume_id, dest_volume_id)` off
  `WriteOperationState::journal_volumes` (the deferred sets it) rather than taking new params — those bodies have ~80
  test call sites, and this mirrors how `op_id` already reaches them. `run_instant` (create/rename) unifies local +
  volume via `open_volume_op` with the id (`"root"` for local), so there's no local/volume branch. See § Volume capture
  below.
- **Native drag-out** is explicitly OUT of scope — the destination is another app, outside Cmdr; there's nothing to roll
  back to.
- **Archive move-OUT** (`route_archive_move_out`, a compound extract-then-archive-rewrite) opens one `archive_edit` row
  (subkind `Edit`, `not_rollbackable`: the rewrite can't be reversed) under the initiator its caller passes, and
  finalizes it at the op's terminal. Its extract phase runs `copy_volumes_with_progress` with no journal target set, so
  it writes no per-item rows. A copy/move INTO an archive journals the same way (via the compress/edit
  `ArchiveProvenance` path), but the plain into-archive-edit convenience wrapper (`route_archive_copy_into`) defaults
  its `initiator` to `user` — a minor provenance gap on a rare, already-`not_rollbackable` path.

### Volume capture — carrying the real volume id + honest overwrite

The real volume id is the thing the volume paths need that the local paths don't (overwrite detection is every transfer
path's job, local included — see § "Why a directory merge isn't reversible"):

- **The real volume id, threaded via op state.** `journal.rs` gained `open_volume_op` + `record_volume_leaf` /
  `record_volume_transfer_source` / `record_created_dirs_on` / `record_search_leaf` — the volume-aware siblings of the
  `_local_` helpers, taking explicit source/dest volume ids. The deferreds call `open`/`finalize` directly (they have
  the ids); the per-leaf points inside the shared `*_with_progress` bodies read `WriteOperationState::journal_volumes`
  (`Some((src, dst))`, set by the deferred; `None` in tests / the both-local shortcut ⇒ no journaling). Honesty
  invariant, TDD-guarded: a volume op's rows carry the real id, never `"root"` (a wrong id silently corrupts history —
  `volume_copy_journals_under_the_real_volume_ids_not_root`, `cross_volume_move_journals_per_leaf_move_rows`).
- **How the volume paths surface overwrite.** A copy/move that overwrote isn't rollbackable (deleting the copies can't
  restore the overwritten original). The top-level file→file safe-replace is known at the call site; deep-merge child
  overwrites are counted in `CreatedPaths::overwrote_files` (copy/cross-volume-move) or a `RenameMergeCtx::overwrote`
  flag (same-volume move), and the same-volume resolver records a top-level file overwrite in a shared
  `overwritten_sources` set (it runs in a separate driver callback from the record point). The recorded row's
  `overwrote` bit is the OR of these; `compute_eligibility` reads it op-wide. Per-inner-file granularity isn't tracked
  (op-wide eligibility is all that's consumed). The local paths carry the same bit on their own rows
  (`transfer/move_op/same_fs.rs`'s `item_overwrote`, `copy_single_item`'s `onto`, which counts a Keep both's held name
  as one).

**Per-source at completion, AND at interruption.** The volume drivers journal one top-level source's leaves when that
source finishes. A directory source stopped mid-stream used to journal nothing, leaving every child it had already
copied on disk and nowhere in the ledger — so a reversal from history couldn't touch them. Both drivers now journal from
their failure arms too (`copy_serial.rs`'s `Err` arm, `copy_concurrent_settle.rs`'s `record_failure`), off the same
`CreatedPaths` they already thread out for the in-flight rollback. The invariant to hold: **every destination file that
survives the operation has a row.** The partial the driver was mid-write on is not one of them — both terminal paths
remove it, so journaling it would name a file that isn't there.

Granularity mirrors local (§ "Per-kind record points and granularity"): cross-volume copy + cross-volume move + volume
delete are per-leaf; a same-volume move is a same-FS-style move (top-level `rollback_unit` row + drive-index
`search_only` leaves, which downgrade to `index_absent` on a volume with no index — verified by the gate in
`enumerate_subtree_for_search`).

### Why a directory merge isn't reversible

A move whose source folder collides with a folder at the destination MERGES, child by child, and journals ONE
`rollback_unit` row whose destination is that pre-existing folder. That folder also holds files this operation never
touched, so reversing the row (a rename-back of the whole folder) would carry them to the source and leave nothing at
the destination. Both merging paths therefore call `journal::note_not_rollbackable(DirectoryMerge)` at the merge branch:
`transfer/move_op/` (same-FS and the cross-FS phase-3 merge) and `transfer/volume/move_same.rs` (same-volume
rename-merge). **A merge that stops partway notes it too**, on its way out: its one row is only written at the end, so
the children that moved have none, and without the note an undo does nothing and says it went well. One that stops
before it moved anything notes nothing.

**The disqualifying condition is "merged", NOT "overwrote something".** A merge that overwrites nothing has the same
single row and the same failure: pre-existing `B/A` holding a dest-only `x`, source `A/` holding only `y`, the merge
moves `y` in, the emptied source is removed, and the reversal takes `x` away. Flagging only merges whose children
replaced a dest file leaves that live. Pinned by a pair of tests per path (`move_op/move_journal_tests.rs`,
`volume/rename_merge_tests.rs`), one shape each.

**Decision/Why**: the honest flag over per-child rows, for now. Per-child rows (one row per child the merge actually
moved) are the better end state — they'd let the reversal put back exactly what moved and nothing else, and "we merged
into your folder so we can't undo it" is a poor answer for a common operation. They cost a real redesign of the merge
record point on three paths; the flag is honest today. Revisit when merge-undo is worth that.

### A staged write records where the file will LIVE

A cross-FS move copies into `.cmdr-staging-<op_id>/` and renames the tree into place in phase 3, so the paths
`copy_single_item` writes are gone moments later. Journaling them would leave name search pointing into a directory that
no longer exists, and a reversal would read every item as already gone and count a phantom success. So the caller hands
`copy_single_item` a `JournalDestUnder { write_root, final_root }` and the record points rebase
(`transfer/copy/single_item.rs`). Rows land exactly when they always did — only WHAT path they carry changed. A plain
copy passes `None`: it writes where it records.

The rebase is the conflict-free answer, and phase 3 can still resolve a conflict at the real destination after phase 2
journaled. So **any phase-3 conflict resolution marks the operation not-rollbackable**: `Overwrote` when it replaced the
destination (phase 2 can't see that overwrite at all, since nothing collides inside a fresh staging directory),
`DirectoryMerge` for a merge, `StagedConflictResolved` for a rename-aside or a Skip. Without that, a row would name a
path holding a STRANGER's file, and since a move's inverse is a restore-move, a size-and-mtime match (plausible for a
duplicate) would carry that stranger's file off to the source.

**A retracted source is rollbackable.** A Skip (or, for an op that requires a rollbackable result, any clash met in
phase 3) discards the staged copy of a source, and a staged move that stops leaves behind whatever never arrived. The
engine then calls `OpJournal::retract_sources` for them, in one batch: the journal takes back every row recorded for
each source and everything under it, so nothing names a destination the move never reached, and the op stays eligible.
The retraction is the writer message `RetractSources` (`src/writer/retract.rs`), one pass over the op's rows however
many sources it names (a canceled selection can leave thousands), queued behind the rows already sent, plus a sweep of
the rows still waiting in the journal. It runs in ONE transaction with its summary change: the rows go, the folders they
left empty lose their `operation_tree_dirs` rows (and their parents' `child_dirs`), so the summary still equals a
from-scratch aggregate. A retracted DIR row can't do that (its folder's `self_seq` can't be unset by a delta), so the
op's summary goes unbuilt and the next open rebuilds it. The issued counts drop by what was taken back, so completeness
never reads a retraction as a dropped row. `retract_sources` answers `None` when the writer couldn't say the rows are
gone, and the caller then notes `StagedConflictResolved`. Otherwise it answers how many rows went per source, and a
caller that staged something for the source treats zero as unconfirmed too (a key that matched nothing leaves the rows).
Any thread may call it: a per-op send-order lock is held across `record_items`' taking a batch and sending it and across
a retraction's sweep and send, so no batch lands after the retraction that should cover it (the flush timer queues what
it takes before a sweep can start). Without a retraction (an op that doesn't require a rollbackable result) those rows
still name the naive final path, so history and name search for such an operation point at a location the file isn't at,
and the not-rollbackable flag keeps that from doing harm.

### Provenance — initiator threads through every write-start command

Every write-start command now carries an optional `initiator` (default `user`): the local commands (provenance
threading) plus the volume commands (`copy_between_volumes`, `move_between_volumes`, `compress_files`) and the
`run_instant` commands (`create`, `rename`). The FE `mcp-listeners.ts` tags MCP-originated write dispatches `ai_client`
(threaded through the typed command bus alongside `onConflict`, mirroring navigation's `source: 'mcp'`). The one gap: an
into-archive-edit via a volume command defaults to `user` (see the bypass boundary above).

### Which agent did it

`initiator` says an outside client started an operation (`ai_client`); `operation_agents` (v11) says which one: one row
per credited operation, with `agent_id`, `agent_label`, `verified`, and the nullable `client_name`. `OperationRow.agent`
carries it on every read, `OperationSearchFilters::agent_id` asks for one agent's operations, and `operations_get` and
`operations_list` say it only of a credited one. The app's half (who the agent is, and `AgentOps`) is
`apps/desktop/src-tauri/src/grants/DETAILS.md` § "Which agent did it".

- **A side table, credited by the host** (Decision/Why): the write engine stays blind to callers. A column on
  `operations` would have to come through every start, as `Initiator` does; here the engine opens the row as ever, and
  the host tells the writer (`OperationLogWriter::attribute_operation`).
- **A credit can come before the row** (Gotcha/Why): a queued operation opens its row only when it RUNS, minutes after
  its start answered, or never. An insert right after the start would find no operation to belong to, and be lost for
  every operation that waited in the queue. So the writer holds such a credit in memory and stores it in the open's own
  transaction (`src/writer/attribution.rs`). `release_attributions` drops what's held for operations that are over, and
  its `done` tells the host the rest is stored. It never waits: a writer too far behind answers `false`, and the host
  asks again later, since it asks from inside the queue's own announcement. Past 16,384 held the oldest goes, with a
  warning.
- **No row, no credit**: with recording off, or for an operation cancelled in the queue, nothing is stored and nothing
  is said.
- **A credit costs its operation nothing, stored or read**: one that can't be stored logs and is dropped, and the row
  opens regardless. When the open's transaction fails with the credit in it, the row opens again by itself: SQLite ends
  the WHOLE transaction on a full disk, so catching the credit's own error isn't enough. One that can't be read logs and
  reads as no agent (`agents::fill`), since a rollback reads its operation through the same function.
- **The first credit stands**, and the credit goes with its operation: `ON DELETE CASCADE`, so no prune path can forget
  it (every connection sets `foreign_keys = ON`).
- **`agent_label` is the name the OS gives the agent; `client_name` is what the agent calls itself**, ❌ never stored or
  shown as its name. `verified` travels with the name because a record outlives the agent's key: an unsigned program's
  name is its file name, which anyone picks, and nothing later could tell that from a proven one (an `agent_id` is a
  hash).
- **No backfill**: an operation from before v11 reads as having no agent, even an `ai_client` one.
- **How the step is proven** (`src/store/agents_tests.rs`): from the version before with rows in it (every row of every
  table compared), a second start, a cut-off with part of the step already in the WAL, and an older build, which refuses
  the file and leaves every byte.

### Row-volume tradeoff

Per-leaf delete/copy rows are the search requirement, so there is **no row cap** on them; the only cap is the
`search_only` leaf enumeration for trash/same-FS-move (search-leaf enumeration, a per-op tunable). Retention (§
"Retention") reclaims the space, not a row cap.

## Rollback — reversing an operation as recheck-then-act inverses

`rollback.rs` is the data-safety-critical engine that undoes a journaled operation. It never runs a bespoke reversal:
each item's inverse is applied through the `Volume` trait (so local and remote reverse uniformly), and the whole inverse
is itself a journaled operation linked back via `rolls_back_op_id`. The write-pipeline glue that spawns it as a
cancelable managed op is `crates/cmdr-operations/src/rollback.rs::dispatch_rollback`.

### Planner here, executor injected

`rollback.rs` **plans**: it pages the journal, verifies each item, decides the inverse act, maps every failure to a
typed skip reason, and keeps the books. It performs nothing. It looks volumes up through an injected `VolumeLookup`
(`rollback/runner.rs`), which the app answers from its volume registry
(`apps/desktop/src-tauri/src/host_wiring/operations/volumes.rs`). Each decided act goes to an injected `RollbackRunner`
(`rollback/runner.rs`), whose production implementation is `cmdr_operations::rollback::ReversalRunner`. An act that
didn't happen comes back as an `ActRefusal`: the volume's raw `VolumeError`, which the planner maps to a skip, or
`Locked`, which `ReversalRunner` answers for a verified LOCAL item whose removal was refused and whose lock it can't
clear (`schg`). Before that answer it clears the item's Locked flag and ACL and retries the delete once, since a copy
keeps both and either makes `unlink` refuse, then opens the folder holding it (a copied folder's Locked,
`deny delete_child`, or `0500` refuses it too) for one more retry and puts the folder's metadata back; it does this in
the runner, ❌ never in the volume, whose delete is also F8's (`crates/cmdr-operations/src/transfer/DETAILS.md` § "What
a reversal does with that identity").

Why the seam is here: the act a cross-volume restore needs is the staged, retrying, stall-detecting per-file transfer,
and that machinery is private to `cmdr-operations`, behind its `transfer::volume` facade — unreachable from this crate,
and it must stay that way (this subsystem holds no file-moving code). Injection buys the reach without the dependency,
the same move the `spawn` hook in `rollback_operation_with_selection` makes. The loop stays here; its end-to-end cells
drive it with the real executor, so they and their rig live beside that executor
(`crates/cmdr-operations/src/rollback/planner_tests/`), and only the pure decision helpers are tested here
(`src/rollback/decision_tests.rs`). Three of them are also PROVEN for every input with Kani (`src/rollback/proofs.rs`,
`pnpm check kani`): `verify_snapshot` matches exactly when every recorded field is present and unchanged (over every
`u64` and `i64`, assuming a field holds its live value cast `as i64`, as every journal writer records it),
`resolve_final_state` never calls a run rolled back with items skipped or unattempted and never loses a partial op, and
`item_action` removes created folders, checks a copy's original, and agrees with `inverse_kind`. Each has failing
mutants on record beside it (`proofs.mutants.json`). The token enums derive `kani::Arbitrary` under `cfg(kani)` only.

The runner carries the loop's three live answers as well as its hands:

- **Stop.** `should_stop()`, not `is_cancelled`. See "What stops a reversal" below.
- **Pause.** `wait_while_paused()` parks at the item boundary, **before** the item is verified. Parking between
  "verified unchanged" and "delete" would let a ten-minute-stale verification authorize a destructive act, so the order
  is a data-safety property, not a style choice. The deferred-directory phase polls the stop too (it once polled
  nothing, so a click during a long sweep kept removing folders).
- **Progress.** `report_progress()` once per credited item (`rollback.rs::credits_progress`: every file, and every
  folder unit; housekeeping folders aren't counted), with totals read from the journal
  (`store::read_rollback_progress_totals`, one indexed aggregate) or the selection's algebra before the first act, so a
  reversal has no scanning phase and its bar means something from the first frame (§ "Streaming + ordering" has the
  sweep's share). `ReversalRunner` throttles frames to the operation's progress interval and always sends the first one
  and the one that lands on the total; a cross-volume restore also reports its bytes mid-file, off the same callback
  that carries the stop down to the backend.

The inverse operation's **history header** keeps the original operation's user-facing count unit rather than counting
every row the rollback engine walks. It plans against the original's completed count, falling back to its planned count
for instant and directory-only operations that have no file-progress count, then bounds that number by the rollback
units actually reached. File outcomes consume the file slots first; directory outcomes consume only the remaining slots.
Therefore a copied folder containing three files and its successful reversal both say three items, while an empty-folder
copy still says one. A successfully removed housekeeping directory also cannot disguise a skipped file as another
completed header item. The directory rows remain first-class journal and rollback units; only the summary count uses the
original operation's vocabulary.

An item that fails while a stop is pending is NOT recorded as a skip: nothing was left behind for a reason the skip
column exists to explain, and an unrecorded item is one an idempotent retry simply re-attempts.

### What stops a reversal

`IntentCell::is_cancelled` (`crates/cmdr-operations/src/operation_intent.rs`) answers "the intent isn't `Running`", and
`RollingBack` is one of the values it calls cancelled. That's right for a forward transfer. It is wrong for a reversal
running under an operation that is itself rolling back, where the same value is the instruction to reverse: a reversal
inheriting that reading would bail on its first item, return instantly from its pause gate, and report a clean stop
having reversed nothing.

So a reversal names its reading — `StopMeans::IntentLeavesRunning` or `IntentReachesStopped`
(`crates/cmdr-operations/src/operation_intent.rs`), which `PauseGate::wait_while_paused_until` also takes. Today's
journal-driven rollback is dispatched as its OWN managed operation, opened `Running`, so its runner (`ReversalRunner`)
always uses the first. A cancelled transfer's own wind-down (`transfer/copy/rollback.rs`, `transfer/volume/cleanup.rs`)
runs under a `RollingBack` operation and takes a `WindDown` (`crates/cmdr-operations/src/state/wind_down.rs`), which
reads the second and hands out no intent, so `is_cancelled` is out of its reach.

**Known boundary**: the mid-file layer inside `stream_pipe_file` (retry classification, the between-chunks park) still
reads the transfer's meaning off `state.intent` directly. That's correct for every reversal dispatched today, and it's
what running a reversal under the original operation's own wind-down would have to thread through.

### The two data-safety guards

Every item passes two independent guards before anything is touched; failing either SKIPS the item (never operates on
it), feeding a `partially_rolled_back` result.

**Both guards, and this vocabulary, are shared with the IN-FLIGHT reversals** a cancel runs over a transfer's own ledger
(`crates/cmdr-operations/src/reversal.rs`, and `transfer/DETAILS.md` § "What a reversal does with that identity").
`verify_snapshot`, `SnapshotVerdict`, `SkipReason`, and `SkipTally` have one definition each: a user shouldn't meet two
answers to "did this file change". The in-flight side reports its verdicts on the `write-cancelled` event rather than
storing them (it hands them to the journal beside that, § "A rollback that was part of a cancel"), and adds a local-only
node-id check of its own (`dev+ino`, good for the minutes a transfer runs). This path's node check is the row's recorded
`NodeIdentity` (§ "A landed item must still be the node that landed"). ❌ Don't fork any of them.

1. **Snapshot recheck** (`verify_snapshot`). The item must still match the size/mtime the journal recorded. Every
   recorded field must have a present, equal live value; a recorded field whose live counterpart is absent (an MTP/SMB
   mtime the backend can't prove) is **Unverifiable** — a skip, not a guess. Nothing recorded ⇒ Unverifiable too. A
   recorded field that differs ⇒ **Drift** — skip. This is why a leaf that recorded only `size` (a volume leaf whose
   landed mtime wasn't read back) still verifies on size, while an item whose only field (mtime) is absent live is
   skipped. Directories aren't cheaply verifiable, so a dir's recheck is existence-only, plus the node check when the
   row recorded one (a trash, a same-filesystem move).
2. **Pinned non-destructive restore.** A restore-move (move/trash/rename undo) NEVER overwrites: if the restore target
   is occupied by a DIFFERENT entry it skips (`RestoreTargetOccupied`). The one exception is a **self-collision**
   (`src/rollback/self_collision.rs`): restoring `dog.JPG` → `dog.jpg` on a case-insensitive volume sees the target
   "exist" because it IS the same entry, and the restore renames with `force`. It's decided by identity, **never by
   folding names**: the log can't know a volume's case or normalization rules, and on a case-sensitive one (SFTP to
   Linux, S3, Samba with `case sensitive = yes`, case-sensitive APFS) a folded match renamed over a DIFFERENT file that
   had landed at the old spelling since (#511). In order:
   - **Another volume ⇒ never self** (the `same_volume` gate: a cross-volume restore to the same relative path is a
     genuinely different file).
   - **Paths differing by more than case or normalization ⇒ never self**, even on one inode (a hard link under another
     name is still a name we'd replace).
   - **Both node ids known ⇒ they decide.** `FileEntry::inode` is set only by `LocalPosixVolume`, and only for a file
     with more than one link (`cmdr-local/src/reading.rs`), so this is the rare path. Widening it to every entry was
     ruled out: the hard-link dedup walkers (`cmdr-operations`' `scan.rs`, `scan_walker.rs`, `delete/volume_walker.rs`,
     `scan_preview/volume.rs`) key a seen-set on the bare inode with no device, so every file would join that set
     (memory on a 1M-file scan), and same-numbered inodes on two devices under one walked tree would dedupe as one file.
   - **Spelled identically ⇒ self** (the very path the entry sits at).
   - **Otherwise the listings decide** (`listing_confirms_twin`): for each name whose spelling differs, list its parent
     (the landed path's app-path ancestor, so a remote root stays `sftp://nas/` and a remote name holding `\` stays one
     name on Windows; two different roots never twin) and compare EXACT names. Only the landed spelling listed and the
     target spelling absent ⇒ the volume folded the target onto the landed entry ⇒ self. Both listed ⇒ two entries ⇒
     `RestoreTargetOccupied`. Neither, only the target, or a failed listing ⇒ unproven ⇒ occupied too. The same rule
     covers NFC/NFD-only differences and a move between case-twin folders. It costs one listing per differing component,
     and only when the target is already occupied.

   Pinned by `rollback/decision_tests.rs` and `crates/cmdr-operations/src/rollback/planner_tests/case_twin_tests.rs`:
   three case-sensitive `InMemoryVolume` cells that must skip and keep the occupant's bytes, and a macOS cell on the
   real (case-insensitive) temp dir that must restore a case-only file and folder rename.

### An item something else holds

Another app has the file open, a server is still closing it, a scanner is reading it: the volume answers "in use"
(`VolumeError::is_in_use`: `FileInUse`, `DeletePending`, or a code whose `OsErrorClass::is_in_use`, `EBUSY` and Windows'
sharing and lock violations). Most holders let go within a second, so the undo tries again before it reports
`SkipReason::InUse` (`src/rollback/in_use.rs`):

- **On the spot**, up to three more times, after 50, 150, and 300 ms.
- **Once more at the end** of the file rows, after a one-second wait and before the folder sweep, so a file that goes
  then doesn't leave its folder behind. Held-back items stay in memory, 10,000 at most; past that an item is reported
  right away.

❗ **A retry is the whole item again, through `reverse_item`**: identity, snapshot, original, restore target, and only
then the act. Whoever held the file may have saved over it, and ❌ a loop around the bare act would delete that. Two
things a rerun alone doesn't catch, so every retry handles them:

- **Nothing seen before the wait counts after it.** `OriginalChecks` carries the ways `LinksSinceCopy` found clear (§ "A
  link made since the copy"), and each retry forgets them first. Five seconds of memory outlives any wait here: a copy
  whose folder was swapped for a link to its original between two tries was deleted, and the original with it.
- **The file has to look the way the last try saw it** (`last_try.rs`: size, date, and node). A row with no landed date
  verifies on size alone, and a save during the wait can keep the size.

A pause parks before each try, and a stop ends the waiting within 25 ms.

**The waiting is bounded over the run**: the tries on the spot share three seconds per phase (files, folders, and a
rotation's way back), so thousands of held files cost one extra call each, never half a second each. A wait ends by the
clock, ❌ never by adding up naps: macOS stretches a background process's 25 ms nap to about 160 ms (measured
2026-12-23, macOS 27.0, `agents` account), which made every wait six times as long.

**A wait that lasts says what for** (`src/rollback/wait_notice.rs`). Once a run has waited half a second in all, the
runner hears which item it waits for (`RollbackRunner::report_waiting`), and hears `None` each time a wait ends. ❌
Never later: the try after it can take long on a slow server, and a pause parks there, and neither waits for the item.
The window bridges the short gaps between waits. The in-flight reversals tell their operation the same way, and both end
up as the wait reason `InUse` (`crates/cmdr-operations/DETAILS.md` § "Naming a wait").

- **Counted over the run, by the waits as planned.** One item's three waits are exactly the half second, so a count per
  item would speak only at the very end. A late wakeup counts for nothing, so a short hold stays silent on a busy
  machine too.
- **A name the person knows.** An item on a rotation's private name goes by the one it's about to get back
  (`target.rs::known_name`).
- **One name, or a count.** The first item told of is named. From the second on, the line counts what's in use, and it
  never goes back to a name in that run, or a folder of busy files would flick through their names.

Not every item gets every try (`Retries::of`):

- **Renames and attributes changes only on the spot**: their neighbours' undo depends on the order (a name another
  rename frees, access a folder gives back).
- **Folders only on the spot**: they already go last, deepest first.
- **A compress's archive only at the end**: each try checks every original it packed, which can take minutes.

A restore to another volume copies the file home and then deletes it here. When that delete meets the holder, the next
try finds the file home already and only has the delete left: § "A move back that's half done".

On a stop, what was held back is recorded as `InUse` (it was), and the item the stop interrupted as nothing. The
in-flight reversals use the same waits: `crates/cmdr-operations/src/transfer/DETAILS.md` § "What a reversal does with
that identity".

### A rotation comes back whole, or stays

A batch rename swaps two names (or turns a longer cycle, or changes only a name's case) through a private name,
`.cmdr-bulk-rename-…`, and journals each hop. The undo runs the hops backwards, so its first one puts an item back on
the private name and its last one takes it off again. When an item in between can't go back (edited since, held by
another app), the last hop finds its place taken. Without a guard the item stays on the private name, hidden: after a
swap of two files, editing one and pressing undo made the other disappear from the pane.

So `src/rollback/rotation.rs` holds a rotation together for as long as its first item is on the private name, which it
opens with and ends at the row that went onto that name (`last_seq`):

- **It's home**: every row is booked as it went. The first item took two hops, so its second is booked uncounted
  (`record_uncounted`): a report counts items.
- **It isn't**: every hop already undone is done again the other way round, newest first, through the same checks as any
  undo (`go_forward_again` reverses the flipped row). Each item is back under the name it had before the undo, and
  booked once, with a reason. The refused last hop is ❌ not booked: its row still waits, so "Roll back the rest" has
  the whole rotation again.
- **The undo stops, or a selection leaves the last hop out**: the same way back, and after a stop nothing is booked for
  the items that went there and back.
- **Its first item never went onto the private name** (it was the one held, or it's gone): nobody is hidden, so there's
  no rotation to hold together. The rows between are undone like a chain's, so with one item of a swap deleted, the
  other goes home. The last hop is left alone (`has_nothing_to_bring_home`), as it is when a selection takes it without
  the first: tried, it would find another item at its old name and be booked as already gone.

What keeps the item from staying hidden on the way:

- **The way back has its own waits** (`WaitPhase::WayBack`), and ❌ neither a stop nor a pause cuts them short. They're
  bounded, and an undo that used its allowance up on held files still gets them.
- **A pause doesn't park the run while an item is on the private name** (`holds_one_away`, `InUseWaits::set_parks`): it
  parks after the rotation.
- **A quit in the middle** is finished by the next undo, which reads off the rows where each item is. A hop that went
  back is written down at once as `skipped` with `AlreadyGone`: it's back, and it still waits. Right before the last hop
  they all turn `rolled_back`, and right before one goes forward again, `done`.

One case is left: the item in the middle can't go home, and then something holds the first one, or takes its name, for
longer than the way back waits (about half a second). It stays on the private name, and the report names it there. The
write engine's leftover sweep gives it a name as soon as it can (next section), and "Roll back the rest" brings it home.

Before the first item steps onto the private name, the planner asks its runner to write down where it belongs
(`RollbackRunner::about_to_hide`). A runner that can't answers `false`, and the item stays where it is, reported as
`Failed`.

**Version 0.65 and older undid a rotation hop by hop** and booked each hop on its own. That could leave an item on the
private name with its first row `rolled_back`, or call the last hop done because another item was at its old name.
`rejoin_halves` makes both ends wait again before a resumed undo starts, so it treats them as one rotation.

Pinned by `crates/cmdr-operations/src/rollback/planner_tests/rename_states_tests.rs`: every state of the items of a
swap, a three-way cycle, a chain, and a case change, with a quit or a stop at every rename, an item deleted before the
next undo, any choice of rows after a quit, and what 0.65 left. Set its `THOROUGH` for a change in here.
`crates/cmdr-operations/src/rename/batch_order_tests/stuck_undo_tests.rs` runs a few through the whole engine.

### An item that was stuck under a private name

A crash, or a drive that went, can leave a rotation's first item on the private name, in the rename or in its undo. The
write engine's leftover sweep gives it a name again (`crates/cmdr-operations/DETAILS.md` § "An item parked under a
private name"), often before this log is open and long after the operation ended.
`OperationLog::note_back_from_private_name` makes the rename's rows say where it is (`src/writer/private_names.rs`),
found by the private name, whose random part makes it one of a kind:

- **No row leads off that name**: the rename was cut off. The missing hop joins as the last row, so an undo has the
  whole rotation. Where the steps before it are lost too, the item's old name turns out taken, and the undo says so.
- **One does, and the item is home**: an undo was cut off right before its last step. It's home because its old name was
  free, so everything between had gone back: the rotation's rows are done.
- **One does, and it's anywhere else** (the name it had before the undo, or a ` (recovered)` one): that row leads there
  now and waits again, so the next undo starts from where the item is.
- **No row knows the name**: a crash took them all, as it does in a batch of fewer than 512 steps. The history says it
  has no items, and undoing it moves nothing.

A note that comes before `open` waits in the handle, and `open` writes it down before the log is reachable, so no undo
reads the rows first. The op's tree summary is marked unbuilt, and the next view of it counts afresh. An operation whose
undo is running right now keeps its own books.

Pinned by `crates/cmdr-operations/src/rename/batch_order_tests/cut_off_tests.rs`.

### A name the batch handed on

In `a → b, b → c`, two items had the name `b`. A rename's row records no node, and a folder's no size or date either, so
the recheck can't say which of the two is there now. The batch's own rows can:

- **An item found at neither end is gone**, even when its old name is taken by another that couldn't go back:
  `Vanished`, ❌ not `AlreadyGone` (`src/rollback/names.rs`, which remembers whose items stayed in this run).
- **The next undo never takes the wrong item home** (`names::is_given_back`). When an earlier one gave a name back to
  the item that had it first (`store::name_given_back`), what's there isn't the later row's item, so that row only asks
  whether its item is home already or gone (`inverse::moved_on`). A quit can come before that item's row says it's back;
  then an earlier `Vanished` on the later row and nothing left at the first one's new name say so.
- **A file goes by its own size and date first**: it counts as the first one's only if it looks like it. Version 0.65
  called an item back that was gone when another one was at its old name.

❗ So a rename's undo writes each row down before the next hop, ❌ never a page at a time: with a folder of a chain
deleted, a quit would leave nothing to say so, and the next undo would give its old name to its neighbor.

Names match folded, the way the batch's plan matched them.

### A move back that's half done

Undoing a move between two volumes, or on a store that renames by copying (S3, `renames_can_copy`), copies the file home
and then deletes the moved copy. When that delete is refused (another app holds the copy, or the server doesn't allow
it), the file is in both places. The next undo then finds something at the old name, and "the name is taken" would leave
the copy there for good. So `src/rollback/came_home.rs` finishes it. ❗ **It's the one place an undo deletes a file
because of what stands somewhere else**, and it does that only on a record's word:

- **The runner answers `ActRefusal::MovedCopyStays`** with both files' looks (`HalfMoved`: size, date, node), read after
  the copy landed, and the planner stores them on the row (`operation_items.came_home`, `src/store/came_home.rs`) with
  the time. The skip is `MovedCopyInUse`, which gets the retries above, or `MovedCopyStays` for any other refusal.
- **A moved copy saved over while its bytes were on their way home** isn't deleted in the first place: the save isn't in
  what came home. `move_file_across_volumes` looks at it before the read and again right before the delete, and unless
  that's provably the same file (`FileLook::is_still`, each look through `Volume::fresh_metadata`), it's `BothKept`
  (`HalfMoved::refused` is `None`). So a look that failed keeps both, and so does a file without a size or a date: from
  a server that reports no dates, no undo of a move removes the moved copy. A link is known by where it leads instead.
- **Nor is one whose bytes aren't proven to be on the drive at home.** The home volume's barrier
  (`Volume::flush_writes`) runs after the copy landed and before those last looks. Refused, it's `BothKept` too, and
  `HalfMoved::landed` stays blank, so no later undo deletes the moved copy either: comparing the bytes would read them
  from the computer's memory, which has them whatever the drive did. Two cases beside it: a drive that has no flush to
  offer (`NotSupported`, `durable::SYNC_UNSUPPORTED`) doesn't count as a refusal, since no later try would ever hear
  better; and after an `Ok` what landed must still be there to see, since the kernel can take writes moments before a
  cable leaves. The local barrier covers a link that came home through its folder's entry (`DeviceBarriers::owe_dir`).
  Many files share one flush (§ below).
- **The record is written down at once** (`bookkeeping::write_down_now`), ❌ not with the page: a big undo that a crash
  cuts off has to know its own file at home again. After a shared flush that's before the first removal.
- **The next try deletes the moved copy only when both files are still exactly those** (`FileLook::is_still`: a size AND
  a date on both, plus the node where the volume has one), no link made since joins the two places (`LinksSinceCopy`),
  they aren't one node, **and they hold the same bytes** (`RollbackRunner::holds_the_same`, `cmdr-fs`'
  `content_compare`), after which the looks and links are checked once more. The moved copy also passes the row's own
  snapshot check first, as on any undo.
- **The tags count too**: two files of the same bytes on this computer's disks that wear different attributes both stay.
- **So does another program's data beside the file** (Windows' alternate data streams): a moved copy that holds a stream
  the file at home lacks stays, as `MovedCopyHoldsMore`. Asked before the first delete (`HalfMoved::holds_more`) and
  again by every later try (`RollbackRunner::holds_more`), since two files of the same bytes say nothing of it. ❗ A
  stream that can't be read is one that's lacking. ❗ The question opens both files, so the last look comes after it,
  and before its answer: the history then says to delete the moved copy, which has to hold nothing else. macOS and Linux
  ask nothing.
- **Any doubt keeps both files** and says which it is: `HomeChanged` or `MovedCopyChanged` where one provably changed,
  `BothKept` for anything that can't be told: other bytes behind the same look, a link that may join the two, a volume
  that couldn't answer, a file without a date. A moved copy that something holds so that nobody may read it (Windows) is
  still in use, `MovedCopyInUse`.
- **A row without a record** (written before v10, a damaged one, or the app quit between the delete and the record) is
  an occupied restore target, as ever: `RestoreTargetOccupied`, nothing deleted.

**A link that came home** has a record of its own look (`FileLook::at_link`), and no bytes. The next try removes the
moved one only while both are the very links the record names, each by its node, and both lead to the same place, so
what stays says all that goes (`still_the_two_links`). Where a volume names no node, both stay.

**Decision/Why: any link counts where a file has no node.** A path that leads to the other file makes the two look alike
and hold the same bytes, since they're one. Where the volume names a node, that can't pass. A server mostly doesn't, and
there the date of a link is a weak word: one moved into place keeps its old date, and the server's clock isn't this
computer's. So a link at such a file's place or on the way to it, however old, keeps both (`none_leads_to`), at the cost
of an undo behind a server's link that never finishes by itself.

**Decision/Why: the bytes, and not the looks alone.** A look can lie on both sides. A tag editor saves in place at the
same size and puts the date back, so size, date, and node all hold while the only copy of the edit is the one about to
go. And a store that dates a file by itself, in whole seconds, can't show a second save within that second: a WebDAV
server without `X-OC-Mtime` (Apache's `mod_dav`), a phone or an SFTP server that doesn't take the date it's handed. ❌
Not S3, where every copy Cmdr makes carries its original's date. Keeping both there instead would leave exactly those
moves unfinished for good, which is what the record is for. It costs one read of both files, which only a refused delete
pays.

**A retry on the spot reads only files up to 16 MB** (`READ_ON_THE_SPOT`), and goes by the looks for a bigger one: it
comes at most half a second after the copy home, and up to three times. That half second is the residual, the one every
move between two drives has between its copy and its delete.

Pinned by `planner_tests/came_home_tests.rs` (held once then done, either file edited, replaced, or undated, other bytes
behind the same look, a copy nobody can check, a refused barrier, a crash or an app restart between, a row without the
record, S3, and a refused right) and the migration tests in `src/store/`.

### A move that left both files

A move to another disk that stops while it removes its originals (a cancel, a failed flush, a drive that left) leaves
some files in both places. Nothing is lost, and the original never went, so undoing it takes the COPY and keeps the
original (David, 2026-12-26, #2547). It's the same act as above, on the same record:

- **The move writes the record** (`OperationJournal::record_original_left`, `src/writer/originals_left.rs`): each
  original still standing, as the move saw it right before it read it, on the row it's the source of. The copy's side is
  the row's own size, date, and node. ❌ Never a look taken when the move stops: that would vouch for a save made since.
- **An undo then finishes through `came_home.rs`**, so the copy goes only while the original is still the very file the
  move read (node, size, and date), the copy is still what the row says, both hold the same bytes and tags, and no link
  joins them, all looked at again right before the act.
- **A copy on a disk whose node numbers don't last (FAT) has none on its row**, so there the size, the date, and the
  bytes say it, with no link on the way.
- **No record keeps both** (`RestoreTargetOccupied`): an app that quit before the move ended, or a move from before
  this. An original that's gone by then is brought back from its copy, as ever.
- **The local engine's moves.** A move through volumes writes no row for a file still in both places
  (`volume/held_sweeps.rs::journal_what_went`), so its undo leaves both, with one exception:
- **An original left for want of a date has its row and its record**, without a date in it. An undo can't vouch for such
  a file, so it keeps both. `operations.originals_kept` counts them: that many of the move's items are copied, not
  moved. The delete a person may ask for afterwards takes each one that went off the count
  (`OpJournal::note_originals_gone`), and an undo then brings the file home from its copy. Which files:
  `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Originals without a date".

Pinned by `crates/cmdr-operations/src/transfer/move_op/move_left_in_both_tests.rs`, a cell for each case where both
stay, and the generated sequence that found it (`fuzzing/local/seeds_tests.rs`).

### Many files share one flush

A flush costs as much for a hundred small files as for one, and it was most of what such an undo cost. So a file that
came home lets its moved copy wait (`ActRefusal::MovedCopyWaits`), and `src/rollback/home_group.rs` settles a whole
group: **one flush, then every row's record, then the moved copies one by one**, each after its own look at both files
(`InverseAct::RemoveWaitingCopy`). The forward move does the same (`transfer/volume/held_sweeps.rs`).

**A group is at most 200 files, 32 MB, or one second**, whichever comes first, and ends with its journal page. 200
because the flush is down to 0.05 ms a file by then, and because every file in it is at both places if Cmdr stops before
the flush. A file over 32 MB has its own, and the ones before it don't wait for its bytes.

The rules, each pinned by `cmdr-operations`' `planner_tests/shared_flush_tests.rs` (and its `home_side_tests.rs`):

- ❗ **No moved copy goes before a flush that began after its file was home succeeded.** A refused one keeps both of
  every file it was for (`BothKept`), and their rows say nothing of what's at home, so no later undo removes a moved
  copy. The groups after it have flushes of their own.
- ❗ **Nothing else flushes that drive while a group waits.** A drive tells of a write it lost once, to whichever flush
  asks next (`cmdr_fs::durable::DeviceBarriers`), and the group's own would then hear that all is well. So in a move's
  undo every file that is copied to a disk joins the group.
- ❗ **A file whose bytes the drive refused keeps both, whatever the flush says** (`HalfMoved::unsynced`, from
  `StreamWritten::is_unsynced`). Another operation on that drive can't be kept from flushing it in between, and then
  that one hears of the lost write. A drive that offers no sync is no refusal. The same goes for a file of which fewer
  bytes came home than its look said (`land_file`).
- ❗ **The flush speaks for what landed, so what's at home has to be that still** (`HalfMoved::arrived`, compared after
  the flush and again right before each removal). Someone may have saved over it, or put something else there: a group
  can wait as long as a pause lasts. Then the moved copy may be the only one there is, so both stay, and the row says
  nothing of what's at home.
- **The volume a file landed through does the flush**, ❌ not whichever has its id by then: a drive that was connected
  again knows nothing of what the old connection wrote.
- ❗ **What came home between two of this computer's drives is owed to the undo's own barriers too**
  (`flush_landed_natively`): the local engine's copy step lands it, which no volume hears of. They cover every drive at
  once and say a refusal once, so a refusal counts for every home of the group (`ReversalRunner::landing_refused`).
- **The bar counts a file once it's home**, so it moves between two flushes. One put off to the end leaves the bar
  again.
- **A stop finishes the group**: those files are home, and the flush and the deletes are short next to what copied them.
  The undo ends there. A pause finishes it too before it parks, but one that lands inside a file's bytes parks inside
  that file, and the group waits with it.
- **Names that depend on each other** (`a → b, b → c`): a group with a waiting copy on or above an item's old name is
  settled before that item, and one whose copies sit in a folder that has to go early, too (`batch_order_tests.rs`). A
  spelling or a link that hides this reads as `RestoreTargetOccupied`, so that answer gets one more try after a settle.

**When Cmdr stops in the middle of a group**:

| It stops         | What's there                            | What the next undo does                                           |
| ---------------- | --------------------------------------- | ----------------------------------------------------------------- |
| before the flush | The group's files at both places        | Leaves them so: `RestoreTargetOccupied`. Nothing vouches for them |
| after the flush  | Some at both places, each with a record | Removes the rest, by the record and equal bytes                   |

**Three cases keep one flush per file, or none**: a home that isn't a local disk (a server's or a phone's write is kept
once it answered, and its `flush_writes` does nothing, so waiting would only leave more behind), the last tries of what
was in use, and every kind but a move (a rename's rows go one by one).

**Measured** with `move_back_cost_tests.rs`, 10,000 files of 4 KB, debug build, in a Linux container, 2026-12-25. Linux
syncs each file as it's written, so its own flush is cheap, and the last row waits another 10 ms per flush, which is
what a barrier cost on an M1's internal SSD (11.1 ms a file with one flush each and 1.3 ms with none, before files
shared one). Not yet measured on a spinning disk or a real USB stick.

| The home's flush       | One per file | Shared (59 flushes) |
| ---------------------- | ------------ | ------------------- |
| Does nothing           | 32.6 s       | 35.2 s              |
| The disk's own         | 39.6 s       | 37.1 s              |
| The same, 10 ms slower | 164.2 s      | 32.6 s              |

The rows differ by a few seconds from run to run, so what's left of the flush is below that.

On an M3 Mac's internal SSD, shared, the same 10,000 files take 12.9 s with the disk's own flush and 12.8 s with none.
500 files onto a FAT32 and an exFAT disk image there (`TMPDIR` set to it) take 3.9 s and 2.4 s and all leave: a file's
look reads the same right after it landed and after the shared flush, on both.

### What counts as already gone

An item a volume answers `NotFound` about (or `exists` false) is `SkipReason::AlreadyGone`, which counts as reversed:
the end state the undo wanted already holds. That's only true for a path the volume still serves. `SftpVolume` and
`WebdavVolume` refuse a path above their root as `NotFound` too, and a remote place's root can be narrowed after the
operation ran (`crates/cmdr-network/DETAILS.md` § "Editing a connected place"). Reading that refusal as "gone" reported
a clean undo that left every copied file on the server (seen on a real NAS, 2026-09-11).

So `missing_item` checks every side an item touches (both ends of a restore) against `volume.root()`, by whole names
(the app path's `starts_with`), and a path outside one is `SkipReason::Failed`: the op lands `partially_rolled_back`. A
recorded path holding a `..` sits under no root, so it's `Failed` too: `Path::starts_with` read `/Volumes/x/../y` as
under `/Volumes/x`, which it isn't (`rollback/target.rs`' test). A path inside the root keeps the idempotent no-op. It
fails safe in the one other shape that reaches it, a local share whose active mount root moved to a second mount: a path
under the old mount reads as outside, and the item is reported unreversed rather than counted. Pinned by
`planner_tests/root_reach_tests.rs`, where `RootFenced` (`planner_tests/test_support.rs`) stands in for the refusing
volume, since `InMemoryVolume` serves any path it holds.

**A restore-move whose item is gone asks the OTHER side before calling it done** (`restore_move`). Back at its original
path (an earlier undo, Finder's Put Back) is the end state the undo wanted: `AlreadyGone`, credited. Absent from BOTH
sides (the trash was emptied, or the file was deleted since) is `SkipReason::Vanished`, a real skip, under the same
root-reach rule (`vanished_item` wraps `missing_item`). Crediting it, as this once did, made Edit > Undo move to trash
toast "Put back 3 files." over an emptied trash. Pinned by `trash_rollback_skips_when_trash_was_emptied` and
`trash_rollback_credits_an_item_already_put_back`.

### A copy's original must still be there

Undoing a copy deletes the copy permanently (`Volume::delete`, never the Trash), and "the copy is redundant" only holds
while the original exists. Copy photos off a card, delete them there, then roll the copy back: the undo removed the only
copy left (#518). So a copied file's inverse is `RemoveCopyIfOriginalStays`: after the copy verifies against its
snapshot, `original_stays` stats `unit.source_path` on `unit.source_volume_id` and removes the copy only when the
original is there, a file, at the recorded size and date.

- **❗ Both ends, and an archive the original sits in, are asked through `Volume::fresh_metadata`**, ❌ never
  `get_metadata`, which a phone answers from a listing up to five seconds old: a copy saved on the phone a moment ago
  stays, and so does the copy of an original that just went. A compress's archive is asked the same way. Pinned by
  `crates/cmdr-operations/src/rollback/planner_tests/remembering_phone_tests.rs`.
- **Gone, a directory now, or a different size or date** ⇒ `SkipReason::OriginalGone`: what was copied exists nowhere
  else.
- **Can't tell** ⇒ `UnverifiablePrecondition`: the source volume isn't registered (the op-level gate refuses that before
  any item runs, so this is the planner's own floor), the stat errors for any other reason, the backend reports no size
  or can't report a date the row recorded, or a `NotFound` lands outside the volume's root (a narrowed remote place, §
  "What counts as already gone").
- **The date is the original's OWN, `source_mtime` (v9).** Size alone passed an original saved again at the same size (a
  database, a disk image, a changed digit), and the undo deleted the only bytes from before the edit (#2222). ❌ Never
  read the row's `mtime` for it: a volume copy records the destination's own there (§ "What a volume leaf's snapshot
  carries"), which the original needn't match.
- **❗ What's recorded has to be what a stat answers for the original**, or an undo keeps every copy nobody touched. The
  copy records, at no request per file: the date its read stream reports
  (`conformance::assert_read_stream_reports_the_listed_date` holds it to the backend's stat), else what a server-side
  copy says of its source (`StreamWritten::copied_from`), else the listing's (`PipedFile::or_listed_at`). The stream
  comes first because it dates the very version that was read, where a preview can be minutes old and a share can list a
  changed file at its old date. On S3 the listing is the UPLOAD time and a stat the stored date, so its server-side copy
  reports the source's date off the HEAD it makes anyway, and no copy records a listing's. That's why the undo needs no
  second look at the listing here, as a compress's does (next section): it would cost a listing per changed file.
- **A row with no date for the original goes by when the copy started** (`undated_original_stays`,
  `operations.started_at`). Such a row was written before v9, or its backend dates nothing (some WebDAV servers). An
  original that reports a date after the copy started was saved since ⇒ `OriginalGone`; an earlier one passes. **One
  that reports no date now either can't show an edit ⇒ `UnverifiablePrecondition`**, so a copy off a server that never
  dates its files can't be undone: keeping it costs a manual delete, and going by the size alone cost the only bytes
  from before a same-size edit. An undated file inside an archive goes by the archive file's own date, so an extract
  still undoes. A copied link (no size recorded) holds no bytes and passes here.
- **Residual**: a row from before v9 whose original was edited at the same size and then given a date from before the
  copy (a sync tool, a restore), or a server whose clock runs behind by more than the time since the edit.
- **Before v9, a row with both ends on a local path does tell**: the native engine wrote the original's date to `mtime`,
  so `original_date` reads it there, going by both volumes' `local_path`, as the engines' own fork does
  (`native_roots`). ❌ Not for a copied link that's still a link: a volume copy between two local disks (a mirror) makes
  a new link with a date of its own, so its undo would keep every link. An original link that's a file by now still goes
  by that date, and so stays.
- **A date that moves on its own keeps the copy.** FAT stores local wall-clock time, so its files can read an hour off
  after a daylight saving switch, and a phone's after either side changes its time zone. Cmdr can't tell that from an
  edit exactly an hour later (a script that rewrites a file every hour makes one), so it doesn't try.
- **An original whose date changed but whose bytes didn't** (a `touch`, a restore from a backup) keeps its copy too, as
  a compress's does. Dates are whole seconds, so an original saved again at the same size within the second it was last
  saved in still reads as unchanged.
- **An original a later logged operation MOVED counts as gone.** The journal isn't consulted: a copy is only ever
  removed against an original seen in place, and a skip is the safe answer.
- **A copied link's original may be a link to a folder**, which a disk lists as a folder too. The original counts as
  there while both ends are links and the row recorded no size; a real folder there, or a link where the copy is a file,
  is still `OriginalGone`.
- **Order.** The copy is checked first, so a copy already gone stays an idempotent `AlreadyGone` whatever happened to
  its original. The skip is stored like any other, so "Roll back the rest" rechecks it, and an original that came back
  since lets the copy go.
- A `create_file` has no original, and a cross-FS move's rows restore rather than remove, so neither checks. A compress
  checks every original it packed (next section).

Pinned by `crates/cmdr-operations/src/copy_original_undo_tests.rs` (real copies over each route, edited and untouched,
undated, linked away, and with their rows aged to before v9),
`crates/cmdr-operations/src/rollback/planner_tests/copy_original_tests.rs` (the planner's edges), and `store/tests.rs`
(the v8→v9 step, a crash halfway through it, and an older app). Copy cells that want their copies removed seed the
originals with `Rig::put_originals`.

### A link made since the copy

Copy a big folder to another drive, delete it, and link its old place to the copy: a stat of "the original" now answers
for the copy itself, at the same size and date, and the undo deleted the only bytes there were. The mirror is as bad:
delete the copy, link its folder back to the original, and "the copy" is the original. So before a copy goes,
`LinksSinceCopy` (`src/rollback/copy_links.rs`) looks for a link on the way to either end, and at the original's own
place.

- **❗ A link's date only ever refuses, ❌ never permits.** One newer than the operation's `started_at` keeps the copy
  (`OriginalGone` for the original's side, `Drift` for the copy's), and one with no date is `UnverifiablePrecondition`.
  One that looks older proves nothing: a link moved into place keeps its date, and a server's clock can be behind
  (#2596).
- **The folders that lead where they led are no question**, links and all (§ "Where a transfer's folders led"). A home
  folder on another drive, `~/Library/CloudStorage`, or a server's `current` is how plenty of files are reached, and
  their copies still go.
- **On the original's side, any other older link takes proof** that the two ends are two files
  (`RollbackRunner::one_file`, run by `crates/cmdr-operations/src/one_file.rs`): two node ids, on this computer's own
  disks or within one connection to a server. One file is `OriginalGone`.
- **What `one_file` can't tell keeps the copy** (`UnverifiablePrecondition`): a mounted share or a FUSE drive can show
  one file under two ids, two connections can lead to one server, and a server can share this very computer's disk. ❌
  Nor do two real places on a server tell: a NAS shows one folder as `/home` and as `/homes/<name>`, with no link.
- **Two paths on this computer's disks are held against each other without any link too**: put the copy back into the
  original's folder and make its own folder a link there, and the row's node is the copy's, the original's way has no
  link, and both paths lead to the one file. Two hard links are two names, so the copy's still goes.
- **On the copy's side only a recorded node tells the copy from another file.** A row without one (a server, FAT, or
  from before nodes were recorded) is kept behind any other link on the way, wherever the original is: the folder may be
  a link to the next release by now, with a file of the same size and date in it.
- **A copied link** is compared as the link itself: both may well lead to one place.
- **An empty folder has no bytes to lose**, so on this computer's disks a link above it passes by its date and its
  change time (`RollbackRunner::link_placed_at`), which moving it into place sets and `touch` can't fake. ❌ On a server
  any other link keeps the folder.
- **Only where a link could lead to the other end** (`can_lead_to`): a server's link reaches this computer's disk only
  where the server shares it, so undoing a copy from a server to the disk asks about the original's folders, ❌ not
  about each original, which would double its requests.
- **Cost**: a link check per folder on the way, remembered for five seconds, plus one per original (an `lstat` on a
  disk, one more request within a server, whose stat follows links), and `one_file` for each file behind a link. ❌
  Don't remember it for the whole run: what was seen before a long pause authorizes no delete.
- **Residual**: a link the SERVER follows without saying so (Samba's default) can't be seen, and neither can a folder
  swapped for a link within those five seconds, unless both ends are on this computer's disks.

Pinned by `crates/cmdr-operations/src/copy_original_undo_tests.rs` (real copies on a disk),
`crates/cmdr-operations/src/linked_way_undo_tests.rs` (every route through a link that stays or moves on, and a server
that shares this disk), and `copy_original_tests.rs` (within and onto a server whose stat follows links, both
directions, with nothing written down).

### Where a transfer's folders led

A copy or a move writes down, before it writes anything, where its destination and the folders its items came out of
really are (`operations.ways`, `src/store/ways.rs`; the engine's half is `crates/cmdr-operations/src/journal_ways.rs`):
the resolved place, or the node on a server that names no place (SMB, NFS). A folder with no link on its way isn't
written down on a volume that names places. An undo asks the volume again (`src/rollback/ways.rs`), and while the answer
is the same, the links above that folder are no question at all, whatever their dates say.

- **Why**: without it nothing tells a link that was there all along from one put there since, on a server or for a file
  that names no node. Then either such an undo deletes on a date's word (#2596), or it never finishes.
- **A folder that isn't there yet** is written down by the nearest one above it that is. ❌ A link below the folder that
  was written down wasn't on the way, so it's judged like any other.
- **At most 64 source folders** (`MOST_FOLDERS`), each one request to a server. Files picked from more, in search
  results, undo as strictly as an operation from before the ways were kept.
- **Outside the ladder** (§ "Migrations"), like `items_skipped`: 0.66 ignores the column, and reads its own rows as
  before.

**An item put back goes home through no newer link either** (`LinksSinceCopy::lead_home`): one on the way has a folder's
name now, so the item stays where it is as `RestoreTargetOccupied`. Going through it would land the item wherever the
link leads. The folders tell first:

- **One that leads where it led is no question** (§ "Where a transfer's folders led").
- **A folder the item still lies in is no question**: it was found through that one.
- **Below a synchronize's `.cmdr-sync` folder, any link on the rest of the way is newer.** A set-aside item keeps the
  folders it had, and the walk that found them goes through no link. No clock is asked, so an old link moved there and a
  server whose clock is behind are both caught. ❌ Not for a person's own move, which can go through a link.
- **On this computer's disks any other link goes by its date and its change time**, as above. ❗ The very second of the
  start counts as after it: a synchronize's parts share one start, and the link that replaced a folder can land within
  it.
- **On a server any other link keeps the item where it is** (`UnverifiablePrecondition`): its date is all there is.
- **Residual**: a real folder that holds an old link, moved into place whole on this computer's disk, still reads as
  older. The item then lands in the folder the link leads to, where nothing is overwritten.

Pinned by `crates/cmdr-operations/src/synchronize/link_swap_tests.rs` and `one_drive_link_tests.rs` beside it, and
`copy_original_tests.rs` for a move within a server.

### A compress's originals must still be there

Undoing a compress deletes the archive permanently, so it's a copy's rule times everything the archive holds: compress a
folder, delete the folder, undo the compress, and the only copy was gone (#2185). The archive's inverse is
`RemoveArchiveIfOriginalsStay`: after the archive verifies against its snapshot, `PackedOriginals::stay`
(`src/rollback/originals.rs`) stats every original the operation packed, and the archive goes only when each one is
there, unchanged. After "Move into the archive" the originals are gone on purpose, so the undo keeps the archive and the
history names one that's gone; undoing their trash first makes it possible again. The delete of those originals looks
for the archive in turn (`crates/cmdr-operations/src/delete/DETAILS.md` § "Originals a compress packed").

- **What was packed is recorded at compress time**: one `operation_originals` row per plan entry (schema v8), folders
  included, plus `operations.originals_total`. `cmdr-operations`' `record_packed_originals` writes them once the plan is
  frozen, before the packing, so a big list drains while the bytes stream. Only for a new archive: one that replaced
  another is never undone. What the plan left out (a link, a special file) isn't in the archive, so it has no row.
- **A table of its own, ❌ never `operation_items` rows.** The operation didn't change its originals, so the history's
  tree, name search, "Where an item landed", and the reversal's stream must not meet them. Retention drops the rows with
  their operation, and `gc_orphan_dirs` keeps the folders they name.
- **Gone, another kind of entry now, or another size or date** ⇒ `SkipReason::OriginalGone`, as for a copy. **Stricter
  than a copy** where a row recorded no date: a copy's older row still goes by when the copy ran.
- **Can't tell** ⇒ `UnverifiablePrecondition`: the drive left after the gate (which refuses a disconnected one with
  `VolumeUnavailable` before anything runs), a stat that errors, a path outside the volume's root, no date recorded or
  reported, a place the undo can't name, and a journal with no `originals_total` or with fewer rows than it says. ❗
  That covers **every compress journaled before v8**: nothing says what it packed, so its undo always keeps the archive.
- **❌ A git or restic view is never proof** (`answers_from_memory`): both hold their repo open and can still answer a
  stat after the repo is gone from the disk, so an original packed from one is `UnverifiablePrecondition`. Every other
  backend's stat reaches the drive or server, and an archive's volume re-reads the archive file's own size and date.
- **S3 is checked against either of its dates** (`lists_upload_times`): the plan reads a file inside a selected folder
  off its folder's listing (the upload time) and a selected file off a stat (the stored date), so where the stat's date
  differs, the folder's listing decides. ❌ Nowhere else: an SMB server or an NTFS folder can list a changed file at its
  old date.
- **Order.** The archive is verified first (one already gone stays an idempotent `AlreadyGone`), and AGAIN right before
  the delete, since checking a big list can take minutes and someone may add to the archive meanwhile.
- **Cost and control**: one stat per original, one after another, stopping at the first that fails, as undoing a copy of
  the same files costs. Where a stat lists the whole parent folder (a phone, `Volume::stat_lists_the_parent`), the check
  lists each folder once and reads its files off that; only a miss asks for a stat. A stop lands between two originals
  and records nothing. A pause parks there too, and the resumed check starts over, since what it saw before a long pause
  authorizes no delete.
- **The check is a progress step of its own** (`RollbackProgress::checking_originals`, the runner's
  `WriteOperationPhase::CheckingOriginals`): originals checked, of all of them, from zero again after a pause. It goes
  through the operation's throttle, all but the frame that starts the step, restarts its count, or completes it. The
  delete then shows as one archive in `RollingBack`; a stop inside the check sends no such frame, since no delete
  started. ❌ Never add the originals to `RollingBack`'s `files_total`: the progress dialog's title reads that number as
  the files the undo is deleting.
- **Known limit**: an original another app deletes after its own stat and before the archive's delete isn't noticed. A
  second pass would only move that window. Cmdr's own operations can't do it: the undo holds the lanes of both the
  originals' and the archive's volumes.
- **Known limit, shared with every snapshot here**: dates are whole seconds, so an original saved again at the same size
  within the second it was last saved in reads as unchanged.
- **The refusal shows where a copy's does**: `skips` in the report, and `rollback_skip_reason` on the archive's row. The
  pass also notes the original it stopped at in `operations.original_held_by` (its `seq`), so the history's tree hands
  it over as `OperationTreeRow.held_by_original` and the row can name the file: "the original is gone" is no help for
  one of thousands. Both reasons have a sentence of their own for an archive (`skipReasonText`,
  `apps/desktop/src/lib/operation-log/operation-tree-labels.ts`).

Pinned by `crates/cmdr-operations/src/archive_edit/compress_undo_tests.rs` (real compresses on a real disk),
`crates/cmdr-operations/src/rollback/planner_tests/compress_originals_tests.rs` (the check's counts, the journal's and
the volumes' edges, a view that answers from memory, a phone's listing, a stop, a pause, an archive changed mid-check),
`root_move_tests.rs` beside it, `writer/retention_tests.rs::a_compress_keeps_its_originals_until_its_pruned`, and
`store/tests.rs` (the v7→v8 step, a crash halfway through it, and an older app opening the newer file).

### A landed item must still be the node that landed

A row's snapshot is a size and a date, and a folder's is existence alone. Both can match a stranger: a file saved over
the copy by an app that writes a temp and renames it, a download that reuses the name, a folder made where the moved one
used to be. Undoing a copy would delete that stranger, and undoing a move would carry it off to the source. So a row
records WHICH node landed (`dest_identity`, a `cmdr_fs::volume::NodeIdentity`: inode plus birth time), and every inverse
asks `landed_node_holds` (`rollback/inverse.rs`) before it acts on what landed: `remove_file_if_unchanged`,
`remove_dir_if_empty`, and `restore_move` alike. The same identity is what lets "Tell me about this" say an item is the
one an operation put there (§ "Where an item landed").

- **A different node ⇒ `Drift`**, and the stranger stays. A volume that can't report one ⇒ `UnverifiablePrecondition`; a
  failed stat ⇒ `Failed`. One `lstat` (`Volume::node_identity`), only on the row's own item, never a walk. The node
  check runs before the snapshot check, and after the "already gone" one, so a copy that's gone stays an idempotent
  `AlreadyGone`.
- **A row with no identity keeps exactly the checks it had**: files size + mtime, folders existence. That's every row
  from before a kind recorded one, every row landed where no lasting identity exists, and a row whose `lstat` failed at
  record time. Refusing them would make every older operation un-undoable.
- **Who records it** (`cmdr-operations`, `journal_landed.rs`): a trash (below); a local copy and a staged (cross-FS)
  move, per file, off the `lstat` the in-flight ledger already takes of each landed file; a same-filesystem move, per
  top-level item, off the `lstat` of the source it already holds (a rename carries the node across); a volume transfer
  onto a local disk (a download off a share or a phone, an extract out of an archive), one `lstat` per landed file, read
  back after its dates went on. Not: a folder the operation created (its row is source == dest, and its undo is "remove
  if empty"); a folder MERGED into one that was already there (the node at the destination is the old folder's); a
  rename, a pasted file, a compress; anything a stopped or failed volume source left (it reads nothing back). A new
  empty file records it too, with its date.
- **Only on a filesystem that keeps the pair for good** (`local_disk::keeps_node_identity`: APFS, HFS+, ext4, Btrfs,
  XFS, ZFS, and NTFS on Windows only), decided once per operation (`OpScope::records_landed_nodes`). FAT32 and exFAT
  derive the inode from a file's first cluster (`FilesystemKind::has_stable_inodes`), a network or FUSE mount's numbers
  are the server's or the driver's to change, NTFS through a Mac's or Linux's driver differs per driver, and a wrong
  "yes" would make an undo refuse everything it landed there. Windows' `Metadata` carries no file id, so there the row's
  node is read through a handle (`NodeIdentity::of_at`, #1445), the same read `LocalWindowsVolume::node_identity` makes
  when an undo or About checks it back. A destination that isn't a local disk (`Volume::mount_class`) is never asked: ❌
  no call per file on a share, a server, or a phone.
- **A staged move records the node while the file sits in staging**, and the rename into place keeps it. When phase 3
  resolves a conflict and the file lands elsewhere (§ "A staged write records where the file will LIVE"), the row names
  a path whose node isn't the recorded one, so the node check is a second guard behind the not-rollbackable flag.
- **What it costs an undo, on purpose**: a landed file later REPLACED by an identical one (restored from a backup,
  re-downloaded, saved by an app that swaps files) no longer counts as the operation's, even at the same size and date.
  It's skipped as `Drift`, where a row without an identity would have removed or moved it.
- **Decision: the cloud-sync case is the same tradeoff, accepted.** A File Provider folder (iCloud Drive, Dropbox,
  Google Drive) can rewrite a synced file by replacement: a new inode with the same bytes and date. An undo that
  `verify_snapshot` alone would allow is refused as `Drift` there. That's the fail-safe direction (Cmdr can't tell the
  sync client's twin from a stranger saved over the name), and a skipped undo leaves the file where the person sees it.
  Treating a size + mtime match inside a File Provider domain as the snapshot check alone was considered and not done:
  it needs a per-path "is this a File Provider domain" call at undo time, and a wrong yes deletes someone's file
  (decided 2026-11-14).
- **Backdating also fails the node check for undo, and that's fine.** On APFS, setting a modified time before a file's
  birth moves the birth time back (verified on macOS 27, APFS, `stat` before and after `touch -t 202001010000`,
  2026-11-14), so the recorded pair no longer matches. The mtime moved too, so `verify_snapshot` would refuse that item
  anyway: the undo's outcome doesn't change. Only the card reads it differently (§ "Where an item landed").
- **Inode plus birth time, no device number.** `st_dev` follows the order disks attached, so it can change across a
  reboot or a replug while the node stays put, which would strand every older undo on an external drive. The path
  already names the volume. Both fields survive a rename.

Pinned by `crates/cmdr-operations/src/rollback/planner_tests/landed_node_tests.rs` (each inverse, with an identity and
without), `journal_landed_node_tests.rs` (what each record point writes, read back off a real disk after the operation
ended) with its `journal_landed_paths_tests.rs` (an extract out of a zip and, through the one-pass body, a compressed
tar; a volume overwrite; a merge through either engine; a copy stopped after one file, which ends exactly as an
unjournaled one does; a node read that fails, which records none and leaves the copy whole), `landed_node_undo_tests.rs`
(undo on a real disk: a copy and a move undone; the same file saved over by a temp and a rename at the same size and
date is kept under a row with a node and removed, as ever, under one without), and
`transfer/move_op/move_journal_tests.rs::a_cross_fs_move_records_the_node_that_ends_up_at_the_final_path`.

### A trashed item must still be the one trashed

The Trash hands a freed name to the next item trashed under it. Trash `~/Work/Invoices`, empty it from the Trash, and a
different `Invoices` trashed later from Finder lands at the same `~/.Trash/Invoices` (verified on macOS 27.0: a folder
trashed via Finder, `rm -rf`'d from the Trash, then a second same-name folder trashed the same way landed at the same
in-Trash path with a new inode and birth time, while the first had kept its inode on the way in; 2026-10-20). A
path-only check moved that stranger back to `~/Work/` and credited a restore (#535).

So the trash records WHICH node landed, and the restore moves back only that node (the rule every landed row follows,
above; the Trash is where it was first needed):

- **Recording.** `journal::record_trashed` (`cmdr-operations`) reads one `lstat` of the in-Trash path right after
  `trashItemAtURL` (or the Recycle Bin) returns it, and stores `NodeIdentity::of_at` that on the row (on Windows the id
  comes through a handle) (`dest_identity`). Both trash paths (the batch and `trash_single_journaled`) go through it.
  Never the source: the Trash, or a File Provider behind it, may land a different node than the one trashed, and the
  in-Trash node is what the undo will find.
- **Restoring.** `restore_move` asks `landed_node_holds` before the snapshot check, for files and folders alike. A
  different node ⇒ `Drift`, and the stranger stays in the Trash. Only the top-level item, never a walk.
- **No filesystem allowlist here**: `record_trashed` records on any disk that reports a birth time. ⚠️ Unverified
  whether a FAT32 or exFAT disk's Trash keeps the pair across a remount; if it doesn't, an undo there skips as `Drift`
  (safe, but it restores nothing).
- **Rows from before v4 carry no identity** and keep the old checks (folders: existence; files: size + mtime), so the
  stranger case stays open for them. Refusing them would make every older trash un-undoable. Same for a row whose
  `lstat` failed at record time, or a filesystem with no birth time (`NodeIdentity::of_at` answers `None`).

Pinned by `crates/cmdr-operations/src/rollback/planner_tests/trash_identity_tests.rs` (the stranger folder and file, the
matching folder, a pre-v4 row, a volume that can't say),
`journal_capture_tests::trashed_item_records_the_node_it_landed_as_in_the_trash` (a real trash on macOS), and
`store::tests::v4_migration_keeps_older_rows_with_no_recorded_identity`.

### A tag write restores the exact prior value

Finder color tags live in one xattr per file (`cmdr_fs::entry::FINDER_TAGS_XATTR`), and a `set`, `toggle`, or `clear`
across a selection can wipe tags people organize with. So every tag write journals as a `tag` op, one `rollback_unit`
row per file it changed, carrying the raw value before and after (`TagsChange`, columns `tags_before` + `tags_after`,
schema v5). Who writes them: `crates/cmdr-file-tools/src/tags_journal.rs`, for the keyboard command, the context-menu
circles (`user`), and the `tag_in_pane` tool (`agent` or `ai_client`, by caller).

- **Opaque bytes, never a decoded tag list.** The plist codec is the app's; the log and the engine only compare and
  write bytes. That also makes the restore exact: every tag, colorless ones and their order included, and even a value
  Cmdr can't decode (a `clear` overwrites one, and its undo puts it back).
- **A file with no attribute records the empty-array plist as its before**, never "absent": the restore can't remove the
  attribute, since a QNAP answers success to a remove and keeps it (`crates/cmdr-smb/DETAILS.md` § "Extended
  attributes"). The empty array reads as no tags everywhere.
- **The recheck is exact-bytes equality with `after`.** Anything else is `Drift` and the file keeps its tags: someone
  retagged it since (Finder, another Mac on a share, a later Cmdr write), or another writer encoded the same tags
  differently, which fails safe. A file reading `before` already is credited as reversed (`AlreadyGone`, the end state
  holds: an earlier pass, a crash resume). A file gone is `Vanished`, under the same root-reach rule as a restore. One
  read per file (`read_xattr_many`, `Verified`), then `InverseAct::WriteXattr`.
- **The runner tells the panes**: a tag lands with no new size (and on a QNAP no new date), so `ReversalRunner` asks
  `ListingHost::row_xattrs_may_have_changed` after each write, the same door the share watcher uses. The reversal runs
  as its own `WriteOperationType::Tag`, so the queue, the quit prompt, and the corner chip name it as a tag change.
- **One user action is one op**, open before its first write (§ "A metadata write is recorded before it happens"), and
  one write per file: a `toggle` of two colors works out both first, and a file that would end where it started isn't
  written. A file whose value can't be read isn't written at all (the app's typed skip), so there's never a change with
  no before. A write that failed partway keeps the files before it, under a `failed` op.
- **On a `pending` row, no attribute is `before` too** when `before` is the empty array: that's how a file without one
  was recorded, so its write never came.

Pinned by `crates/cmdr-operations/src/rollback/planner_tests/tag_tests.rs` (restore, retagged since, gone, already back,
the undo refused a rollback of its own, a row with no values) and `tags_journal_test.rs` beside the app's writer (exact
bytes off a real disk, the initiator).

### An attributes change restores the exact prior state

"Change attributes" (#2055) changes items' mode, macOS Locked and Hidden, or DOS attributes in place, recursively if
asked, as an `attributes` op: one `rollback_unit` row per item it changed, file or folder, carrying the values before
and the values the write LEFT (`cmdr_fs::metadata::AttributesChange`, its re-read, which may differ from the target: a
kernel drops setgid on a group the owner isn't in). Columns `attrs_before` + `attrs_after`, schema v7. An item the
change left as it was journals nothing.

- **Stable, readable text, spelled in ONE place** (`src/store/attributes_codec.rs`): JSON with named fields and bits,
  `{"mode":493,"flags":["locked"],"dos":["readOnly"]}`, so `sqlite3` reads a row as is. The names are durable, like a
  token. Decoding is STRICT: an unknown field or name, a missing field, a repeated name, a mode past `0o7777`, or one
  column NULL reads the row's change as `None` (logged), and the undo skips that row `Failed`, ❌ never a guess.
- **The recheck is exact on every class the row records** (mode, flags, DOS) and on the kind: the item must still read
  `after` and still be a file (or a folder) as recorded, never a link. Anything else is `Drift` and the item keeps what
  it has. Reading `before` already is credited (`AlreadyGone`); gone is `Vanished`. The target is the live read with
  `before` in it, so it carries the item's identity and the volume refuses a node swapped in since
  (`ActRefusal::NotTheCheckedItem` ⇒ `Drift`). A refusal on an item wearing `schg` / `sappnd` is `Locked`; the rest is
  `Failed`. Act: `InverseAct::WriteAttributes`; the executor notifies the item's folder (`Modified`), since a write
  doesn't (`crates/cmdr-fs/DETAILS.md` § "Changing attributes").
- **The order is the forward walk's, reversed** (Decision/Why). The walk orders each folder's write against its contents
  by whether its owner can enter it (`crates/cmdr-operations/src/attributes/DETAILS.md` § "Access order"), and records
  each chunk in that order, so `seq` is write order. The undo streams `seq DESC`, which gives a revoked folder its
  access back before its contents and takes a granted one's away after them. ❗ So this kind's folder rows stay in the
  stream: most kinds hold folders back for a deepest-first sweep after the files (§ "Streaming + ordering"), which here
  would restore a `000` folder AFTER the items it locks away, skipping each as `Failed`.
  `action_table.rs::sweeps_folders_last` decides it per kind, exhaustively. No kind-specific sort: the journal's order
  IS the plan.
- **No redo.** Its inverse is an `attributes` op whose rows hold the values swapped (what it wrote over what it found),
  as a record only: an undo is never rolled back (§ "No rollback of a rollback"), so the swap is never checked. A
  reversal's write that lands something other than `before` (setgid dropped again) still counts reversed.
- **An interrupted change stays rollbackable** (`interrupted.rs`): each item was recorded before its write (§ "A
  metadata write is recorded before it happens"), so what the log holds is every item the change reached, undoable one
  by one.

Pinned by `crates/cmdr-operations/src/rollback/planner_tests/attributes_tests.rs` (exact restore, a mode or a flag
changed since, gone, already back, a folder where a file was, a row with no values, a Locked file, no redo, and both
access orders against a volume that enforces folder access), `src/store/attributes_codec_tests.rs` (the spelling, strict
decoding, and properties: every value round-trips, and generated text decodes exactly as a strict reference reads it),
`writer/tests.rs` (round trip, a damaged column), and `store/tests.rs` (the v6→v7 step).

### An edit is one entry per session

A file on a server edited in the person's own app (#2577) uploads save after save. The history shows one `edit`
operation per SESSION, "edited this file", with one `rollback_unit` row: the file as the person opened it (source side
only), with the size and date the LAST landed save left.

- **No journal stays open for it** (Decision/Why). A session lasts days and outlives the app, and an operation left
  `running` is what the next launch ends as `failed` (§ "Operations a crash interrupted"). So `src/writer/edits.rs`
  writes each landed save as ONE transaction (`OperationLog::record_edit_save`): the first makes header, row, and ending
  together, each later one brings size, date, `ended_at`, and `bytes_total` up to date. A crash leaves the entry as of
  the last save it heard of. A save it never heard of makes the undo find the file changed, and ask: the safe side.
- **`started_at` is the first landed save, and stays**; `ended_at` is the last one, which the feed shows and sorts by.
- **A session that puts its original back itself** (`EditSave::puts_original_back`) rolls the entry back in that same
  transaction, with no inverse operation: size, date, and time stay the last save's.
- **Eligibility is the host's word, given when the entry is made** (`EditOriginal`): kept, too big, off. ❌ Never
  `compute_eligibility`'s, which only ever sees an edit's undo. `note_edit_original_gone` takes the offer back when the
  kept original's time is up; it leaves an entry that was undone, is being undone, or already says why it can't be.
- **A save after a held-back undo** (the file had changed) makes the row reversible again: the session's own save is on
  top now. **A save after a finished undo** answers `AlreadyRolledBack` and changes nothing, so the undone entry keeps
  its story: the host records the session's next saves under a new id.
- **Recording off** makes no new entry, but still refreshes one that's there, ❗ unlike every other operation (§
  "Turning recording off"): a stale size would turn the undo into a needless question.

Pinned by `src/writer/edits_tests.rs`.

### An edit puts its kept original back

`src/rollback/edited_file.rs`. The file must still have the size and date the last save left. ⇒ `Drift` otherwise,
unless the runner says the person was shown exactly the file read right then and gave it up
(`RollbackRunner::may_replace_changed`, off by default). Gone is `Vanished`: an undo doesn't bring back what somebody
deleted. The act (`InverseAct::RestoreOriginal`) carries the entry the planner read, and lands only over that one, so
neither the round trip between the two nor a person's slow yes can cost anybody's save. No original left
(`ActRefusal::NoOriginal`) is `KeptOriginalGone`, after which the write engine takes the offer back.

The compare is size and date in whole seconds, which is all SFTP gives: a save by somebody else that keeps the size and
falls into the same second as ours reads as ours.

**A crash in the middle of an undo** may leave the original back with the entry still on offer. The next undo then finds
a changed file and asks; it can't tell by itself that the file is the original.

Pinned by `crates/cmdr-operations/src/rollback/edited_file_tests.rs`.

### Per-kind inverse table

The op kind + item entry-type map to one of eight inverse actions (`inverse_action`); `item_action` adds the
created-in-place override below and is the ONE per-item decision: the reversal acts on it and the dispatch summary
(`summarize_inverse`) names it, so the queue row can't say "move back" for a folder the reversal removes:

- **copy** → file: `RemoveCopyIfOriginalStays` (delete the copied dest if it's still the node that landed, still matches
  the snapshot, AND its original is still there, § "A copy's original must still be there"); dir: the created dir is
  `RemoveDirIfEmpty`. A copy of a whole tree removes its copied files, then its created dirs. A folder has no snapshot,
  so it has to be the one that was made (`LinksSinceCopy::reach_the_folder_made`), else it stays (`Drift`).
- **create_file** → `RemoveFileIfUnchanged` (delete the created file only while it's the empty one Cmdr made). Its row
  has 0 bytes, and the date and node read back right after the create (one `get_metadata`, so another client's empty
  file on a server is told by its date). Zero bytes prove little by themselves, so the undo also wants a plain file (❌
  a link: SMB gives one its target's size; ❌ a pipe) and nothing a person would miss beside the bytes: tags, a resource
  fork, another program's stream (`RollbackRunner::holds_beside_its_bytes`). Then it looks at the file once more, right
  before the delete. Known limit: a write between that look and the delete, or by a program that holds the file open and
  hasn't written yet, isn't seen. A pasted one (`create_numbered.rs`) has no size in its row, so an undo leaves it.
- **compress** (`archive_edit`) → `RemoveArchiveIfOriginalsStay` (delete the net-new archive only if it's unchanged — a
  later zip-edit drifts it, so it's left untouched — AND every original it packed is still there, § "A compress's
  originals must still be there").
- **create_folder** → `RemoveDirIfEmpty` (remove only if still empty and still the folder that was made — a file added
  since ⇒ keep, partial).
- **move / trash / rename** → `RestoreMove` (move the item back FROM where it landed, `dest`, TO its original, `source`,
  and only the node that landed there when the row recorded it, § "A trashed item must still be the one trashed") —
  **except a directory the operation CREATED**, which is removed like a copy's. `record_created_dirs` writes the created
  path as both source and dest, so `is_created_in_place` (source == dest) is the marker; a cross-FS move creates
  destination folders exactly like a copy does, and restoring one renames it onto itself, a no-op counted as reversed
  that leaves the skeleton behind. A move of an EXISTING directory records source ≠ dest and keeps its restore. The
  executor creates the restore target's parent first: a folder move empties and removes its source tree, and a rename
  into a missing parent fails `ENOENT`, which reads as "already gone" and counts the item as REVERSED — a reversal
  reporting success having restored nothing. Creating a directory only ever adds. Trash's `dest` is the recorded
  in-trash location; a same-volume undo is a `rename`, a cross-volume one goes through
  `transfer::volume::move_file_across_volumes` — the bytes land whole at the target (staged on a `.cmdr-tmp-*` and
  renamed into place) and pass its barrier before the source side goes, so a stop mid-file leaves the source untouched
  and no partial behind. A link that no rename carries home is made there again as itself, then removed here, ❌ never
  followed: its bytes are those of what it leads to. **A DIRECTORY row crosses volumes only for an empty folder**
  (`inverse.rs`, `cmdr-operations`' `rollback/empty_folder.rs`; also on one volume where no rename carries it,
  `RollbackRunner::one_rename_carries`: an object store, or two disks under `root`): made at home, then removed here,
  each only while it's empty, ❌ never recursively. One with something in it by now stays (`DirNotEmpty`): its files
  were somebody else's doing. Where a MOVE's folder finds a real folder at home (a file's undo just made it, or the
  person did) and is empty itself, it goes and counts as done; anything else at home is `RestoreTargetOccupied`. A
  rename's and a trash's folder never give way like that, nor does one a MOVE renamed on its own disk: that folder is
  the item itself, tags and dates included, and stays (`RestoreTargetOccupied`).
- **tag** → `RestoreTags` (write the file's prior Finder-tags value back, only while it still holds the value the write
  left, § "A tag write restores the exact prior value"). Its inverse is a `tag` op too, rows swapped.
- **attributes** → `RestoreAttributes` (write the item's prior mode, flags, and DOS attributes back, only while it still
  reads the values the change left, § "An attributes change restores the exact prior state"). Its inverse is an
  `attributes` op, rows swapped.
- **edit** → `RestoreOriginal` (put the version kept from before the session back, § "An edit puts its kept original
  back"). Its inverse is an `edit` op too, which keeps nothing itself.
- **delete** → refused op-level (a permanent delete can't be restored).

### No rollback of a rollback

Undoing an operation leaves the ORIGINAL `rolled_back` or `partially_rolled_back`, and that's the whole story (David,
2026-11-08, #1033): no redo. `check_rollbackable` refuses any op with `rolls_back_op_id` set,
`RollbackRefusal::IsARollback`, BEFORE every other check, so the dialog, MCP's `operations_rollback`, and
`undo_operations` all hit the same guard, and an inverse that stored `rollbackable` (its eligibility is computed like
any op's at finalize, so a move or rename undo says so) stays harmless. `query::recent_operations` and
`query::search_operations` leave inverses out (`rolls_back_op_id IS NULL`), so neither the dialog, the MCP list, nor
name search shows one; `get_operation` still reads one by id.

- **Why**: an inverse's rows carry no dest (`bookkeeping::inverse_item_row`), so rolling back a move, trash, or rename
  undo held every row back as `Failed`. A redo that never worked was a dead button, and making it work is a feature
  nobody asked for.
- **The inverse's rows stay**, internally: the startup reconcile reads every inverse's `done` rows (§ "The
  `rolling_back` state machine"), `OperationRow.inverse_op_id` (`store::fill_beside_the_row`) is how the dialog's
  `RollbackControls` find the running reversal, and retention guards a rolling-back op's inverse target.
- Pinned by `crates/cmdr-operations/src/rollback/planner_tests/redo_tests.rs` (move, rename, copy, and a stored
  `rollbackable` refused first), `tag_tests.rs::the_undo_of_a_tag_write_is_never_rolled_back`, the agent cell
  `crates/cmdr-agent-tools/src/write/rollback_tests.rs::what_the_journal_refuses_comes_back_typed_and_changes_nothing`,
  and `query/tests.rs::neither_the_feed_nor_a_search_lists_a_rollback`.

### A volume whose root moved

A volume's root can move between an op and its undo (a Windows drive back on another letter). `VolumeLookup::root_move`
says where a volume's recorded paths land now, and `src/rollback/live_roots.rs` rebases each unit ONCE, as the page loop
takes it, before anything reads it: the progress line, the skip report, the inverse op's own journal rows, and the act
all name the same place, and the confirm summary (`gate.rs::summarize_inverse`) rebases its sample the same way. The
host is asked once per volume per run. The app answers only for an id that is provably one disk (never seen at two roots
at once: a block clone shares its twin's id, size, mtime, and inode, so the snapshot check alone can't tell them apart);
otherwise `None`, and the undo acts on the recorded path or refuses as it always did. Regression cell:
`crates/cmdr-operations/src/rollback/planner_tests/root_move_tests.rs`.

### Streaming + ordering

Reversal streams the original op's `rollback_unit` rows via `store::read_rollback_units_page` (a `seq DESC` paged
cursor, `before_seq` = the smallest seq of the prior page), so a 1M-item op never materializes its list. `search_only`
leaves are excluded (they're for search, never reversal). Removal happens in two phases matching
`CopyTransaction::rollback`: all **files** first (streamed), then the buffered **created-dir** rows deepest-path-first —
a dir removes only once its contents are gone, and pure `seq DESC` would hit a deep dir before the files it holds. Dirs
are a small fraction of an op (interning shares them), so buffering just the dir rows stays bounded. An `attributes`
op's folder rows stay in the `seq DESC` stream instead (`sweeps_folders_last`, § "An attributes change restores the
exact prior state"), and so do a `rename`'s: each row is one hop of a whole item, and names that depend on each other
(`a → b, b → c`, a swap's hops) are free again only in the exact reverse of the order they ran.

**Deepest means where a folder stands NOW**, not where its home is: an empty folder goes home from inside the ones
around it, and a parent tried before that would stay.

❗ **A move sweeps a folder early when it stands on a name an item goes back to** (`folder_sweep.rs`,
`HeldFolders::in_the_way_of`). A batch of renames on a volume that copies is ONE move whose names can chain, so `b`
going home from `c` finds the folder `a` landed as still on `b`. The topmost folder the op landed at or above the item's
original place goes first, with everything held under it: the rows stream newest first, so its contents are through
already. Held to the end instead, a file's old name stayed taken by an empty folder, and the undo left the rest of the
chain under its new names. Pinned by `crates/cmdr-operations/src/rename/batch_order_tests.rs`. The sweep waits for the
LAST page, never per page. Pinned by `crates/cmdr-operations/src/rollback/planner_tests/dir_sweep_tests.rs` (folder rows
streamed before every file, shallow first, a file inside on the second page).

A trashed or same-FS-moved folder is ONE DIR `rollback_unit`, so it's reversed in the sweep too, and a big trash can put
100,000 of them there. So the sweep owes each item what the file loop does: it parks on a pause BEFORE the item is
verified, polls the stop (a skip that coincides with the stop is the stop, recording nothing), credits the bar, and
flushes every `ROLLBACK_PAGE` units: a sweep dropped mid-way (pause, then quit) leaves what it put back durable, so the
reconcile lands `partially_rolled_back`, never `rollbackable` (`dir_sweep_tests.rs`,
`a_sweep_dropped_midway_leaves_the_op_partly_rolled_back_after_relaunch`). **The bar counts every `UnitRole::Selectable`
row** (each file, and each folder the op moved, trashed, or made on its own; `rollback.rs::credits_progress`), bytes
from files only (a folder's `size` is an inode length). A folder a copy or move made around its files is housekeeping
the sweep removes, never on the bar. The totals come off `store::read_rollback_progress_totals`, which counts the same
rows, or off the selection's algebra (below). Pinned by
`crates/cmdr-operations/src/rollback/planner_tests/selection_tests.rs`
(`a_trash_of_folders_moves_the_bar_once_per_folder`,
`the_folder_sweep_parks_before_each_folder_and_skips_the_left_out_one`).

**Partial rollback: a selection filters the stream** (`execute_rollback_with_selection`,
`rollback_operation_with_selection`; issue #1033). The item tree's `RollbackSelection` rides on `InversePlan.selection`
(`None` takes every row: the default, "Roll back the rest", MCP, and undo). The gate (`tree/rollback_filter.rs::narrow`)
normalizes it with THE resolver (`tree/selection.rs`, § "The selection"), ❌ never trusting the wire, and refuses it
typed (`RollbackRefusal::Selection(SelectionRefusal)`) before `rolling_back` is set: `summaryNotBuilt` (the decision
reads the summary), `tooManyToggles` (normalizing drops the NEWEST toggles past 2,000, and a dropped `off` would reverse
a row the person unchecked), `nothingSelected` (`N = 0`). A selection that normalizes to everything IS `None`, so its
run, report, and bar are an unfiltered run's. The engine normalizes again before it streams.

- **Decided on the RAW row, before any path resolves** (`store::read_rollback_rows_page`, then `UnitReader::unit_of`
  only for kept rows): a left-out row costs one `HashMap` lookup plus one summary read per distinct folder for the run
  (each page's `OpReader` borrows the filter's run-long `DirCache` and hands it back; past `DIR_CACHE_CAP` folders it
  starts over at the next page; gated by `scale_tests.rs`, `the_engine_reads_each_folder_once_per_run`), is never
  verified, acted on, flushed, or recorded, and counts as `left_out`. A selection only removes rows from the stream;
  every row it keeps goes through every guard.
- **Paging stays on the raw rows**: `before` is the page's smallest raw `seq`, never a kept row's, or a page that keeps
  nothing would read again forever. A page whose summary lookup fails stops the run like a page it couldn't read (❌
  never a guessed decision).
- **The stop is asked per page too**: a narrow selection over a big op streams page after page it keeps nothing of.
- **A folder unit is decided by its own folder** (`self_dir_id`, its axis side: unchecking a trashed folder keeps it in
  the Trash; a same-FS move's is the landed folder). A created folder (no checkbox) goes exactly when everything
  selectable under it does (`Selection::fully_chosen`), so a left-out file keeps its folders and no misleading
  `DirNotEmpty` lands on them, and a folder whose every file was checked one by one goes with them (an empty created
  folder among them follows the nearest counted folder above it). Safe either way: the sweep only removes an empty
  folder. Pinned by `selection_tests.rs::a_created_folder_goes_when_*`.
- **The bar**: `chosen()` units and bytes off the summary (`RollbackFilter::progress_totals`), the same rows the loop
  credits. **The queue row's name** comes from one row the selection takes (`Selection::sample_seq`: an `on` item, else
  a row under the deepest `on` folder), one point read, ❌ never a stream.
- **The skip pass, measured** (release, Apple Silicon laptop, 2026-11-08, `tree/scale_tests.rs`): the engine's page read
  streams a 2M-row copy in 2.62 s; with a three-file selection the pass takes 2.83 s. The decision adds 8%; the stream
  is the cost, and an unfiltered rollback pays it too, spread over its acts. The stream is NOT narrowed to the `on`
  subtrees (through the item indexes): that's a second streaming order in the data-safety core, worth it only if a
  narrow selection's wait on a multi-million-row op proves a real problem.
- Left-out rows keep the op `partially_rolled_back` (§ below), and the inverse's header counts only what the run
  attempted (`RunAcc::totals`), so "3 of 400" reads 3. Pinned by the same `selection_tests.rs`, each cell shown red on a
  mutant of the clause it guards; a demo cell (`cmdr-demo`'s `commands_test.rs`) pins that the demo's
  `rollback_operation` takes the selection and refuses an unknown field.

Rollback eligibility is narrow at both boundaries: mutation code journals rollback leaves only for committed rows, and
`read_rollback_units_page` streams only rows that await reversal (`done`, or `skipped` with a stored
`rollback_skip_reason`, § "The `rolling_back` state machine"). `restore_move` also refuses a unit that doesn't await
reversal. A row the operation itself skipped (no reason) must never make an untouched destination eligible for
rename-back, and a `rolled_back` row never streams again: "Roll back the rest" can’t touch a file someone later put at a
reversed copy's path (`planner_tests/resume_tests.rs::finishing_never_touches_a_row_an_earlier_pass_reversed`).

### The E2E pacing hook in the item loop

The file loop pauses for `RollbackRunner::pace_between_items()` before each item (above the pause gate, so a click
landing inside the window is honored for THAT item rather than the next one). The planner owns no knob: the default
answers `None`, and `ReversalRunner` answers from the engine host's `Pacing::rollback_pace()` (the app's answer:
`test_mode::effective_rollback_throttle_ms()`). In production both of that one's sources are unset, so it costs one
atomic load and one `LazyLock` deref per item and changes nothing; under E2E it is what gives a spec a window to press
Cancel on a reversal that would otherwise be over in single-digit milliseconds
(`apps/desktop/test/e2e-playwright/operation-log-rollback.spec.ts`). Its own knob rather than a reuse of the copy
throttle, because a spec has to stage a fast copy and then reverse it slowly. Pinned by
`planner_tests/tests.rs::the_e2e_throttle_hook_paces_the_item_loop`, which measures elapsed time rather than trusting
the helper to exist: whoever moves this loop must carry the three lines across, or every rollback E2E goes back to
racing the engine. The deferred-directory phase is deliberately NOT paced (it removes empty leftovers, so a window there
is dead time for a spec). A Rust test paces a reversal on its own engine: a planner cell in `cmdr-operations` sets the
pace with `host::testing::SettablePacing`, so two paced cells never share a value. The app's `test_mode` answer is one
process-wide value, so the two app-side pins that read it (`host_wiring/operations/pacing.rs`,
`host_wiring/operations/mod.rs`) take it through `test_mode::pace_rollback_for_test`, which serializes them. Hook
conventions: `docs/testing.md` § "E2E env-var hooks".

### Undoing a job: several operations, newest first

`crates/cmdr-operations/src/rollback/undo.rs::undo_operations` is the frontend-facing entry (IPC:
`commands/operation_log.rs::undo_operations`; the MCP `operations_rollback` tool runs it on ONE op after a person's yes,
and waits for its tally). It exists for the Ask Cmdr rename rail, where one run can approve several batches.

- **Order is data safety, not cosmetics** (`rollback/order.rs::undo_order`). Batch one renames `a.txt` → `b.txt`; batch
  three then renames `c.txt` → `a.txt`. Newest-first, batch three vacates `a.txt` before batch one needs it back and
  both restore. Oldest-first, batch one finds `a.txt` occupied by a different entry, the pinned non-destructive restore
  correctly refuses, and that file is never restored — the only trace being a `partially_rolled_back` state. The
  journal's clock is whole seconds, so a job's batches routinely tie; `undo_order` breaks a tie by the reverse of the
  caller's order, and callers therefore pass ids in APPLY order.
- **Sequencing is the driver's, not the queue's.** `dispatch_inverse_reported` hands back a `oneshot` the managed
  inverse resolves with its `RollbackReport`, and the driver awaits each before dispatching the next. Relying on the
  manager's oldest-first lane admission would make the ordering an emergent property of an unrelated module.
- **Refusals are counted, never dropped.** An unknown id, an already-undone op, or a disconnected volume comes back as
  an `OperationUndoOutcome` with a typed `refusal` and zero counts, so the caller's operation count always matches what
  it asked for (invariant 9). Unknown ids carry no start time, so they land last in the report; they reversed nothing,
  so their position changes no outcome.
- **Per-item skip REASONS are persisted, so a report names files, not classes.** The engine writes the `SkipReason` it
  computed into `rollback_skip_reason` alongside `ItemOutcome::Skipped`, both in one `set_item_outcomes` update — so a
  retry that reverses an item CLEARS the reason, and no row ever explains an outcome that no longer holds. An
  `AlreadyGone` item counts as reversed, so it stores no reason at all; the vocabulary lives in `types.rs::SkipReason`,
  shared with the engine rather than duplicated.
- **The report carries a per-reason breakdown, complete but bounded** (`rollback/skips.rs`). `RollbackReport.skips` (and
  each `OperationUndoOutcome.skips`) is one `SkipBreakdown { reason, count, example_name }` per reason, so a 1M-item
  rollback's report is a handful of strings AND every skip is counted — a truncated sample would be a cut to disclose
  under invariant 9, and this way there's no cut. `example_name` is the leaf name at the location the undo FOUND the
  item (`removal_target`), which is the name the file carries right now — the one the user is looking at; the frontend
  does no path arithmetic. The UI merges groups across a job's batches and names the file when a group has one member —
  see `apps/desktop/src/lib/ask-cmdr/DETAILS.md` § Undo after a batch lands.
- **An undo that ended early says so** (`RollbackReport::stopped_early`, on each `OperationUndoOutcome` too): canceled,
  or a journal page that didn't read. The items it didn't get to are in no count, so ❌ a message made of the counts
  alone read "Put back 3 items." as a success, with seven more in the trash.
- **Canceling one reversal stops the job**: `undo_operations` runs no older operation after it, also when it was still
  waiting in the queue (`crates/cmdr-operations/src/rollback.rs::UnrunReversal`). What came back stays, and each one it
  never got to answers `stopped_early`. Newest first keeps that safe: what's left is a run of the oldest, undoable as
  before.
- **Reading pre-v2 history.** A rollback run before v2 left its items `skipped` with `rollback_skip_reason` NULL, and
  every read surfaces that as `None` / `null` (`OperationItemRow`, `OperationItemView`, so MCP `operations_get` too) —
  "reason not recorded", never a stand-in. The frontend falls back to naming the reason class for exactly this case, and
  still reports the count. Retention and the startup reconcile only ever read `outcome`, so both behave identically
  whether the column is set or NULL. "Roll back the rest" does read it: a pre-v2 held-back row is indistinguishable from
  the operation's own skip, so it isn't retried, and the op stays `partially_rolled_back` (see below).

### The `rolling_back` state machine + startup reconcile

`rollback_operation_with_selection` (the entry) reads the op, gates it (`check_rollbackable`: `UnknownOperation` /
`IsARollback` (first, § "No rollback of a rollback") / `AlreadyRollingBack` / `NotRollbackable(reason)` /
`VolumeUnavailable{volume_id}` — the cross-volume gate is computed from live mount state, never stored), then sets
`rolling_back` **as late as possible** (right before the spawn) and hands the plan to the injected `spawn`. The
double-rollback guard is automatic: a second request reads `rolling_back` and refuses. The flip itself is a
compare-and-set on the writer thread (`OperationLogWriter::claim_rollback`,
`WHERE rollback_state = <what the gate read>`), so two dispatches that both passed the gate in the same instant (a
narrowed dialog press and an agent's whole-op call) can't both run: the loser gets `AlreadyRollingBack`
(`lifecycle_tests.rs`, `simultaneous_dispatches_spawn_exactly_one_reversal`). On a **synchronous spawn failure** (a
volume dropped between the gate and the spawn, so the inverse never starts) it resets `rolling_back` back to the state
the op held (`rollbackable`, or `partially_rolled_back` for "Roll back the rest") in the same call before returning the
typed error, so a retry isn't wedged. An inverse cancelled while it still waits in the queue never starts either, and
`cmdr-operations` gives the claim back the same way (`rollback.rs::UnrunReversal`; pinned by
`cancelling_an_undo_that_still_waits_gives_the_operation_back`).

A selection is refused typed here too, before `rolling_back` is set (§ "Streaming + ordering"). `rollback_operation` and
`execute_rollback` are the two halves without one, in test builds only.

`execute_rollback_with_selection` resolves the original op at the end (`resolve_final_state`, given the state the op
started in and the run's `RunTally { reversed, skipped, left_out }`): `RolledBack` (nothing skipped, nothing left out by
a selection), `PartiallyRolledBack` (any skip, even if nothing could be reversed, or any row the selection left out;
"Roll back the rest" retries them). A partial state nothing ever came back in says so beside it:
`OperationRow::nothing_rolled_back`, which every reader fills (`store/brought_back.rs`) off the tree summary's root rows
and the inverses' own counts, ❌ never off an operation's items, so a page of them stays quick. A folder the sweep took
away counts as something, though the inverse's `items_done` leaves it out: it's gone from the disk, and
`RollbackReport::reversed`, which an agent's answer is worded by, counts it too. A file that's home while its moved copy
stayed (`SkipReason::is_home`) is skipped and counts as something, in the inverse's `items_done` as well, and in the
state: a run that stopped right after it ends `partially_rolled_back` (`bookkeeping.rs::RunAcc::tally`). Where the
summary can't vouch (an inverse a crash cut off, an operation from before the summary existed), the inverse's last
`ROLLBACK_PAGE` rows are read, and what they can't settle reads as "partly", never as "nothing". Kani proves
`RolledBack` never comes with a skip or a left-out row (`rollback/proofs.rs`). A run that STOPPED with nothing reversed
leaves the op as it found it: `Rollbackable`, or still `PartiallyRolledBack` when an earlier run reversed some of it. A
journal page that fails to read (busy past its timeout, an undecodable row, an I/O error) is a stop too: the run never
saw what lies past it, so it skips the directory sweep (unread files may sit inside those dirs), finalizes the inverse
`Failed`, and resolves like a cancel, keeping what it reversed. One bad row fails its whole page rather than becoming a
per-item skip: a newer build's token can't reach this build (a downgrade is refused), and a skip would need a new
`SkipReason` for a row with no readable path. ❌ A run over a partial op never resolves `RolledBack` on an empty pass:
finding nothing to retry proves nothing came back. It marks the original's items `rolled_back`/`skipped` and journals
the inverse op's own item rows (reversed ⇒ `done`, skipped ⇒ `skipped`), which drive the reconcile.

**Startup reconcile** (`reconcile_rolling_back_on_open`, called by `OperationLog::open` before the journal is reachable)
resolves any op a crash left `rolling_back` (`reconcile_one`). It's `partially_rolled_back` if ANY of: the original has
a `rolled_back` row; the original has a stored `rollback_skip_reason` (an earlier pass held it back); or ANY inverse of
it (every op whose `rolls_back_op_id` names it) has a `done` row. Else `rollbackable`, which covers a crash after
setting `rolling_back` but before the inverse op opened. For an op whose tree summary is built, the original's two
clauses are read off its volume-root summary rows (`units_rolled_back + units_held_back`, kept exact in the outcome
transactions themselves, § "Tree summary"); an unbuilt op pays the `EXISTS` over its rows (`has_rollback_outcome`), and
the inverse clause is always an `EXISTS` (`any_inverse_reversed`). Each stops at the first hit; a read that fails
resolves partial. Why every source:

- **The original alone misses a crash mid-flush**: `RunAcc::flush` sends the inverse's rows (`record_items`) and THEN
  the original's outcomes (`set_item_outcomes`), so a crash between them leaves `done` inverse rows over untouched
  original rows.
- **The newest inverse alone misses a crashed second pass**: "Roll back the rest" (and partial rollback) open a fresh
  inverse per pass, and one that crashed before reversing anything holds no `done` row while an earlier pass's inverse
  does.
- **An inverse alone misses a dropped row**: the writer drops a row it can't insert and `flush` still sends the
  original's outcomes.
- **No prefix cap**: an inverse whose first 10,000 rows are skips can hold its `done` row past them.

Pinned one cell per clause (`cmdr-operations`' `planner_tests/lifecycle_tests.rs`, `reconcile_guard_*`, which seed an
unbuilt op so the row clauses decide; the summary clause's cell is `src/tree/maintenance_tests.rs`). Either way a
re-issued rollback resumes idempotently: every per-item inverse is a recheck-then-act, and an already-reversed item
reads as `AlreadyGone` (counted as a no-op success).

That re-entrancy is load-bearing beyond the crash path: the history dialog's **Roll back the rest** button on a
`partially_rolled_back` operation is nothing but a second `rollback_operation` call on the SAME op, which the gate
admits. The item loop streams every row that still awaits reversal (`RollbackUnit::awaits_reversal`): `done` rows, plus
`skipped` rows carrying a `rollback_skip_reason` (held back by an earlier run). A `skipped` row with no reason is the
operation's own skip (a bulk rename's blocked row) and never streams. Rows already `rolled_back` aren't re-read; a
crash-resumed run whose outcomes didn't flush re-reads them as `AlreadyGone`. ❌ So don't make `check_rollbackable`
refuse `PartiallyRolledBack`, and ❌ don't let any inverse act without its recheck: either one turns that button into a
double-act. The UI side is `apps/desktop/src/lib/operation-log/DETAILS.md` § "a partly-reversed operation offers "Roll
back the rest"".

### Operations a crash interrupted

At open no engine runs yet, so every op still `queued` or `running` is one a crash interrupted. Left alone it read
"still running" forever: no `ended_at`, so retention by age never pruned it, its tree backfill refused it as running,
and it sat at the `not_rollbackable` it opened with (NULL reason). `interrupted.rs::end_interrupted_on_open`, called by
`OperationLog::open` AFTER the reconcile (which reads a stale inverse's rows) and before the journal is published (so
nothing this launch journals can look stale), ends each one in one writer statement (`end_interrupted`, a no-op once the
op ended):

- `failed` ("Didn't finish"), `ended_at = started_at`: the only time the journal knows. It never claims a duration it
  didn't see, and never jumps to "now" to outlive its retention.
- Its rollback state as finalize would have decided it, failing safe where the deciding facts were never written:
  `delete` ⇒ `not_rollbackable(permanent_delete)`; a copy with any `overwrote` row ⇒ `not_rollbackable(overwrote)` (an
  `EXISTS`, paid once per interrupted copy); `move` and `archive_edit` ⇒ `not_rollbackable(journal_incomplete)`, since a
  directory merge, a staged conflict resolved at the destination, or a compress over an existing archive is a driver
  note finalize never got, and guessing could carry untouched files away; every other kind (a copy without overwrites,
  trash, rename, create, tag) ⇒ `rollbackable`, since every inverse rechecks before it acts and the rows the crash lost
  simply aren't reversed.
- One that would end `rollbackable` with no row awaiting an undo ends `journal_incomplete`. ❌ Not `nothing_to_undo`:
  the rows the crash lost may have been of items that did land.
- **`items_done` is what its rows say it surely did** (`writer/op_state.rs::items_surely_done`), in the units its
  finalize would have counted, and `item_count` is never below it: the history said "Copied 0 items" above a list with
  the file it had copied. A transfer's count comes off the tree summary's volume roots, a handful of rows, ❌ never a
  count over its items: this runs on the app's way up. A tag or attributes edit counts its rows, without one in doubt.
  An archive edit keeps 0 (its archive changes whole or not at all), and so does an undo: `store/brought_back.rs` reads
  an interrupted one's as "never written". What an undo of it takes back comes from the rows, ❌ never from this number
  (`undoing_a_cut_off_copy_does_the_same_whatever_its_header_counts`).
- An interrupted INVERSE ends the same way but keeps its stored state: it's never rolled back, and its original's state
  is the reconcile's call.
- Search coverage becomes `top_level_only(interrupted)`: rows the op never got to write are missing, and a coverage note
  it held never reached finalize, so it can't honestly claim `full`. The tree words a folder unit with no recorded
  contents as `NotRecorded` off the same coverage (`src/tree/layout/rows.rs`), and a renamed folder always: a rename
  never looks inside, so ❌ it can't be called empty.
- `operations` has no status index: the step scans it once per launch, as `ops_in_rolling_back` does (the table is small
  next to its items).

Pinned by `src/interrupted/tests.rs` (every kind, an interrupted inverse, the open ordering, a finalize that landed
first, aging from the start),
`tree/backfill_tests.rs::an_op_a_crash_left_running_backfills_once_the_next_launch_ends_it`, and, end to end through the
gate and the executor, `cmdr-operations`'
`planner_tests/lifecycle_tests.rs::a_copy_a_crash_interrupted_rolls_back_what_it_recorded`.

### Telling the person what a crash cut off

`end_interrupted_on_open` answers the operations it ended (`InterruptedOperation`), and the handle keeps them until
`OperationLog::take_interrupted` takes them, once. The write engine turns them into the message at the next start
(`crates/cmdr-operations/src/interrupted_jobs.rs`).

- **Only what this open ended, ❗ and the database confirmed.** `end_interrupted` answers whether its statement changed
  the row. One it couldn't end is found again at the next open, so it's told then, ❌ not both times.
- **Never twice, whatever happens to the message.** The row is `failed` on disk before anybody is told, so a second
  crash with the message still up, or before the window came, finds nothing. The price: a crash before the window asked
  loses the message; the log still says "Didn't finish".
- **`operations.job`** is the engine's own text of what the operation does, noted right after the row opens
  (`src/store/job_notes.rs`): a crash inside one big file leaves no item row to name it by. The log reads from it only
  what it lists of such an operation (`OperationRow::cut_off`, `CutOffJob`): its lone item or its count, and where it
  went. `the_history_names_what_was_cut_off_by_the_engines_note` (`cmdr-operations`) holds the two spellings together.
  An agent's `operations_list` says the lone item in `names`, a field it already has. `job_run` is the id of the job a
  person started, which a synchronize run's operations share.
- **`operations.stopped_on_purpose`** is set by a Cancel (`note_stopped`, by job) and by the exit
  (`OperationLogWriter::note_quit`, every one under way), and such an operation isn't handed out. A quit can end the
  process before a stuck operation wound down, and its row then looks like a crash's. On the row, ❌ not one flag for
  the log: a flag left behind would silence a later crash.
- **`waiting_jobs`** holds the jobs with no row yet, by id: `note_job` for an id without a row puts it there, the note
  on a row takes it out, and so does everything that marks a job as stopped. The open hands them out after what it
  ended, with no `operation`, and forgets them first: one the database can't forget is told at the next open. A table of
  its own outside the ladder, ❌ not a `queued` row in `operations`: the history lists rows, and one that never began
  did nothing.
- `note_stopped` never waits, since a person's click stands behind it. `note_quit` waits for its caller's limit.

Pinned by `src/interrupted/tests.rs` (§ "What the person is told").

### The retention race it closes

The paged cursor spans successive short-lived read connections, not one WAL snapshot, so a concurrent `Prune` could
delete rows between pages and silently under-restore. The fix is NOT a long read transaction (it would block WAL
checkpointing for the whole file-I/O duration) — it's the `rolling_back` state: retention skips any op in `rolling_back`
(and its `rolls_back_op_id` target), so a live rollback's streamed source rows can't vanish mid-stream (see `writer.rs`
`handle_prune`).

### What a volume leaf's snapshot carries

Every leaf of a volume (SMB/MTP) copy records its **size**, top-level and inner alike, so a cross-volume directory
rollback reverses the whole tree rather than skipping its contents. The byte count costs nothing extra: `copy_leaf`
returns what it piped, off a size hint the walker's `list_directory` already paid for, and `CreatedPaths` carries a
`WrittenFile` per destination (`crates/cmdr-operations/src/ledger.rs`) so it rides through to the row (`journal.rs`).

**Each leaf also records the landed file's OWN mtime** (`LandedReadBack` in
`crates/cmdr-operations/src/journal_landed.rs`, `record_volume_transfer_source` in `journal.rs`). Size alone passed a
file edited in place at the same length (a VM disk image, a SQLite database, a re-saved document), and undoing the copy
deleted it with the user's edits (#519).

- **The destination's own time, ❌ never the source's.** A destination that doesn't keep the source's date (WebDAV on
  Apache, an Android phone over MTP) would differ from a read-time capture on every leaf, flipping each one to `Drift`,
  which reads to the user as "you changed this file" and refuses.
- **❗ The contract: what a row records is what the undo's recheck reads**, `Volume::get_metadata`. Two sources keep it.
  The write's own report comes first: a backend that knows the time `get_metadata` will answer returns it on
  `StreamWritten::landed_at` (`LandedModified::Known`), it rides the leaf's `WrittenFile::landed_modified`, and nothing
  is read back. Otherwise the time is read back: one `get_metadata` for a FILE source, and for a DIRECTORY source one
  `list_directory` per destination folder holding a file whose write reported nothing. A listing agreeing with
  `get_metadata` is the backend's half of the contract, held by
  `cmdr_fs::volume::conformance::assert_landed_time_agrees_with_get_metadata` on every backend.
- **Why the write reports, on S3 (#651).** A listing's `LastModified` is the upload time; a HEAD answers the source's
  own date the copy stored in `x-amz-meta-mtime`. Reading a folder copy's times from a listing made every file `Drift`
  whose source wasn't saved seconds before the upload, so the undo reversed nothing (failing safe: it deleted nothing
  either). A HEAD per file would agree but bills a request each, so the upload reports the date it sent instead
  (`crates/cmdr-s3/DETAILS.md` § "Dates"), and an S3 folder copy reads nothing back. Every other backend's listing and
  `get_metadata` come off the same server answer (verified 2026-10-21 by the conformance cell on local, SMB, SFTP,
  WebDAV on Nextcloud, MTP's virtual device, ADB's fake, and S3 on VersityGW and Garage), so they report `Unknown`.
- **A report holds only for the name the write went to.** A staged write's time is its temp's, and the landing rename
  isn't promised to keep it, so the engine keeps a report only when the write's target was the final name
  (`stream_pipe::landed_at_final_name`); a landing settled after the fact (a lost reply, a cut-off rename) reports
  `Unknown` too.
- **Bounded per source, never per file.** A listed name is only matched against the files the source wrote, never joined
  onto a path. Only a journaling transfer reads anything back.
- **A stopped or failed source reads nothing back** (a stop never waits on the share), so its rows keep what the writes
  reported, else the size-only check; so does a file the read-back can't place (a listing that failed, a name the
  listing spells differently), a symlink, and a backend that reports no mtime (`None`, which `verify_snapshot` skips
  over).
- `verify_snapshot` is flat over the row: every recorded field must verify, and at least one must, with no
  inner-versus-top-level branch.
- **A local-FS leaf records the landed file's own date too** (`settle_landed_leaf`, off the `lstat` its ledger takes
  anyway), ❌ never the source's: a destination can't always keep that one. FAT stores even seconds, so every second
  file of a copy onto a USB stick read as "changed since". A copied link is a new link with a date of its own, and a
  volume lists no size for one, so its row records none: with either, undoing a copy left every link in it, and their
  folders, behind. A landed `lstat` that fails falls back to the source's date. Pinned by
  `landed_node_undo_tests.rs::undoing_a_copy_removes_the_link_it_landed`.
- The in-flight reversals (`crates/cmdr-operations/src/reversal.rs`) keep the size-only volume recheck: their ledger
  carries no mtime by design (`crates/cmdr-operations/src/transfer/DETAILS.md` § "What the in-flight ledgers record"),
  and they run seconds after the write, not days.

Pinned by `crates/cmdr-operations/src/journal_capture_volume_tests.rs` (`a_serial_…`, `a_concurrent_…`, the cross-volume
move, `undoing_a_volume_copy_keeps_a_file_edited_since_at_the_same_length`, and the S3-shaped double's
`…_store_listing_upload_times_…` and `an_interrupted_folder_copy_records_the_landed_times_its_writes_reported`), and end
to end by `s3_engine_integration_test.rs::s3_integration_a_finished_copy_onto_a_bucket_rolls_back_*`, whose tree is
dated days back so the listing and the HEAD can't coincide.

**A cross-volume MOVE stopped partway journals exactly what moved**: each file whose original its sweep removed, and
each folder the copy made that holds nothing else (`held_sweeps.rs::journal_what_went`), so an undo brings those files
home. A file still at BOTH ends has no row: a move row's inverse is a restore, which would find the source occupied and
skip. **Remaining gap**: its landed copy stays at the destination after the undo. Taking it away safely needs a per-item
inverse the schema can't express today ("remove the copy while its original stays", on a move); the copy path, where an
interrupted child IS a finished copy, journals from its failure arms. Pinned by
`crates/cmdr-operations/src/transfer/volume/move_sweep_stop_tests.rs`.

**A row names the original by its own name** (`crates/cmdr-operations/src/journal_landed_from.rs`): a file that landed
as `a (1).txt` beside a taken name came from `a.txt`. Rebasing the landing's name onto the source folder sent a move's
undo home under a name the file never had, and made a copy's undo look for an original that isn't there and keep the
copy. Only a landing its place doesn't explain is noted, so a big transfer keeps no second list of paths. Pinned by
`crates/cmdr-operations/src/journal_capture_volume_tests.rs::a_copy_that_kept_both_names_goes_back_whole`.

The `InMemoryVolume` fixtures are case- and normalization-sensitive, so they stand in for SFTP to Linux and S3; the
case-insensitive side of the self-collision guard runs on the real macOS temp dir (`case_twin_tests.rs`), which returns
early if that temp dir sits on a case-sensitive volume.

**`InMemoryVolume` is more permissive than the real FS in one way that hides bugs**: its `rename` creates the target's
missing parents, where `LocalPosixVolume` fails with `ENOENT`. A reversal test written against the double can pass on
broken code — `planner_tests/tests.rs::a_restore_recreates_the_folder_the_move_emptied` runs against a real tempdir for
exactly that reason.

### Future: Cmd+Z (designed for, not built)

A later Cmd+Z is
`SELECT op_id FROM operations WHERE initiator='user' AND rollback_state='rollbackable' AND rolls_back_op_id IS NULL ORDER BY ended_at DESC LIMIT 1`
then `dispatch_rollback`. The two-axis status + `rolls_back_op_id` linkage make it a query, not a new engine. There's no
redo (§ "No rollback of a rollback"). Don't build it; don't preclude it.

## Query API + search

`query.rs` is the read side: short-lived read-only connections, index-served name search, and paged reads for the Debug
panel / alpha dialog / MCP tools. Two kinds of caller open their own short-lived read connection and forward to
`query.rs` (business logic — filtering, paging, dir-path resolution — lives there, never in the callers): the FE IPC
surface is three thin pass-throughs (`commands/operation_log.rs`): `get_recent_operation_log_entries(limit, offset)`,
`get_operation_log_detail(operation_id, item_limit, item_offset)`, and `get_operation_log_tree(operation_id, request)`
(§ "The tree view"); the MCP `operations_list` / `operations_get` handlers (`crates/cmdr-agent-tools/src/jobs/log.rs`)
do the same off the MCP task, on a connection the host's `OperationLogReads` seam opens.

- **A rollback is never listed as its own operation**: the feed and search take `rolls_back_op_id IS NULL`, and the
  original carries the state and the running reversal's id (§ "No rollback of a rollback").
- **The feed is in the order of the times it shows**: `COALESCE(ended_at, started_at)`, as the dialog's rows do. By
  start alone, an edit or a long copy sat below operations with an earlier time beside them.
- **Within one second, "newest first" has no defined order.** `get_recent_operation_log_entries` breaks a tie by
  `op_id`, which says when an operation started, so operations that end in the same second come back in no order to rely
  on. That's invisible in normal use and a trap for anything that identifies an operation as "the top row": a reversal
  journals its own inverse operation, which lands in the same second as whatever ran next. Identify an operation by
  DIFFERENCE from the ids you'd already seen
  (`apps/desktop/test/e2e-playwright/operation-log-rollback.spec.ts::stageTransfer` is the worked example) rather than
  by position.
- **Name search is an indexed folded-name lookup, not FTS.** The product headline — "when did I delete `dog.jpg`?" — is
  exact/prefix name equality, so `search_operations` joins `operation_items` to `operations` and matches the indexed
  `source_name_folded` column. The benchmark query
  (`source_name_folded = ? AND kind IN (delete, trash) ORDER BY ended_at DESC`) is served by
  `operation_items_source_name` + the `operations` PK, never a full table scan — pinned by an `EXPLAIN QUERY PLAN` test
  (`query::tests::delete_dog_jpg_is_index_served`). FTS5 stays a clean later add if substring/fuzzy is ever wanted.
- **Search spans every `row_role`, deliberately.** A trashed folder records the top-level `rollback_unit` plus its
  subtree's `search_only` leaves (§ "Per-kind record points and granularity"), so "when did I trash `dog.jpg`" hits even
  when `dog.jpg` sat inside a trashed folder — the asymmetry a uniform-granularity design would leave as a silent miss.
  The one uncovered case (a subtree that couldn't be enumerated) is flagged `search_coverage = top_level_only`, a
  queryable known gap on the row, not a false negative.
- **Names repeat, so they're NOT interned.** Item names duplicate massively across a 1M-file op; a b-tree index handles
  duplicate keys fine, and (unlike dirs) names must stay directly queryable. Prefix match is a folded-range scan on the
  same index (`>= prefix AND < prefix⁺`), never `LIKE` (which wouldn't use the index).
- **Item views resolve interned dirs to full paths.** `OperationRow` is the summary wire type (no `dir_id`s); item rows
  carry interned prefixes, so `get_operation` returns `OperationItemView`s with `source_path`/`dest_path` reconstructed
  — the frontend never sees a `dir_id`.
- **No rendered prose crosses the wire.** Rows carry typed enums (`kind`, `status`, `initiator`, item outcomes) and
  counts; every label and the per-operation summary are composed frontend-side, so they localize per viewer. A
  pre-rendered English `summary` column would be unlocalizable the day it shipped.

### Where an item landed (`src/query/landed.rs`)

`landed_at(conn, volume_id, path, node)` answers which operation put the node now at a path there: the read behind the
"Cmdr copied this from …" row of "Tell me about this" (`apps/desktop/src-tauri/src/about/`). Name search can't answer
it: it matches SOURCE names, and where an item came from isn't where it is. `path` is an `AppPath`, split by its own
arithmetic and looked up by its folder's and name's TEXT (`to_text`), the spelling the journal stores.

- **A row speaks only for the node it recorded.** A path proves nothing: the file Cmdr copied to `Documents/report.pdf`
  last month may have been replaced since by a download of the same name, and naming the copy there is a false statement
  of where a file came from. So the caller brings the live node's `NodeIdentity` (the read never touches the disk), and
  a row answers only when its `dest_inode` + `dest_birth_ns` equal it (§ "A landed item must still be the node that
  landed" for who records them).
- **Three answers, typed** (`LandedAt`): `ByOperation` (the NEWEST operation that landed this node: its kind, initiator,
  end time, and the source's volume id and path), `NodeChangedSince` (rows land at the path with a node, and none is
  this one), `NoRecord` (no row lands there, or only rows with no node: written before a kind recorded one, landed on a
  filesystem with no lasting identity or on a remote volume, or pruned by retention). An older row for this node is
  found behind newer rows for other nodes (the file left and came back).
- **A rollback's rows never answer** (`rolls_back_op_id IS NULL`, as in the feed): they record no node, and the original
  carries the story.
- **Nor does a row an undo reversed** (`outcome != 'rolled_back'`): the undo carried that node off or removed it, so if
  it's at the path again, something else brought it back (Cmdr moved it `/a` → `/b`, an undo moved it back, Finder moved
  it to `/b` again). Crediting the move would tell a stale story; the answer is `NoRecord`
  (`a_landing_an_undo_reversed_credits_nothing`).
- **Same inode, EARLIER birth is the same node, its dates changed** (`ByOperation { dates_changed: true }`): backdating
  a file on APFS moves its birth time back (§ "A landed item must still be the node that landed"), and reading that as
  `NodeChangedSince` would tell the person their file was replaced. Nothing moves a birth LATER, so a later one is a new
  node that got the number. The card adds "its dates have changed since" under the operation.
- **Matching**: the item's folder by the EXACT names `dirs` interned (`store::find_dir`, the read-only twin of
  `intern_dir`; a folder the journal never saw ends the read at once), its own name folded with `fold_name` as at
  insert, plain b-tree equality, no collation. The fold can match a case twin's row; the node check discards it.
- **Index-served**: `operation_items_dest_name` (the standalone partial index on `dest_name_folded`) finds the rows, the
  `operations` key joins the header, and `dest_dir_id` filters. Pinned by `EXPLAIN QUERY PLAN`
  (`query::landed::tests::the_lookup_is_index_served`). A name that lands in very many folders (`index.js`) reads that
  many item rows to filter by folder; the tree's `operation_items_dest_dir` index leads with `op_id` and can't help. No
  migration: add a `(dest_dir_id, dest_name_folded)` index only if a real journal shows this read slow.
- **Bounded**: the 64 newest rows at the path. Older ones go unread, which reads the same as retention having pruned
  them.
- **Renamed after it landed** answers `NoRecord` at the new name: the read never searches for a node by itself (no index
  on it, and a rename journals no node).

## Tree summary (`src/tree/`, `src/writer/tree_summary.rs`)

The Operation log's item tree (#1033) opens any op, 2M items included, by reading a handful of rows: per (op, folder)
subtree totals in `operation_tree_dirs`, kept exact by the writer.

- **The axis** (`TreeAxis::of(kind, is_inverse)`, an exhaustive match): `Dest` for copy, move, create, archive edit;
  `Source` for trash, delete, rename, tag, and every inverse (its rows carry no dest). A row missing its axis side falls
  back to the other one (`TreeAxis::side`), so the tree may be a forest, one root per volume, and no row is ever left
  out. An inverse whose original retention pruned loses its `rolls_back_op_id`, reads as a plain `Delete` / `Move`, and
  still lands on its source side, since its rows have no dest.
- **Roles** (`unit_role`, row-pure): `Contents` (`search_only`), `Settled` (rolled back, or the op's own skip or
  failure), `NotReversible` (no inverse: a delete's), `Housekeeping` (a created-in-place DIR row of a copy or move, the
  folder a transfer made), else `Selectable`. Op-level rollbackability is applied by readers at query time, ❌ never
  stored: eligibility is written at finalize, after the rows.
- **One row per folder, ancestors included.** `(op_id, dir_id)` WITHOUT ROWID, plus
  `(op_id, parent_dir_id, name_folded)` so a folder's child folders come off the index in order. Columns:
  `parent_dir_id`, `name_folded`, `self_seq`, `child_dirs` (child rows in this op), `direct_files` (FILE rows directly
  inside), and the subtree totals `files` / `bytes` (FILE rows of both roles, `MAX(size, 0)`), `units_selectable`,
  `unit_files_selectable` / `unit_bytes_selectable` (the reversal's progress totals, as `read_rollback_progress_totals`
  counts them), `units_rolled_back`, `units_held_back`, `units_unfinished` (all over `rollback_unit` rows, housekeeping
  included), and `housekeeping_waiting` (why "Roll back the rest" still has work at 0 of 0). Per-skip-reason counts are
  NOT stored per folder; a row carries its own.
- **❌ Never write an outcome with raw SQL on an op whose summary is built**: the startup reconcile reads the summary
  instead of the rows (§ "The `rolling_back` state machine + startup reconcile"), so it would settle on the old outcome.
- **A DIR row is its own folder.** `operation_items.self_dir_id` is the folder at the row's AXIS-side path, interned by
  the writer at insert (`store::intern_child_dir`, the child of the already interned parent, so a `scheme://` root
  survives). The row counts in that folder's subtree, never its parent's, so unchecking a trashed folder subtracts
  exactly its unit, and its summary row carries `self_seq` (the lowest seq when several DIR rows share a folder). ❗ A
  same-FS move's unit owns its LANDED folder; a source-side id would never match the folder the tree hands out.
- **Maintained in the rows' own transaction.** `RecordItems` adds exactly the rows that inserted (a dropped row never
  counts); `SetItemOutcomes` reads each row's old fields by `(op_id, seq)` on the writer, takes the old contribution
  away, adds the new, and bumps `outcome_generation`. Each delta walks the dir chain once per distinct folder. A new
  folder row adds one to its parent's `child_dirs`.
- **A summary write that fails never costs a row.** The delta rolls back to its savepoint and the op's `tree_summary`
  goes NULL in the same transaction; the writer then maintains nothing for it until it's rebuilt. So does a DIR row
  whose own folder didn't intern (the row still inserts, with no `self_dir_id`). Pinned by
  `src/tree/maintenance_tests.rs` with a test-made `RAISE(ABORT)` trigger (no production fault seam).
- **Exact means equal to `summary::aggregate_op`** (test-only), the from-scratch aggregate over the op's rows in `seq`
  chunks, made of the same `read_facts_after` and `TreeDelta::into_rows` a backfill steps through. Golden fixtures with
  hand-written expected rows: `src/tree/tests.rs`.
- **Unbuilt ops and the backfill seam** (`src/tree/status.rs`): every op journaled before v6 reads `tree_summary` NULL.
  `read_tree_summary_status` answers `IndexesBuilding` (below), `Built`, `Unbuilt(OperationRunning | RollingBack)` (a
  backfill can't start: inserts don't bump the generation, and a rollback would make it restart on every batch),
  `Building(progress)` from the `BackfillRegistry`, or `Unbuilt(NotBuilt)`.
- **The backfill** (`src/tree_backfill.rs`, writer half `src/writer/backfill.rs`): on demand, the first time someone
  opens an unbuilt op's tree. Decision/Why on demand: only ops someone opens pay, and a whole-journal background pass
  stays a later option. Decision/Why outside `tree/`: it drives the writer, and the writer builds on `tree/`, so inside
  it the two would depend on each other in a circle (`module-cycles`). The same layering keeps the planner's inverse
  table (`src/rollback/action_table.rs`) and the tree's wire types (`src/tree/wire.rs`) in leaves of their own.
  - **A chunk loop the host drives.** `TreeBackfill::start(&log, op_id)` answers `TreeBackfillStart` (`Started` with the
    job, `Joined`, `Built`, `Unbuilt(reason)`, `UnknownOperation`); each `step()` reads one `seq` chunk (4,096 rows) on
    the job's own read connection into an in-memory per-folder delta and answers `Progress { done, total }`, until
    `Finished(TreeBackfillEnd)`. The desktop drives it on the blocking pool, the demo between turns of the page's event
    loop (no thread); both emit every step as `operation-log-tree-backfill` (`TreeBackfillEvent`). ❌ Never aggregate on
    the writer thread: a 2M-row read there blocks `record_items` and, through backpressure, a running copy.
  - **Pre-v6 DIR rows get their own folder on the writer.** A read connection can't intern, so a chunk holding DIR rows
    with no `self_dir_id` sends their seqs as `FillSelfDirs` (same axis side as an insert; skipped for a built op, whose
    summary placed them in their parent), then reads the chunk again. A cancelled run keeps what it filled; it's
    harmless and the rerun skips it. A DIR row still without one after the fill ends the run `Unreadable` (op stays
    unbuilt, as the insert path leaves it), since a summary would count that unit in its parent with no row to see or
    uncheck (`backfill_tests.rs`, `a_folder_row_that_cant_get_its_own_folder_leaves_the_op_unbuilt`).
  - **The result applies only if nothing moved.** `WriteTreeSummary` replaces the op's summary rows and stamps `built`
    in one transaction, only if the op exists (`Gone`: retention pruned it, so no summary row keeps its dirs alive),
    isn't built (`AlreadyBuilt`), and its `outcome_generation` still equals the value read before the first chunk
    (`Stale`: a rollback landed outcomes, so the job reads again, or stops with `Unbuilt(RollingBack)` if one is
    running). A prune that also took the op's folders mid-read ends `Gone` too, never `Unreadable`.
  - **One per op, cancelable.** `BackfillRegistry` (one per `OperationLog`, `tree_backfills()`) claims the op at start;
    a second start joins, and takes back a cancel the closing dialog asked for, so reopening it keeps the work. A cancel
    stops the job at its next step, forgetting the claim in the same lock that saw it; a finished or dropped job frees
    the op.
  - **It doesn't wait for the folder indexes**: the job reads by `(op_id, seq)` and its write queues behind
    `BuildTreeIndexes` on the writer, so `start` reads the op's own state rather than `read_tree_summary_status`, which
    puts `IndexesBuilding` first.
  - Pinned by `src/tree/backfill_tests.rs` (equal to the writer-built rows for a copy, a trash, and a same-FS move;
    axis-side own folders; cancel, join, drop, stale restart, a rollback starting, a prune, a summary broken mid-copy,
    the indexes still building, a 20,000-row run inside the two-second bar) and the demo's
    `an_old_op_backfills_its_tree_summary_and_says_so`.
- **The reconcile reads it.** A built op answers the "original settled a row" clause from its volume-root rows instead
  of an `EXISTS` over the op (§ "The `rolling_back` state machine + startup reconcile").
- **Prune and GC**: a pruned op's summary rows go first (they reference the op and its dirs), and `gc_orphan_dirs` keeps
  any dir a summary row or a `self_dir_id` names: a DIR unit's own folder is often referenced by nothing else.
- **The two item indexes are built by the writer after open, never in the ladder** (`src/store/tree_indexes.rs`).
  Decision/Why: `OperationLog::open` runs inside `setup()` on the app's main thread, before the event loop runs and the
  window can show, and these indexes are the only part of v6 that scales with the journal. So `open` queues
  `BuildTreeIndexes` on the writer right after the reconcile (whose writes block on their reply), and operations journal
  behind it through the channel's backpressure. Until both exist, `read_tree_summary_status` answers `IndexesBuilding`;
  once the build settles, the writer tells the log's `BackfillRegistry` (`settle_indexes`; `when_indexes_settled`
  answers at once if it already has, else on the writer thread after the build), and each host turns that into one
  `operation-log-tree-indexes-settled` event, so the tree reads again on it rather than polling. A build that couldn't
  finish (a full disk, a name in the way) settles too, and the tree answers `IndexesUnavailable` for the rest of the
  launch; every open queues the build again (pinned by
  `a_folder_index_build_that_cant_finish_says_so_and_runs_again_next_launch`). `IF NOT EXISTS` makes later launches a
  schema lookup. The build logs its duration at info, as every ladder step does.
- **Upgrade cost** (`src/store/migration_bench.rs`, release, a seeded 4M-row v5 journal of 1,053 MB, Apple Silicon,
  2026-11-07): the migrating open on the main thread takes 1.2 ms; the writer's index build takes 4.5 s, once; the WAL
  reaches 386 MB during it; the file grows 384 MB for good, about 96 bytes or 96 MB per million rows (half the seeded
  rows carry a dest). The `ALTER`s and the empty table are free. A journal at the 3 GB retention default holds about 11M
  rows, so its first launch after the upgrade journals about 13 s late. Rerun command and scaling:
  `docs/notes/operation-log-capture-bench.md` § 5. Measured before the indexes went files-only (below), so it's an upper
  bound: DIR rows are no longer in them.
- **The item indexes hold FILE rows only** (`WHERE entry_type = 'file'`). Decision/Why: a folder's DIR rows list as its
  child folders off the summary, so the file listing filters them out, and a filter the index can't answer reads the
  table for every row an `OFFSET` skips. The middle of a 1M-file folder took 800 ms that way and takes 15 ms index-only
  (release, Apple Silicon, `src/tree/scale_tests.rs`, 2026-11-07).

## The tree view (`src/tree/view.rs`, `wire.rs`, `layout.rs`, `read.rs`, `selection.rs`)

`query::operation_tree(conn, op_id, request, registry)` answers one window (≤ 200 rows) of an op's item tree,
statelessly: the request carries the frontend's hand toggles (expanded folder keys, the selection, the cursor key) and
an offset; the answer carries every row with everything it renders, the open rows above the window (`ancestors`), the
cursor's index, the op's tally, and the selection normalized. Both hosts answer it as `get_operation_log_tree` (the demo
with `deny_unknown_fields` on its args and on the request). Anything but a built summary (`IndexesBuilding`,
`Building { progress }` from the host's `BackfillRegistry`, `Unbuilt { reason }`) comes back with no rows.
`src/tree/layout.rs` is the flatten (where rows are); `src/tree/layout/rows.rs` builds each row (what it says).

- **Keys**: `Folder { dir_id }` (the deepest folder of a compacted chain) and `Item { seq }` (a file row). Stable across
  requests: compaction depends only on inserts, which a finished op no longer gets. A folder unit is a folder row keyed
  by its own dir; its checkbox is that folder's toggle.
- **The top**: each volume root descends while a folder holds no files and one child folder, stopping ABOVE any folder
  an item row names (`self_seq`), so a trash of one folder shows that folder as the one top row with its checkbox. One
  volume root: its descended folder is `root_path` and its listing is the top. Several: a forest, one top row per
  volume, labelled with its full path, and no `root_path`.
- **A listing**: child folders first (off the summary's child index), then files (off the item index of the op's axis),
  each by folded name in byte order, ties by id. Decision/Why byte order and not the panes' natural sort: it's the order
  the indexes hold, so a folder of 1M files windows straight off the index and never sorts. A dest-axis folder also
  lists the rows that fell back to their source side: its file query is a `UNION ALL` of the two index ranges that
  SQLite merges in order, never sorts.
- **Compaction**: a folder with no files and one child folder shares the child's row (`a/b/c`), unless either is a
  folder an item row names: a trashed `A` holding only folder `B` is two rows, since `A` is what comes back.
- **The window**: rows under an open folder = its listing + its open children's rows, summed over the expansion only;
  the first row is found by descending through those sums (O(expansion)), then rows are read forward from the listings,
  each at most `limit` at a time. An expanded key under a closed folder stays a hand toggle but counts nothing.
- **Inside one folder, an `OFFSET` is O(k)**, so past a folder's midpoint the read runs from the end (`plan_range`),
  capping the walk at half the folder. Child folders read their offset's key index-only, then keyset from it: an
  `OFFSET` over the WITHOUT ROWID summary seeks the table for every skipped row (50 ms at the middle of 100,000 child
  folders, 2 ms keyset). The cursor's position counts from the nearer end the same way.
- **Rows**: label, level, `pos_in_set` / `set_size`, `role` (`TreeRowRole`, from `unit_role`), outcome and skip reason,
  checkbox (on, off, mixed, none), a file's size, a folder's `TreeTally`, full path, and `other_end` only when the row's
  other side isn't `other_root` + its relative path (a conflict rename), never for a trash. `other_root` is read off the
  first of the op's first 64 rows with both sides. A `contents` row shows its folder unit's outcome and checkbox, never
  its own `done`. A folder with nothing listed can't unfold and says why: a folder unit on a `top_level_only` op is
  `capped` (the op held a folder of over 50,000 files: op-level, never "this folder") or `notRecorded`; anything else
  was `empty`.
- **Read-only**: an op that isn't `rollbackable` or `partiallyRolledBack` (so also one `rolling_back`) has no
  checkboxes, applied here at query time.

### The selection (`src/tree/selection.rs`)

`RollbackSelection { base: Everything | Nothing, toggles: [Folder { dir_id, on } | Item { seq, on }] }`, `null` meaning
everything. A row's decision is its own item toggle, else the nearest folder toggle up its folder chain (a folder unit's
chain starts at its own dir, any other row's at its axis folder), else the base. `Selection` is THE resolver: the view's
counts and checkboxes and the engine's per-row decision (`includes`) both go through it. Decision/Why the base is
`Everything | Nothing` and not `All | None`: the wire's `null` already means everything, so a `None` variant beside it
is one collapsed wrapper away from turning "roll back nothing" into "roll back everything".

- **Normalized on every read, never trusted from the wire**, in order: a toggle naming no summary row or no `Selectable`
  row of THIS op goes (a foreign dir id, since `dirs` is global; a `search_only`, housekeeping, settled, or unknown
  seq); an item toggle on a folder unit becomes its folder's toggle; a folder toggle strictly inside a folder unit goes
  (contents have no checkbox); a later folder toggle covers every earlier toggle inside or on it, and a later toggle of
  an item replaces an earlier one, so "nearest wins" equals "latest wins"; a toggle equal to what it inherits goes, as
  does a folder toggle over no selectable unit; past 2,000 the newest go and the answer says `toggles_capped`. The
  answer carries the normalized selection, which the frontend sends straight back.
- **Counted by algebra, never by a scan**: the toggles' folders and their ancestors form a small forest; each folder in
  it gets its selected (units, files, bytes) from its children's and its own item toggles, every folder outside it is
  all-or-nothing by its decision, and the op's totals are its volume roots'. Units and bytes are a selective reversal's
  progress totals, the rows `read_rollback_progress_totals` counts for an unfiltered one. Tri-state: `none` at zero
  selectable, else on, off, or mixed by selected against selectable.
- **The engine's decision** (`includes`): one HashMap lookup per row plus one summary read per distinct folder (cached).
  A housekeeping folder goes along only when its decision is on AND everything selectable under it is selected, since a
  folder still holding a file can't be emptied.
- Pinned by `src/tree/selection_tests.rs`, including a brute force over paths that shares no code with the resolver (200
  seeded random selections, "N of M" and every row's decision).

### Scale (`src/tree/scale_tests.rs`)

- **Structural gate, always on**: every statement the tree reads with runs under `EXPLAIN QUERY PLAN` with no table scan
  and no temp b-tree, and every interactive read (open, unfold, the start, middle, and end of a big folder, the middle
  of a folder of folders, the cursor, three "N of M" shapes, the engine's decision for 2,000 rows) keeps its SQLite VM
  steps flat between a 3,000-row and a 30,000-row journal whose opened folders stay the same size. Why steps, not ms:
  test builds run SQLite at `-O0`, and an O(op) read through an index `SEARCH` passes any plan check (a full count over
  the op's rows went 10,792 → 91,679 steps and failed it).
- **Timed, release** (`two_two_million_row_ops_answer_inside_their_budgets`, ignored; its doc comment has the command):
  a 2M-file delete (one folder of 1M files, one of 100,000 child folders) and a 2M-file folder copy, seeded in about 40
  s. Measured (Apple Silicon, 2026-11-07): open 0.2 ms, unfold 0.6, the middle of the 1M-file folder 15, its end 0.4,
  the middle of 100,000 child folders 2, the cursor in the 1M-file folder 29, "N of M" with the copied folder off 0.3,
  with three files on 0.3, with 2,000 items off 23. The engine's skip pass (its own page read and filter) over 2M rows
  for a three-file selection took 2.83 s against 2.62 s to stream the rows alone (2026-11-08): the decision is cheap,
  the stream is today's cost of any rollback (§ "Streaming + ordering"). Budgets are about three times those; the twin
  at 20,000 rows runs every time without budgets.

## Alpha UI — the "Operation log" dialog

The read API's one user-facing consumer: a menu- and shortcut-triggered soft dialog listing recent operations, newest
first, master–detail: the picked operation's item tree (§ "The tree view") with a checkbox on everything a rollback can
still take. It lives entirely in the frontend (`apps/desktop/src/lib/operation-log/`) over the read, tree, and rollback
commands, so nothing on this side changes when the dialog does. Its state, paging, tree source, typed-enum labels, and
rollback flow: `apps/desktop/src/lib/operation-log/DETAILS.md`.

**Debugging/demo quality by design** (it may become a sidebar later), so it is deliberately un-gold-plated — but i18n,
style-guide copy, and a11y basics are not optional. It wears the ALPHA badge off the `operation-log` entry in the
repo-root `feature-status.json`.

The wiring with a foot on this side:

- **The native menu item.** Command `log.operationLog` (App scope) needs the `OPERATION_LOG_ID` mappings in
  `crates/cmdr-menu/src/ids.rs` (`menu_id_to_command` + `command_id_to_menu_id`) plus its row in
  `crates/cmdr-menu/src/bar.rs` (**View menu**, after the command palette). The other places one command touches, and
  how a miss fails silently: `apps/desktop/src/lib/commands/CLAUDE.md` § Gotchas.
- **Default shortcut ⌘⌥L**, Command-then-Option in the canonical combo vocabulary rather than Apple's display order ⌥⌘
  (`apps/desktop/src/lib/shortcuts/CLAUDE.md`), so it fires through the in-app dispatch and not only via the native
  accelerator. ⌥⌘O is already `file.showInFinder`, so `L` (for "log") is the mnemonic; a collision test in
  `command-registry.test.ts` guards it.
- **The backend surface**: the two read commands (§ "Query API + search"), the tree and its backfill (§ "The tree view",
  § "Tree summary"), and `rollback_operation` with its selection. `#lib/tauri-commands/operation-log.ts` unwraps them
  for the dialog; the Debug panel calls the raw bindings instead (dev-only, bindings-import-exempt).

**Convergence with the agent log.** The dialog is the mutation half of a future unified timeline: when the in-app agent
ships, its decision log (`agent_log`) joins the same user-facing surface, and whether that merged surface is later
_labelled_ "Activity" is a UI-copy call for then. "Operation" stays the entity/row name; "action" stays reserved for the
agent spec's navigation/intent stream. The dialog is intentionally throwaway so that convergence can reshape it (likely
into a sidebar) without sunk cost.

## Retention — prune by age + size, GC dirs, reclaim

Retention runs the writer's `Prune` on startup and on a periodic timer (`retention.rs`, every 6 h), started by
`OperationLog::spawn_retention` on the runtime the host passes. The age/size limits come from a `RetentionLimitsSource`
the host reads fresh from settings each tick (`operation_log_host` over `load_operation_log_retention_limits`), so a
settings change takes effect on the next tick with no restart or applier case. Defaults: **age = forever, size = 3 GB**.
The settings contract: `operationLog.maxAge` (duration ms; `0` = forever; absent ⇒ forever) and `operationLog.maxSize`
(bytes; absent ⇒ 3 GB; `0` = unlimited). The user-facing controls are the "Operation log" settings section
(`OperationLogSection.svelte` + the `operationLog.*` entries in `settings-registry.ts`), which persist exactly these
keys — see `docs/guides/adding-a-new-setting.md` for the registry pattern.

A prune (`handle_prune`) is: **age prune** (delete whole finished ops older than the cutoff) → **size prune** (delete
the oldest whole ops until the DB fits the budget) → **dir GC** → **reclaim**.

- **Prune whole operations only.** Never orphan an item from a kept op; never leave a dangling `rolls_back_op_id` (null
  a surviving op's link to a pruned op BEFORE the delete, or the self-FK rejects it). A rolled-back pair prunes together
  by age AND by size (`prune_by_age` widens its set with each aged op's finished inverses and each aged inverse's
  original; `rollback_pair_component` does the same for the size seed), and any protected partner is excluded with its
  link nulled. Why by age too: an inverse ends after its original, so age always takes the original first, and an
  inverse with a nulled link reads as an ordinary op (listed, and past the gate's `IsARollback`), whose rollback would
  redo the undone change. Rollbacks aren't tracked as ops of their own.
- **Never prune an in-flight rollback's rows.** `prunable_ops_fragment` excludes any op in `rolling_back` (the original,
  which a live rollback streams across successive read connections) and its `rolls_back_op_id` target; the unfinished
  inverse is separately excluded by the `ended_at IS NOT NULL` gate. This closes the prune-versus-live-rollback race (§
  "The retention race it closes") without a long read transaction.
- **Size budget is measured as live bytes.** `live_size_bytes = (page_count - freelist) * page_size` — the size the file
  would have after a full vacuum — so the delete loop makes progress before pages are physically reclaimed (each delete
  grows the freelist). It stops when under budget or nothing prunable remains (everything left protected).
- **The tree's indexes cost history.** The two v6 item indexes add about 96 bytes per item row (§ "Tree summary"), so
  under the same byte budget a big journal keeps roughly a quarter fewer rows than before v6. The summary table itself
  is a few rows per folder per op, noise beside that.
- **Dir GC — the referenced-plus-ancestors closure.** Interning keeps a dir row forever, so pruning ops alone leaves a
  monotonically-growing `dirs` floor. GC iterates leaf-up: delete dirs referenced by no item, no original a compress
  packed, AND no child dir, repeat until stable — exactly the complement of the referenced-dirs-plus-their-ancestors
  closure, so a referenced dir's whole parent chain survives (path reconstruction walks it to the root).
- **Reclaim.** An age-only prune runs one **bounded** `incremental_vacuum` slice (tiered `pick_vacuum_cap`, mirroring
  `indexing/writer/maintenance.rs`) and lets the periodic timer drain the rest over ticks, never stalling the
  lossless-with-backpressure writer. A **size** prune must actually shrink the file to honor the budget, so it drains
  the ENTIRE freelist (`reclaim_fully`, ignoring the cap floor) then `wal_checkpoint(TRUNCATE)` so the truncation
  reaches the physical file (in WAL mode `incremental_vacuum`'s page-count drop otherwise lands only in the WAL).
  Importance sets `auto_vacuum = INCREMENTAL` but never calls `incremental_vacuum`; this DB must, or it grows
  unboundedly. Both slices go through `cmdr_fs::sqlite_util::run_incremental_vacuum` because `incremental_vacuum` frees
  one page per step — see the canonical gotcha in `crates/cmdr-index/src/indexing/writer/DETAILS.md` § "Gotcha —
  row-yielding pragmas".

## The crate boundary

The log is its own crate, with no `tauri` in its tree (`index-crate-isolation` guards it), so
`cargo check -p cmdr-operation-log` verifies it without building the app. Its host is the app's `operation_log_host/`,
which builds the one `OperationLog`, opens it, and passes in everything the log can't know: the data dir, the recording
switch and retention limits from settings, and the runtime retention runs on. The planner's `VolumeLookup` comes from
the write engine, whose `OperationVolumes` is its supertrait.

- **Decision: the log spawns only on what its host passes in.** Retention runs on the `Handle` its host passes in
  (`retention.rs`), the rollback planner's spawn is injected, and the writer and the flush timer are named
  `std::thread::Builder` threads (the timer because a runtime's workers can all be busy with the ops it covers). Why:
  the one pool everything shares is the host's call, as in the engine. The crate's `clippy.toml` refuses the ambient
  spawns.

- **Decision: wire types document themselves at the type, not per field.** Why: the `serde` + `specta` types
  (`OperationRow`, `OperationDetail`, `OperationItemView`, `RollbackRefusal`, `RollbackDispatch`, `SkipBreakdown`, the
  `token_enum!` enums) cross into `bindings.ts`, where every `///` lands as JSDoc. They carry `#[allow(missing_docs)]`
  with that reason, so `#![deny(missing_docs)]` holds for everything else without moving the bindings.
- **The `testing` feature** widens exactly what the app's cells reach: `OperationLog::set_journal` (`TestOperationLog`,
  and the transfer bench through `cmdr-operations`' `testing`) and `WriterJournal::writer`. The crate's own recording
  fake and its dropped-row hook stay `cfg(test)`.

### The public surface is capped

`index-crate-isolation` holds the surface to 13 root promises, 12 `OperationLog` methods, seven public modules, and 112
items in them, with no headroom: measured at the extraction, re-measured when the journal API took `OperationId`,
tightened when the test-only accessors went behind `cfg(test)`, raised for the item tree's backfill (`tree_backfills`,
and in `query` the backfill job, its four wire types, `BackfillRegistry`, `BackfillProgress`, and `UnbuiltReason`; start
and cancel live on `TreeBackfill` and the registry, not the handle), and raised for the item tree's window (§ "The tree
view"), whose request, answer, and selection vocabulary both hosts pass through, and raised for partial rollback
(`rollback_operation_with_selection`, `execute_rollback_with_selection`, `SelectionRefusal`; § "Streaming + ordering"),
and raised by two for where an item landed (`query::landed_at` and its answer `LandedAt`; § "Where an item landed"): no
other read answers by an item's DESTINATION, and the rule that keeps the answer honest (a row speaks only for the node
it recorded) sits beside the schema that stores the node, where a host reading raw rows would have to re-derive it, and
raised by one for the app's activity view (`query::operations_started_by`): a keyset feed over several initiators, which
neither the offset-paged recent feed nor the single-initiator, end-ordered search answers, and raised by one for the
waits both reversal families share (`rollback::InUseWaits`; § "An item something else holds"), raised by three for what
the runner answers about a move back that's half done and what its row keeps (`rollback::HalfMoved`, `store::FileLook`,
`store::CameHome`; § "A move back that's half done"), raised by two for what a person reads during the waits
(`ItemsInUse`, which rides the write engine's progress events, and `WaitPhase`, which of the run's three allowances a
wait comes off), raised by three for the credit a host gives an operation (`types::OperationAgent`, the writer's
`attribute_operation` and `release_attributions`; § "Which agent did it"), and raised by a method and two items for an
item a batch rename left hidden (`note_back_from_private_name` with `writer::BackFromPrivateName`, and
`rollback::HiddenItem`; § "An item that was stuck under a private name"), and raised by two methods and three items for
an editing session's entry (`record_edit_save` with `writer::EditSave`, `EditOriginal`, and `EditRecorded`, and
`note_edit_original_gone`; § "An edit is one entry per session"): no journal stays open for one, and raised by four
types for what a copy or move couldn't transfer (`types::LoggedNotTransferred`, its two item types, and
`NotTransferredReason`; § "What a job left behind"), and raised by two promises and a method for the message after a
crash (`take_interrupted` with `InterruptedOperation` and `JobNote`; § "Telling the person what a crash cut off")
(`scripts/check/checks/index-crate-isolation-ceilings.go`). `capture::IntendedRows`, a chunk of rows on its way from
intended to settled, came in without a raise: `compute_eligibility`, which nothing outside ever called, went
crate-private for it. A helper only this crate's tests call stays `#[cfg(test)]` (`OperationLogStore::conn` and
`schema_version`, `query::coverage_is_complete`), and one the engine's tests call too is `testing`-gated
(`rollback::rollback_operation`, `rollback::execute_rollback`, `store::read_inverse_op`), so the count promises nothing
to no caller. By module:

- **Root**: `OperationLog` (the handle), `OpJournal`, `OpenError`, `InterruptedOperation`, `JobNote`,
  `new_operation_id`, and the seven modules below. The handle's methods are `detached`, `open`, `set_recording`,
  `writer`, `spawn_retention`, `journal_open`, `would_journal` (whether an operation opened now would be recorded, for a
  host that lets only undoable work run unasked), `tree_backfills`, `take_interrupted`, `note_back_from_private_name`,
  `record_edit_save`, and `note_edit_original_gone`; an `OpJournal` records, notes, and finalizes its one operation.
- **`store`**: the DB path, `fold_name`, the error type, the row types, the migration ladder, and the low-level reads
  the IPC commands, the MCP tools, the dump tool, and the planner's app-side cells use.
- **`query`**: the paged history read and indexed name search behind the IPC commands and MCP tools, the item tree's
  backfill job and the registry the hosts drive (§ "Tree summary"), its window (`operation_tree`) with its wire types (§
  "The tree view"), `landed_at` with its answer (§ "Where an item landed"), and `operations_started_by`, the activity
  view's keyset feed of the agents' operations.
- **`writer`** and **`capture`**: the writer thread and the journal the write engine records through.
- **`types`**: the typed classification tokens, which cross IPC, and `OperationId` (with its `as_str`, and a
  `Borrow<str>` so an id-keyed map answers a wire row's text), which the journal API and the whole write engine take:
  `OpenOperation`, the `OperationJournal` seam, `OpJournal::op_id`, the writer's verbs (`record_items`,
  `FinalizeOperation`, `set_rollback_state`, and the rest), and the rollback entry points with `InversePlan`. Two named
  doors in: `new_operation_id()` mints one, `OperationId::from_wire` adopts text that already is one (an IPC argument, a
  row, an event's field). No blanket `From<String>`, so a volume id can't become an op id by `.into()`. Store rows and
  `OperationRow` (a wire type) stay text: the type binds through its one `ToSql` in `store/mod.rs`, and a read comes
  back through `store::op_id_at`. The `bare-operation-id` check keeps every other production id typed.
- **`rollback`**: the planner (`check_rollbackable`, `rollback_operation_with_selection`,
  `execute_rollback_with_selection`, `SelectionRefusal`, `undo_order`, the reconcile), its `RollbackRunner` /
  `VolumeLookup` seams, and the fail-safe verdicts the engine's in-flight reversals share (`verify_snapshot`,
  `SnapshotVerdict`, `ItemResult`, `SkipTally`).
- **`retention`**: the limits type and the closure shape the host passes.

## The dev bin

`cargo run -p operation-log-dump -- <operation-log.db> [limit]` opens the DB read-only and prints recent operations +
their items, decoding the typed tokens and reconstructing interned dir paths through the SAME library read functions the
app uses (`recent_operations`, `read_operation_items`, `reconstruct_dir_path`) — never a re-implementation. It depends
on this crate, not the app. Because there's no collation, a stock `sqlite3` also opens the file directly; the bin adds
the typed rendering.

## Evidence anchors

- The `dirs` NULL-parent `UNIQUE` gotcha and the IFNULL expression-index fix: verified by
  `store::tests::intern_dir_dedups_and_distinguishes_siblings` and `intern_dir_handles_the_volume_root` (2026-07,
  in-tree tests).
- Migration ladder forward/downgrade/unparseable behavior: `store::tests`
  (`forward_migration_preserves_rows_and_bumps_version`, `downgrade_is_refused_not_destroyed`,
  `unparseable_file_recreates_fresh`).
- A pre-v2 row reading as "reason not recorded" rather than a default:
  `store::tests::a_pre_migration_item_row_reads_as_no_recorded_skip_reason` (writes a row against the v1-only ladder,
  then migrates forward). Per-item reasons round-tripping, and the reversed / already-restored cases recording none:
  `planner_tests::tests::a_skipped_item_persists_the_reason_it_was_skipped` and its two siblings.
