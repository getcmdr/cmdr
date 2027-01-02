# Logging details

Depth and rationale. `CLAUDE.md` holds the must-knows; the dispatch-tree shape, the why-fern narrative, timestamp
formats, and decisions live here.

## Dispatch tree

```
root Dispatch (level Trace: pure ceiling, per-chain filters do real gating)
└── storm watchdog (storm_watch::StormGuard; § "Log-storm watchdog")
    ├── stdout chain
    │     .level(Info)                       // default; AtomicU8 below can bump to Debug
    │     .level_for("nusb", Warn) ...        // noise overrides (stdout only)
    │     .level_for(<from RUST_LOG>, ...)    // per-module overrides (stdout only)
    │     .filter(stdout-threshold AtomicU8)  // verbose-toggle gate, no rebuild; skips what RUST_LOG names
    │     .chain(io::stderr())
    └── file chain (always installed; writes nothing while advanced.maxLogStorageMb = 0)
          .level(Debug)                      // always, regardless of RUST_LOG/verbose
          .level_for("mdns_sd", Info)        // held back (below)
          .level_for("exacl", Warn)          // held back (below)
          .level_for(<PROXY_ADDRESS_LOGGERS>, Info) // held back (below)
          .chain(CoalescingWriter(LiveStorage(RotatingFile(50 MB, KeepN)))) // N = ceil(cap_mb / 50), read live
```

Per-output filtering matters because error-report bundles need debug context regardless of the dev's `RUST_LOG`. With a
single shared level you either bake terminal noise into the file (annoying for dev) or skimp on file context (bad for
error reports). Two independent chains avoid the tradeoff.

The root also drops every crate in `NEVER_LOGGED`, so no chain and no `RUST_LOG` can bring it back: `rmcp` (it logs passwords; `../mcp/DETAILS.md` § Authentication) and `jiff`. jiff logs from inside its time zone database's `OnceLock` initializer, and both formatters stamp lines through `TimeZone::system()`, which waits on that lock, so one jiff line reaching a formatter deadlocks the thread. It hung the app on its first log line on Linux (2026-11-17, `gdb`: `jiff::tz::db::db` → `fern` → `file_timestamp` → `jiff::tz::db::db`). The root filter runs before any formatter, which is why the drop lives there. jiff's `logging` feature comes from `rustic_core`, so it can't be turned off at the source. The same filter drops genai's adapter streamers (`genai::adapter::adapters::<adapter>::streamer`): they log a failed stream's raw provider body at Error, and a gateway that echoes the request's headers puts an AI key or a custom header value in it. Cmdr logs its own copy of that error, scrubbed (`ai/DETAILS.md` § Custom headers); genai's other lines still log.

`mdns_sd` stays at Info in the file: its debug output was ~60% of a bundle's lines and of the log's disk use, and a
report never ships a third-party crate's debug output anyway (next section). `exacl` stays at Warn in both chains (stdout
via `default_noise_overrides`, which `RUST_LOG=exacl=debug` still overrides): its `failx` logs one `debug` line per file
with no ACL (macOS answers ENOENT), and a 200,000-file move wrote 200,000 of them, 40.6 MB, rotating `cmdr.log` mid-run
(dev build, 2026-12-12, #1951).

`PROXY_ADDRESS_LOGGERS` (`reqwest::connect` and `hyper_util::client::legacy::connect`) stay at Info in both chains the
same way: at Debug they log the address of the proxy each connection goes through, a working one's too, so `cmdr.log`
would hold it in the clear, and `cmdr://logs` masks the host but not the port. Neither logs the proxy's password, and `rustls` logs nothing here (verified on
reqwest 0.13.5 and hyper-util 0.1.20 in the app's test build, every line down to trace, 2026-12-23). To see whether a
user's Cmdr goes through their proxy, look for `cmdr_http`'s "connecting through a proxy", which names none.

Both chains write a record's text through `dispatch.rs::message_text`, which takes every S3 app path's access key id out
(`cmdr_fs::volume::without_s3_key_ids`: `s3://AKIA…@host:443/b` → `s3://host:443/b`, #706). It runs on the whole line,
so a marked value, an unmarked one, and a frontend line all lose it, and no log site has to remember. The key id names
the account, and the local log file is attached to feedback; report redaction would hash it anyway, but the file itself
shouldn't hold it. It costs one formatted `String` per file line, which the coalescer's buffered line already paid.

## Line provenance

Every file line our own code logs carries `·` right before its target (`DEBUG ·indexing::writer  …`); a third-party
crate's line doesn't. `provenance.rs` decides it per record from `record.module_path()` (ours: `cmdr_*`, the `Cmdr`
binary, `mtp_rs`, `smb2`), and an error report ships DEBUG/TRACE only from tagged lines (`error_reporter/DETAILS.md` § "Only our
own debug output ships"). Why the module path and not the target: the file strips `cmdr_lib::` and our sites use short
custom targets (`copy`, `open_with`), so a target can't tell ours from a third-party crate's. Why tag OUR lines rather
than theirs: a line without a verdict (an older build's rotated file, a downgraded build appending) then counts as
third-party, which fails closed.

## Startup sequence

`startup::init`, called once from `lib.rs`'s `setup` right AFTER the instance lock claims the data dir, does five things
in order: resolve the log
directory, read the storage cap and the verbose toggle, install the fern tree via `dispatch::init`, sweep the legacy
`Cmdr_<timestamp>.log` files an older build left, and log the resolved state.

The order is forced. `dispatch::init` reads `RUST_LOG` and resets the stdout threshold, so the verbose default has to be
known BEFORE it runs or the first records go out at the wrong level; and this all happens before the full settings load,
which is why `settings::loader` carries `early_load_max_log_storage_mb` / `early_load_verbose_logging` at all.

**The logger starts after the instance lock, on purpose.** A second instance refused the data dir exits before it
installs the logger, so it never appends to the running app's `cmdr.log` or rotates it near 50 MB (#812). The claim logs
nothing itself: the refusal goes to stderr plus the native alert, and every other outcome comes back as an
`instance_lock::Claim` that `lib.rs` logs right after `init`. Records before `init` are no-ops (no logger yet), which is
how the few host installs above the claim have always run. The panic hook is installed first thing in `run()`, so a
panic before `init` still reaches stderr; its crash file waits for `crash_reporter::init`, as before.

Directory priority (`config::app_log_dir`): `CMDR_LOG_DIR`, then `<CMDR_DATA_DIR>/logs`, then the per-OS log dir for
the build's own identifier (`config::app_identifier`, recorded from `tauri::generate_context!()` first thing in `run()`):
`~/Library/Logs/<identifier>` on macOS, `dirs::data_local_dir()/<identifier>/logs` elsewhere, the folder Tauri's
`app_log_dir()` names. The release identifier keeps the release app at `~/Library/Logs/com.veszelovszki.cmdr`; a dev or
capture build gets its own folder. It used to hardcode the release identifier, so any other build sharing the Mac logged
into the release app's folder and rotated its files (#812, #820). The early-load helpers read settings from
`config::standalone_app_data_dir()`, which hangs off the same identifier, so they agree with Tauri's `app_data_dir`.

## What lives in `mod.rs`

- **`set_log_dir(path)` / `log_dir()`**: cache the resolved dir at logger-init; the error-report bundle builder reads it
  back.
- **`set_file_chain_installed(bool)` / `debug_log_path()`**: `init` records whether the logger (and so the file chain)
  installed, and `debug_log_path()` answers the directory's `cmdr.log` only while it did AND the live keep-count is
  non-zero, else `None`: with storage off, any `cmdr.log` on disk is older. No filesystem probe; the viewer owns
  opening the file.
  `commands/logging.rs::get_debug_log_path` exposes it over typed IPC, and because it reuses `log_dir()`, Help > View
  debug log opens whatever file the writer writes in every mode (prod, plain dev, a worktree slug, E2E).
- **`set_keep_count(n)` / `keep_count()`**: the live keep-N, set at startup and again on every cap change, and read
  by `LiveStorage` on every file write. Whether this session writes a file is `debug_log_path()` above.
- **`list_recent_log_files(dir)`**: active log files newest-first by mtime. The active-file pattern is
  `^cmdr\.log(\.\d+)?$` (case-insensitive); anything else, legacy `Cmdr_<timestamp>.log` included, is rejected.
- **`eager_prune(dir, keep_n)`**: one-shot delete of everything beyond `keep_n` newest. Used after the user lowers the
  cap so files vanish now.
- **`cleanup_legacy_log_files(dir)`**: one-shot startup sweep removing `Cmdr_<timestamp>.log` files left from the
  earlier `tauri-plugin-log` setup.
- **`warn_once(flag, msg)`** (macOS): a warning at most once per session, keyed by the caller's own `AtomicBool`, for
  defects that would recur on every event (the drag swizzles in `drag_image_detection` / `drag_image_swap`, the Dock
  menu). It lives here, in a leaf, so those modules don't import each other for it. Its lines carry the
  `cmdr_lib::logging` target, so each message names its subsystem in its own text.

## Duplicate coalescing (file chain)

The file chain's terminal writer is `coalesce::CoalescingWriter`, wrapping `RotatingFile`. It exists so a runaway loop
logging the same line thousands of times a second can't peg a core through `write` syscalls or stall other threads on
the log mutex (an incident once logged 12,700 near-identical warnings; a thread sample caught ~900 samples inside
`write`). The loop's source is fixed elsewhere (fatal storage errors stop instead of retrying); this is the general
safety net.

How it works:

- fern hands a chain-target writer one record as a run of `write` calls followed by exactly one `flush`, all under
  fern's own `Mutex<Box<dyn Write + Send>>`. So the writer buffers bytes in `pending`, and `flush` sees exactly one
  complete record with no interior locking and no cross-record interleaving. (This also means the old `MutexWriter`
  wrapper was redundant and is gone.)
- The dedup key is the record's `LEVEL target  message` bytes. Within a 1 s window, the first `BURST_THRESHOLD` (3)
  identical lines pass verbatim; further identical lines are dropped and counted. At the next window the line reappears
  tagged `[+N identical suppressed]`, so triage sees the repetition rate. Distinct lines never coalesce, so normal
  traffic loses nothing; only a genuine flood is trimmed.
- The key set is bounded (`MAX_KEYS`, 4096): on the insert path, if full, idle keys (window elapsed) are dropped, then
  cleared if still full. At worst this re-emits a line that would have been coalesced.

Why this design and not an async drain thread: synchronous, unbuffered per-record writes (fern flushes after each one;
`RotatingFile` writes straight to an unbuffered `File`) are exactly what makes the crash tail complete: every line a
crashing run logged is already on disk when the next launch bundles it. A bounded async channel would leave the most
recent lines in-process at crash time, and a flood-then-crash (the worst case for triage) would lose precisely the
lines that matter. Coalescing keeps the synchronous path and only removes redundant duplicate writes, so the crash tail
and error-report completeness are preserved while the CPU-burn lever is closed.

**The key is the EXACT line, so a variable payload defeats coalescing entirely.** `attempt=27`, a filename, or a
count makes every occurrence a distinct key, and the flood passes through untouched. The safety net catches identical
lines only; a per-event line with a varying payload has to be fixed where it's logged. Two shapes that work, both in
the tree today:

- **Per-episode instead of per-event.** The writer's SQLite busy handler tallies retries and logs ONE summary when the
  lock wait ends ("writer waited 340 ms over 27 attempts for the write lock") instead of a line per attempt. Strictly
  more diagnostic than the ladder, and bounded by episodes rather than retries. See `indexing/DETAILS.md` § "The busy
  handler logs per episode".
- **Only when the result changes.** Index enrichment runs on every listing refresh (about twice a second per pane) and
  logs only when the outcome differs from the last pass for that listing, so an idle pane is silent. See
  `indexing/read/enrichment.rs`'s `EnrichResultMemo`.

Normalizing the key (stripping digits, say) is deliberately NOT done: counts and attempt numbers are usually the whole
diagnostic, merging `moved 3 files` with `moved 4 files` would silently lose real events, and `[+N identical
suppressed]` would stop being true. Payload floods get fixed at the call site.

**Timestamp placement gotcha**: the ISO-8601 stamp is prepended by the writer at emit time, NOT in the fern `.format()`
closure. The dedup key must be timestamp-free, or two identical messages a millisecond apart would hash differently and
never coalesce. Don't move `file_timestamp()` back into the file-chain format. The on-disk line shape is
`<iso-ts> LEVEL [·]target  message`, which the error reporter's timestamp and provenance parsing read.

## Log-storm watchdog

`storm_watch.rs`. The coalescer above catches identical lines a second apart; nothing caught a line repeating at a steady
cadence for days. The `mdns-sd` multicast-join retry logged one line every 5 s for 39 hours (9,322 retries for one
bridge interface, 29.4 MB of a 143 MB log), and a human found it by reading logs (`crates/cmdr-network/DETAILS.md` has the
fix). `StormGuard` is a `log::Log` chained under the root filter and above both chains (`dispatch::guarded_root`), so it
sees every record once, after `NEVER_LOGGED` and before any formatter.

- **Keyed per call site**: module path + line from the `log::Record` (frontend lines add their `FE:` target, since they
  all come through the one bridge call). ❌ Not per target or level: a busy healthy target logs from many sites, and the
  indexer mid-scan must not trip.
- **Per-minute counts in a fixed table of atomic slots** (1,024 sites, 16 probes, ~120 KB), no lock on the per-record
  path. Minute bookkeeping runs only in the thread whose CAS on the slot's minute won, so the run fields have one writer;
  a count racing that boundary can land in the next minute, which blurs a rate by a line. Suppressed counts are exact. A
  site that finds no free slot isn't watched (its lines pass). Trace is skipped (it reaches no file), and so is the
  watchdog's own `log_storm` target.
- **Trips** when a site is steady (busiest minute ≤ 4× the quietest in the run; a wider swing restarts the run) and
  either hot (≥ 6 lines a minute) for 60 consecutive minutes, or ≥ 600 a minute for 10. A cold minute or a silent one
  ends the run.
- **Then**: ONE `WARN log_storm` naming the site (never its text) per session; one line in N passes, with N the
  last minute's rate (about one kept line a minute, recomputed every summary); every 5 minutes an `INFO` "suppressed N
  similar lines from <site> in the last 5 minutes"; and when the rate drops below 6 a minute (or the site goes quiet), a
  last "calmed down" summary and normal logging. A later storm from the same site logs an `INFO` "storming again", not
  a second warning. A storm that stops dead gets its last summary with its next line; the report reads the pending count
  directly.
- **Reports**: `report()` lists every site that tripped (site, level, rate at trip, first trip time to the minute,
  trips, suppressed lines, still going) as the manifest's `logWatch.storms`, busiest 20.

### Why these thresholds

Measured on a real 94,250-line production log (0.42–0.5x, 2026-09 to 2026-11, 1,525 logged minutes), per
`(target, message shape)` per minute, with an `awk` pass:

- Healthy bursts are high-rate and short: subtree aggregation and the scanner hit 1,500–3,000 lines a minute for two
  minutes, the event replay 125 a minute for six, and nothing healthy stayed ≥ 6 a minute for more than six
  consecutive minutes. The fast tier's 10 minutes at ≥ 600 is well past that.
- The two long runs were 5 s heartbeats: `stall_probe::writer` ran 1,452 consecutive minutes (24 hours) at 12 a minute
  with the queue idle, which is the waste the watchdog exists to flag (the probe has since learned to drop to one line
  a minute while idle). The slow tier's 60 minutes catches the `mdns-sd` shape within an hour of a 39-hour storm.
- Accepted cost: a heartbeat that keeps full 5 s resolution through more than an hour of continuous work trips too.
  Sampling still keeps one beat a minute plus the counts, which shows a stall fine.
- The steadiness ratio is what keeps work-driven lines out: their rate follows the work (file sizes, directory shapes)
  and swings far more than 4× across an hour, while a timer or a retry loop doesn't.

### Cost

About 45 ns per record, single-threaded (`storm_watch_per_record_cost`: 5,000,000 records over 64 sites, release build,
M1 Max with CI jobs running beside it, 2026-12-04: 43–48 ns over six runs, one outlier at 69; the same records into a
null logger cost 1 ns). That's one FNV-1a pass over the module path, a slot probe, a clock read, and a few relaxed
atomics. The file chain's formatting and write cost microseconds per line, so the watchdog is noise beside it. Measure
again with `cargo nextest run -p cmdr storm_watch_per_record_cost --run-ignored only --release --no-capture`.

**`log_error!` passes its own module and line** (`LogSite`), and `report_error` builds the record by
hand with them; without that, every error-level site in the app would be ONE call site, `report_error`'s. Its debug
backtrace record (`logging::BACKTRACE_TARGET`) isn't a site: it's kept or dropped with the error line before it
on the same thread (a thread-local verdict), so a storming error site doesn't keep writing every backtrace.

### Third-party error counts

The same guard counts `error`-level records whose module isn't ours (`provenance::is_own_module`), per target, in a
64-slot table (overflow and a report's tail past 49 fold into `<other>`): the manifest's `logWatch.thirdPartyErrors`.
❌ Never their text: a third-party line has no `LogPrivate` markers, so its words can hold a path or a server's answer.
Names that aren't code-shaped (`[A-Za-z0-9_:.-]`, ≤ 120 chars) become `<other>`, failing closed. Counting opens no
report window and triggers no auto-send: Flow B listens to `log_error!`, which third-party crates never call.

## `log_error!`

`log_error.rs` holds the macro and `report_error` behind it: the error record, its backtrace as a debug record, then
the word to the one listener (`listen_for_errors`). **Decision: the listener is handed in.** `lib.rs` connects the error
reporter's auto-dispatcher, so logging an error needs nothing above `logging`. An error before that is in the log all
the same (`early_error_tests.rs`). When to use the macro: `../error_reporter/DETAILS.md` § "Convention".

### Error signatures

`signature.rs` gives each error an `ErrorSignature`: `e_` plus the first 10 hex characters of
`SHA-256(target, NUL, template)`. An automatic report sends the ones it holds (`../error_reporter/DETAILS.md` § "Daily
limits"). The template is the message as it stands in the source, `couldn't open {path}`.

**It can't be worked back to a path or a name, because neither ever goes in.** A hash alone wouldn't do: anyone could
hash paths and compare. Each constructor takes only what's constant in our public source:

- **`of_template`**: two `&'static str`s. `log_error!` takes the template as a `$template:literal`, the text before
  `format!` fills it in, and binds the target to a `&'static str`, so a target built at run time doesn't compile.
- **`of_panic`**: file and line, for a survived panic. Only files under `apps/` or `crates/`, as the compiler writes our
  own; a dependency's place is an absolute path on the build machine, so it goes unsigned. The line moves with edits
  above it, so a panic can get a new signature with a release.
- **`of_frontend`**: signed only when the category AND the template are in `src/lib/logging/error-templates.json`, which
  is compiled in and holds the string literals of the frontend's own source. LogTape's `rawMessage` is no proof:
  `` log.error(`Couldn't open ${path}`) `` arrives rendered. Such a line isn't in the list, so it goes unsigned, and so
  does a variable, a concatenation, a tagged template, or a console bridge. `error-templates.test.ts` pins the list to
  the source; behind it, a line is unsigned, never wrong.

**Lines from the crates** come through hooks, since a crate can't reach `log_error!`: `cmdr-tools`' own `log_error!`,
`report_error!` in `cmdr-agent` and `cmdr-drives`, and `report_bug!` in `cmdr-state-recovery`. Each hands its literal
over beside the message, so it's signed by its own words, not by the line that forwards it. `cmdr-operations` and
`cmdr-index` hand over typed facts, which the app words with `log_error!`.

**What goes unsigned**: a template that opens with a placeholder (`{message}`, `{what} failed: {error}`), since it leaves
what broke to be filled in, and the frontend's catch-alls (uncaught errors, the pane, dialog, and window boundaries).
Signed, each would make many bugs one kind, and a new one could lose its only report to that kind's daily limit. The
server takes an unsigned error as possibly new. So open an error line with what broke, in words.

Known limits: a reworded message or a renamed target is a new kind, and one line with two causes
(`Couldn't copy: {error}`) is one kind. Split the line when that hides something. ❗ Changing the hash itself gives every
error in the field a new signature; the pinned values in `signature_tests.rs` go red.

### Backtrace capture

Every `log_error!` call captures a backtrace (`CallStack`, `call_stack.rs`) and emits
it as a **separate debug-level record** under `cmdr_lib::error_reporter::backtrace`.
The fern dispatch tree pins the file chain at Debug regardless of `RUST_LOG`/verbose, so
the backtrace always lands in the log file (and therefore in error report bundles). The
stdout chain's Info default drops it on the floor, keeping the terminal clean. The
error-level message stays a single readable line (pre-fix-* code emitted backtrace as
continuation lines on the error record itself, which spammed the terminal even when no
report was being built). The bundle's record-aware window trim associates lines without a
parseable leading ISO-8601 timestamp with their preceding header, so retained backtrace continuation lines survive
into Flow B reports intact. The redactor scrubs build-machine paths embedded in the symbol
metadata via the same `redact_line` pass every other log line gets.

The automatic manifest note carries the first error's category and redacted, capped message. The trace stays in the
log file, where the bundle's report-scoped redactor handles every line. Bundle manifests stay terse, and triage gets the call site without
wiring stack capture into each error site individually.

The capture ignores `RUST_BACKTRACE`. This is intentional: error report bundles
need stack context regardless of the user's env.

**In a shipped Mac app the record comes later, from the `stack-namer` thread.** Naming a stripped build's frames takes
about 0.1 s (`../own_frames/DETAILS.md`), too long for the thread that hit the error, so that one only walks its stack.
The thread names everything waiting in one pass, and past 32 waiting stacks a record keeps its bare addresses. The
`StackNamer` belongs to the storm guard, which every record passes: a stack whose error line it dropped never gets that
far.

## Why fern

`tauri-plugin-log` is one-shot, owns the global `log` facade, and routes everything through a single shared level.
Per-target levels would have required patching the plugin or shipping two loggers. fern gives a tree of independent
dispatches with their own levels and filters, behind which our `RotatingFile` writes `cmdr.log` and its siblings
(`cmdr.log.1`, `cmdr.log.2`, …); `list_recent_log_files` sorts by mtime so the live file is first.

## Rotation

`rotating_file.rs`. Rotation runs on `flush`, after the record that reached 50 MB: fern ends every record with one
flush, so a record is never split across files. It removes `cmdr.log.N`, shifts each `.n` to `.n+1`, renames
`cmdr.log` to `.1`, and lets the next write create a fresh `cmdr.log`.

- **It never remembers which siblings exist.** Another Cmdr process can log into the same directory, and `eager_prune`
  and the user delete files in it, so every step renames over whatever is there (`rename(2)` replaces atomically) and
  treats a missing file as nothing to move. `file-rotate`, which this replaced, listed the siblings once at startup and
  asserted they hadn't changed; when another process had rotated meanwhile, the assertion panicked the thread that was
  logging, which was the drive index writer (CRASH-EC4QS, 0.51.0; that bundle shows two processes' heartbeats
  interleaved in one `cmdr.log`). Pinned by `a_sibling_created_behind_its_back_is_rotated_over_instead_of_panicking`.
- **It only rotates the file it holds.** Each process keeps its own byte counter, so when two share the directory, the
  first to reach 50 MB rotates, and the other's open handle now points at `cmdr.log.1`. Before rotating, the writer
  compares its handle's `FileId` (`FileId::of_open`) with the one at `cmdr.log` (`FileId::read_at`); when they differ,
  or `cmdr.log` is gone, it drops its handle and the next write opens `cmdr.log` fresh, with no rename. Without this, the
  late process renamed the other's live file to `.1` and each then sat in its own file, `.1` often the newer (#812,
  ERR-YCZXP). Both ids come through a handle because Windows keeps a file's id there, never in `Metadata`: comparing two
  `metadata()` reads answered "can't tell" on Windows, so the check passed and the late writer renamed the live file
  away (#1422). An id neither read can give (a filesystem without one) keeps the single-process behavior. One id read
  per 50 MB. Pinned by `a_writer_rotated_away_by_another_reopens_the_live_file_instead_of_renaming_it` and its
  no-live-file sibling.
- **A rename of the open file works on Windows** because std opens every file with `FILE_SHARE_DELETE`. Another
  program holding `cmdr.log` without delete sharing still blocks the rename; that rotation fails and retries after
  another 50 MB (below).
- **Failure is an `io::Error`, never a panic.** fern reports it on stderr and the record is lost, nothing else. A
  rotation that fails (a read-only directory, say) is retried only after another 50 MB, so a broken directory doesn't
  cost a rename attempt per line.
- **The size counter starts from the file's size at open**, so a restart resumes the current file rather than
  rotating early or overshooting.

## Manifest snapshot

`init` records the resolved stdout default + per-module overrides into `log_level_overrides::record` (`log_level_overrides.rs`) so
the bundle's `logLevels` field shows triagers what could have been logged. The file chain's `Debug` is hard-coded in the
manifest: the dispatch tree is the single source of truth, and a triager seeing `fileChain: "debug"` should match this.

## Verbose toggle (`developer.verboseLogging`)

Wired through `commands/logging.rs::set_log_level`, which calls `dispatch::set_stdout_threshold(Debug | Info)`. A single
AtomicU8 packed with `log::LevelFilter`'s integer value; fern reads it via a `.filter(...)` closure on every record, so
the toggle takes effect mid-stream without rebuilding the dispatch (no records lost during the swap). The file chain
ignores it (stays Debug whenever log storage is enabled). `RUST_LOG` sets the startup stdout threshold; the toggle takes
over at runtime if clicked.

A module `RUST_LOG` names keeps its own level whatever the threshold says. fern drops a record that fails the level OR
the filter, so the filter has to let named modules through (`stdout_chain`), or `RUST_LOG=<module>=debug,info` prints no
debug line at all.

## Cap = 0 (log storage disabled)

The file chain stays installed; `LiveStorage` (`live_storage.rs`) drops its rotator, closing `cmdr.log`, and accepts
lines into nothing. stdout and the verbose toggle still work. The error reporter produces a bundle with empty `logs/`;
upload still goes through, just less useful. The settings UI says so.

## Cap changes at runtime

**Decision**: every cap change applies live, `0 ↔ non-zero` included. **Why**: the settings contract says every setting
applies without a restart (#1251). The chain is built once, so the sink under `CoalescingWriter` reads the live
keep-count on every write, one atomic load: `0` closes the file, off → on reopens `cmdr.log` (appending), and any other
change resizes the rotator from its next rotation on (`RotatingFile::set_rotated_keep`). A dispatch rebuild was the
other way, rejected because it drops records mid-swap.

`set_max_log_storage_mb` updates the count, then `eager_prune(dir, n)` deletes excess archived files immediately so
the user sees the change; the resized rotator keeps them from coming back. `eager_prune(dir, 0)` (storage turned off)
deletes the live `cmdr.log` too, and the next line closes the sink's handle to it.

## Timestamp formats

- **Stdout chain**: `HH:MM:SS.mmm` (terse; devs reading the live terminal know the date). The rest of that line's shape
  is § "Terminal target column".
- **File chain**: `YYYY-MM-DDTHH:MM:SS.mmm±HH:MM` (ISO 8601 with millisecond precision and timezone offset). The file
  ships to triage, where bare `HH:MM:SS.mmm` is impossible to correlate; the error reporter's Flow B bundle parses this
  stamp to line-trim by timestamp. The bytes come from `timestamps::log_file_stamp` (one owner for every stamp Cmdr
  writes), and `error_reporter::tail_walker::parse_leading_iso8601` reads them back; its tests pin the pair byte for
  byte, so change both or neither. Tests write log lines through `dispatch::file_timestamp_at`, never a hand-rolled
  format.

## Terminal target column

`target_style.rs` styles the target on the terminal chain only. A startup log is dozens of lines from a dozen
subsystems, and a dev scanning it is looking for one of them; an unpadded, uniformly white target makes that a read
rather than a glance.

- **Head and tail**: the target splits at its first `::`, so `cmdr_index::indexing::watch::watcher` is the head
  `cmdr_index` plus the tail `::indexing::watch::watcher`. The head is padded to `HEAD_WIDTH` (14, matching
  `crash_reporter`, the longest head in the tree) and colored; the tail follows in gray. A longer head overflows rather
  than being truncated: one misaligned line beats an unrecognizable subsystem name. The two spaces before the message
  stay, so a headless target puts its message two columns past the padding.
- **Stable color**: FNV-1a over the head, modulo a 16-entry palette, so `logging` is the same color in every run, on
  every machine, and in a colleague's paste. ❌ Not `DefaultHasher`: std promises nothing about its output across
  releases, and a Rust upgrade silently repainting every subsystem defeats the point. Sixteen buckets against ~20
  subsystems means a few pairs share a color (`logging` / `downloads` today); the names still differ, and widening the
  palette would only add hues too close to tell apart.
- **Palette**: 256-color mid-tones, no reds, yellows, or greens. Two reasons: the extremes vanish on one background or
  the other, and those three hues are the level colors sitting one column to the left, where a head that borrows one
  reads as a level at a glance.
- **When ANSI is emitted**: `color_enabled()` runs once at startup (a syscall, and stderr can't become a terminal
  mid-run) and delegates to `resolve_color`, which takes the environment as arguments so it's testable: `NO_COLOR`
  non-empty wins and turns color off; then the first of `CLICOLOR_FORCE` / `FORCE_COLOR` that's set decides (`0` off,
  anything else on); otherwise `stderr().is_terminal()`. `write_terminal_line` substitutes empty strings for every
  sequence when it's off, so plain text keeps the padding.
- **`is_terminal()` alone is wrong here, and the wrapper is why the force var exists.** The Tauri CLI spawns the dev
  app with a piped stderr and forwards the bytes to its own, so from inside the app a real terminal and `2> log.txt`
  are indistinguishable, and `pnpm dev` in a terminal would never colorize. `tauri-wrapper.ts` sets `CLICOLOR_FORCE=1`
  when its own stderr is a TTY: it's the last process in the chain that can still see the truth, and it's the same move
  the Tauri CLI itself makes when it hands cargo `--color always`. Stderr, not stdout, because that's the stream the
  app's log lines come out on, so `pnpm dev > log.txt` correctly keeps its colors. (Verified 2026-09-07 against
  `tauri-cli` 2.11.4: `tauri dev --runner <probe>` under a pty reports a piped stderr, and a run with the two
  streams redirected separately shows the child's stderr arriving on the CLI's stderr.)
- **No allocation**: the padding and the sequences go through `format_args!` as separate arguments, so the width applies
  to the head alone (a pre-assembled colored string would count the escape bytes as width) and nothing is built on the
  log path.
- **Test seam**: `build_dispatch_for_test` takes the `color` flag and calls the same `write_terminal_line` the real
  chain does, so the tests assert the format that ships. A test runner's stderr is a pipe, so calling `color_enabled()`
  there would always answer false and the colored path would go uncovered.

## RAM gauge (`CMDR_LOG_RAM_USE`)

Opt-in debug aid in `ram_gauge.rs`: with `CMDR_LOG_RAM_USE` set to a truthy value (`1`/`true`/`yes`/`on`), every log
line carries the process's current memory use right after the level, on both chains:

```
2026-07-16T22:56:21.829+02:00 DEBUG (374 MB) ·smb2::client::tree  tree: fs_info done, total=...
```

The point is a memory timeline: the inline number tells you which operation coincided with a jump. It answers *when and
near what*, not *what allocated* (for that, Instruments or a heap profiler). It rides the logger, so it works in dev,
E2E, and prod builds identically.

- **Metric**: `phys_footprint` of the Rust process via `crate::process_memory` (the shared Mach-`task_info` reader the
  indexing watchdog also uses; see that module for why `phys_footprint`, not RSS). Cmdr is multi-process (Tauri), so
  this is the backend only, not the WebView helper processes: "backend RAM," not "total Cmdr RAM."
- **Cost**: a background OS thread (named `ram-gauge`, plain `std::thread` so it runs before the async runtime exists)
  samples every 100 ms into an `AtomicU64`. The format closures do one Relaxed load per line, no syscall on the log
  path. `init()` (called from `dispatch::init`) reads the env flag once and spawns the sampler only when enabled and
  only once (a `STARTED` swap-guard). When the flag is unset, `tag()` returns an empty `String` (no allocation).
- **Format**: `MB` below 1 GiB, else `GB` with two decimals (binary units, matching the watchdog's `gb()`/`mb()`).
  `?? MB` before the first sample lands (primed synchronously in `init`, so only a theoretical window).
- **Dedup interaction**: the file chain keys its flood-coalescing on the line text (`coalesce.rs`). With the gauge ON,
  the per-line RAM number varies, so identical messages no longer collapse to one key. Accepted because (a) the flag is
  an explicit debug opt-in, off in normal runs where dedup is fully intact, and (b) 100 ms sampling caps distinct values
  to ~10 per one-second window, so a tight loop still collapses from thousands of writes to a few dozen, not thousands.

## Decisions

- **fern over a custom logger**: a from-scratch `log::Log` impl is ~150 LOC plus ~100 of tests; fern gives battle-tested
  record routing and the formatter abstraction for ~free, with a tiny dep (`log` only).
- **A hand-rolled rotating writer over `file-rotate`**: the crate's cached sibling list and its `assert!`s turned a
  directory another process had touched into a panic on whichever thread logged (CRASH-EC4QS), and it had no release
  after 2025-02. Ours is ~100 lines with no state about the directory to go stale. We don't need what the crate added
  beyond that (compression, timestamp suffixes).
- **AtomicU8 for the verbose toggle, not a dispatch rebuild**: rebuilding briefly drops records (old logger gone, new
  one not yet installed), the wrong tradeoff for a user-facing toggle. The atomic costs one Relaxed load per record.
- **Stdout chain chains stderr, not stdout**: devs who pipe stdout for parsing don't get logs in their pipe.
