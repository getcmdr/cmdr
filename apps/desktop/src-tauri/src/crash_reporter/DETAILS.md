# Crash reporter: details

Depth and rationale. `CLAUDE.md` holds the must-knows that prevent silent breakage; this file holds the crash-file
lifecycle and the exact payload catalog.

## Two delivery paths, sorted by survival

A panic can kill the app or not, and the hook fires identically either way: at panic
*initiation*, before unwinding, where nothing yet knows which it will be. So we don't
classify. We run both paths and let time do the sorting.

- **Disk → next launch.** The hook writes `crash-report.json` synchronously. For a fatal
  panic this is the only thing that outlives the process, so it goes first and it's
  unchanged: no thread spawn, no logging, no network in front of it.
- **Courier → this session.** The hook then hands a `PanicNotice` to a short-lived thread
  (`panic_courier.rs`) that logs the panic (error line + the panicking thread's backtrace
  as a debug record) through `logging::report_error`, the function behind `log_error!`, which
  tells `error_reporter::auto_dispatcher::on_error_logged`. That opens a Flow B window, which
  fires 60 s ± 10 s later.

**The debounce IS the fatal/non-fatal test.** A panic that kills the app kills it in
milliseconds, so the flush task is dropped and nothing ships in-session; the crash file
covers it at the next launch. A panic the app survives is still there 60 s later, so it
ships. No thread-name sniffing, no survival timer of our own, and no way for the two to
disagree about which case they're in.

### Why the courier, and not a call from the hook

Two independent reasons, either of which is fatal on its own:

1. **A panic raised inside a panic hook aborts the process**, and `catch_unwind` in the
   hook cannot stop it. `std::panicking` flips a thread-local `in_panic_hook` bit around
   the hook call; the next `panic!` on that thread returns
   `panic_count::MustAbort::PanicInHook` and calls `abort()` *before* unwinding starts, so
   there is nothing to catch (verified by reading `std::panicking` in the Rust 1.97.1
   source, 2026-08-23). Calling `log` or the dispatcher inline
   would mean a bug in the reporting path turns a survivable panic into a hard crash: the
   exact opposite of the point.
2. **A `std::sync::Mutex` the panicking thread already holds would self-deadlock.** The
   hook runs before unwinding, so the panicking thread still owns every guard it held.
   `log`'s internals and the dispatcher's `STATE` are both mutexes; re-locking one on the
   same thread hangs the app forever, and no poison recovery helps (there's no poison yet).

On a second thread both problems evaporate: a fresh panic count means `catch_unwind`
behaves normally, and lock contention is a wait of microseconds until the panicking thread
unwinds and drops its guards. The courier's whole body sits inside that `catch_unwind`.

### Rate limiting and reentrancy

One courier at a time (`COURIER_RUNNING`). That single flag is also the reentrancy guard:
if the courier itself panics, the hook re-enters `notify` **on the courier's own thread**
and finds the flag set, so there's no runaway. A panic storm costs one short-lived thread
at a time, and each courier's log line goes through the log coalescer. `Builder::spawn` is
used rather than `thread::spawn` because it reports failure as an `Err` instead of
panicking, which inside the hook would abort.

### What in-session delivery does and doesn't change about privacy

Nothing new leaves the machine, and nothing leaves it sooner than the user agreed to:

- The send is `on_error_logged`'s call, and it returns on the `updates.errorReports`
  opt-in check before touching the dispatcher state. Opt-in off means the panic is logged
  locally and that's all.
- The payload is the Flow B log-tail bundle that already ships, and Flow B bundles already
  carry Rust backtraces (`log_error!` emits one per error). The courier's headline is
  ``Panic on thread `<name>` (CRASH-XXXXX): <message>`` with the same sanitized message and thread
  name the crash file holds, so the in-session copy can't be less redacted than the file; the
  report pass then redacts that log line with the report's context.
- A user who opted into crash reports but not error reports sees exactly today's behavior.

### Told once, not twice: `reported_in_session`

A user with **both** opt-ins on used to hear about the same survived panic twice: an error
report in-session, then a crash dialog at the next launch. Telling someone the same thing
twice spends trust and buys nothing, so the second one is now suppressed.

`survival::record_in_session_delivery` stamps `reported_in_session = true` on the pending
crash file, and `process_pending_crash` deletes a stamped report at the next launch instead
of offering it. Deleted in the BACKEND, not hidden in the frontend, so a report nobody will
ever be offered can't linger on disk.

**The stamping seam is the whole design**: `auto_dispatcher::flush`'s `upload(...) => Ok(_)`
arm, and nowhere else. It means DELIVERED, never ATTEMPTED, and every way the delivery can
fall short leaves the report unstamped and therefore still offered:

- **Opted out of error reports.** `on_error_logged` returns on the `ENABLED` gate before any
  window exists, so `flush` can never run. A crash-reports-only user is untouched by this
  whole mechanism and still gets their dialog, which
  `the_opt_out_gate_means_a_crash_file_can_never_be_stamped_as_reported` pins.
- **The app died inside the 60 s window.** The flush task goes with the process (that
  non-flush is deliberate; `error_reporter/CLAUDE.md`), so nothing is stamped and the next
  launch offers the report. This is the same signal that already sorts fatal from survived.
- **The upload failed.** No network, or the server refused: the `Err` arm doesn't stamp.

**Which panic gets stamped, under keep-first.** The stamp goes on whatever report is pending,
which is the SESSION'S FIRST panic, not necessarily the one whose courier opened the window.
That's still correct: a Flow B bundle is a log-tail bundle, and the courier logs every panic,
first or not, so a bundle uploaded after panic #1 was logged carries panic #1. The report of
the panic that actually shipped is the one being dropped. The assumption worth naming is the
tail's bound: a panic could in principle scroll out of the log tail before the flush, in
which case the stamp would drop a report whose panic didn't make the bundle. The window is at
most ~70 s, so this needs a genuine logging storm; nothing else in the design depends on it.

`reported_in_session` never carries information off the machine: a stamped report is deleted
rather than uploaded, so every report that IS uploaded carries `false`.

## App fate: what the next-launch dialog is allowed to claim

`CrashReport.app_fate` records whether the app outlived what the report describes. Without
it the dialog opened every pending report with "Cmdr quit unexpectedly last time", which a
survived background panic makes false: the user quit the app themselves.

Four states, `#[serde(default)]` so an older crash file still parses:

- **`unknown`** (the default): written by a build that didn't record a fate. Claims
  nothing. This is why it's a tri-state and not a `survived: bool` — a bool's `false`
  default would assert "the app quit" about every crash file already on disk.
- **`unconfirmed`**: what the panic hook writes, since it runs at panic *initiation*.
  Transient and on-disk only; the frontend never sees it.
- **`ended`**: the app went away. The signal path writes it directly (SIGSEGV/SIGBUS/
  SIGABRT are unrecoverable and we're reading the raw file from the NEXT launch).
- **`kept_running`**: the app was seen alive after the panic.

The four camelCase serialized names are an api-server contract, not just a local enum: the ingest endpoint validates
`appFate` against exactly this set and stores it in `crash_reports.app_fate`, where the nightly crash email ranks a
real crash apart from a panic the app walked away from. Rename a variant and every report 400s, so a rename lands in
`apps/api-server/src/telemetry/telemetry.ts` in the same change (`apps/api-server/src/telemetry/DETAILS.md` § Crash
reports).

### Two seams record survival, and neither can lie the other way

Both call `survival::confirm_survival`, which only ever moves `unconfirmed` →
`kept_running`. Recording the same fact twice is the normal case in a session that panics
and is then quit, so the guard matters more than the ordering.

- **The watchdog's timer.** `survival::arm`, called from the hook, parks a thread for
  `SURVIVAL_PROOF_DELAY` (10 s). The thread reaching its second line IS the proof: a panic
  that took the app down took the thread with it. Keep-first means at most one watchdog per
  session, so this costs one sleeping thread only in a session that actually panicked.
- **The quit path.** `app_lifecycle.rs`'s `ExitRequested` arm and its `on_os_quit` (macOS's
  own quits) call `crash_reporter::note_app_still_running()`. An app alive enough to be asked to quit
  outlived its panic, and this covers the user who quits inside the timer's window. It's
  two loads and out unless this session wrote a crash file.

These rather than `RunEvent::Exit` on purpose: they fire only for real quit
requests (⌘Q, the Dock, `AppHandle::exit`, a restart), never as part of a panic's teardown.
Marking there is still true when the quit gate holds the exit and the user picks "Keep
working" — the app is, if anything, even more alive.

### Absence of a mark is what means "ended"

Nothing writes `ended` for a panic. `process_pending_crash` infers it at the next launch
from a report still sitting at `unconfirmed`, because a living process had ten seconds and
its whole quit path to say otherwise. That inference is the reason the timer only has to be
*unambiguous*, not long, and the reason it must never fire early: calling a fatal panic a
survival is the one direction of wrongness the dialog copy can't absorb. The residual
false-`ended` window is a survived panic followed within 10 s by a force-quit or power
loss, where "quit unexpectedly" is literally true anyway.

The frontend maps the settled fate to one of three body strings in
`src/lib/crash-reporter/crash-copy.ts`, defaulting anything unsettled to the sentence that
stays true either way.

### Panics before the hook exists

`install_panic_hook` runs at the top of `run()`, so it covers all of startup. It still
can't write a file until `init` sets `CRASH_PATH` (the data dir isn't resolved before
Tauri's `setup`), and the logger isn't up that early either, so a panic in the first few
milliseconds of `run()` reaches stderr only. Everything after `logging::startup::init()`
is logged; everything after `crash_reporter::init` is also written to disk. An unresolvable data dir costs the crash
FILE, never the hook.

### The one exemption: `contain_panics`

`crash_reporter::contain_panics(|| …)` (`contain.rs`) runs a closure with its panic caught
and kept out of BOTH delivery paths. It exists for exactly one caller class: a foreign
parser that panics on untrusted input as a matter of course. `pdf-extract` carries about
100 `unwrap` / `expect` / `panic!` sites (counted in its `src/lib.rs` at 0.12.0) and meets
arbitrary user files through `inspect_file`; without the seam, one malformed PDF is one
crash report, and a folder of them is a flood of reports about a library we don't own.

Mechanism: a `thread_local! CONTAINED: Cell<bool>` set for the extent of the closure
(restored to its previous value on the way out, so nesting can't unmark a caller),
`catch_unwind(AssertUnwindSafe(f))`, `None` on a panic. The hook reads the mark FIRST and,
when set, logs one `warn` line and returns before the crash file, the watchdog, the courier,
and the default hook's stderr line. A thread-local read cannot panic, so the hook's own rule
holds; the `warn` goes through `log` from the hook's thread, which the reporting path avoids
because `log` might be what panicked, an argument that doesn't apply to a parser call we
chose to wrap.

**The `warn` line is a fixed sentence plus the sanitized thread name, never the panic message.**
`cmdr.log` rides error reports, and a foreign parser's `expect` formats the object it choked
on into its message: for `pdf-extract` that is bytes of the user's PDF (an object dump, a
string from the document). The crash-report sanitizer strips paths, not that, so the message
is withheld rather than sanitized (`contained_panic_warning`, pinned in `contain_tests.rs`).

The mark is per thread and per closure: a panic on any other thread during the closure, or
on the same thread right after it, is reported in full (pinned in `contain_tests.rs`). The
caller wraps ONLY the foreign calls, never its own shapers around them, so a bug in our code
keeps reporting.

Testing the hook path: the panic hook is process-wide, so `contain_tests.rs` serializes every
test that installs one behind a `static Mutex`, scopes each installed hook to the installing
thread, and joins the courier a reported panic detached (`panic_courier::join_last_courier_for_test`)
before releasing the lock. Plain `cargo test` (one process, parallel threads) fails without
all three; nextest never sees the race, so a test green only under nextest is the symptom.

## Crash file lifecycle

1. App crashes; the panic hook writes `crash-report.json`, or the signal handler (Windows: the exception filter) writes
   its async-signal-safe `crash-report.raw` artifact.
2. Next launch: `check_pending_crash_report` finds the file, parses it defensively (discards if corrupt), and runs the
   common delivery transform before anything reaches the frontend.
3. If `updates.crashReports` is `true` and it's not a crash loop: auto-send and show a toast.
4. Otherwise: show a dialog letting the user inspect and choose to send or dismiss. Radical transparency: the dialog
   shows the exact JSON payload before sending.
5. Send returns only that preview's `shortId` and optional explicitly attached email. `pending_delivery.rs` reloads the
   pending file, rejects an id mismatch, claims the file, transforms the backend-owned report, uploads it, and deletes
   the claim. The same module owns dismissal, which deletes without sending.
6. Under a managed `DisableCrashAndErrorReports`, step 2 discards the pending file (the dismissal helper, which can't
   reach a claim) and answers `None`, so nothing is offered: the person couldn't send it, and the offer would return
   every launch. A send that races a newly arrived policy refuses with `BlockedByPolicy` BEFORE the claim, leaving the
   file in place for the next launch to discard. Capture (hook, handler, next-launch assembly) never reads the policy:
   it locks and talks to `cfprefsd`, neither of which is safe in a dying process.
7. `activeSettings` carries the EFFECTIVE `aiProvider` (the organization's locks over the stored value, through
   `managed_policy::overlay`), as the heartbeat's config shape does. It's computed once at startup
   (`active_settings_from`, in `init`), never in the hook or handler, for the same reason as step 6.

### Released-build gates

The release workflow invokes Tauri's release build with the desktop crate's default feature set. That means shipped
builds have `debug_assertions = false` and do not compile with `playwright-e2e`. On an ordinary installed launch they
therefore use the production endpoint and can send, subject to the crash-report setting and crash-loop dialog gate; an
explicit runtime `CI` variable still suppresses network. Debug builds capture and preview but skip crash upload, and E2E
builds skip it too. A skipped send answers `CrashSendOutcome::KeptUnsent`, ❌ never the `Sent` a landed upload
answers: the report moves out of the pending slot to `crash-report.unsent.<id>.json` (kept, and not offered again), and
the frontend says it stayed on this computer (`#lib/crash-reporter/kept-unsent-toast.ts`). Regression anchor: the
real-Windows check of 2026-12-07 saw a dev build toast "Crash report sent" and delete the unsent file. A release build
reaches the same answer only under `CI`; a failed upload there throws and puts the report back. Error reports
intentionally differ: debug builds upload to localhost for developer testing, while CI
and E2E skip network. Manual error-report preview and debug save use the same `build_bundle` privacy path as upload.
These are reporter gates, not release-pipeline behavior.

## What we send

- Full symbolicated backtrace, report-scope-redacted before preview or upload.
- Exception type + signal, faulting address (signal path: in `osException`).
- App version, OS name (`os`: `macos` / `windows` / `linux`) and version, CPU architecture. A crash file from before `os` reads as this machine's OS.
- App uptime, thread count.
- Panic message (`panicMessage`) and thread name (`threadName`). The hook stores them through `sanitize_panic_message`
  / `sanitize_thread_name` (the shared `crate::redact` pipeline, then a 2,000-char / 100-char cap; a byte-index cut
  would panic inside the hook). The thread name is `std`'s, else the OS's (`report_thread_name`, via
  `platform::os_thread_name`: `pthread_getname_np` on macOS and Linux, `None` on Windows), so a panic on a thread Rust
  didn't name (a dispatch queue's worker carries its label) still says
  where it ran. Delivery re-redacts both with the report's context and re-caps. `None` for signal
  crashes, which carry no payload. Paths matter here because `unwrap()` on an `io::Error` embeds the file path in the
  panic message. The cap exists because the ingestion endpoint rejects a report body over 64 KB, so an
  uncapped `assert_eq!` dump would cost the whole report. Redaction catches paths and identities, not arbitrary words
  a panic message may quote.
- Active feature flags (booleans plus the closed `ai.provider` values `off`, `cloud`, or `local`). An unknown provider
  value is omitted rather than shipped as open text. Ordinary MCP behavior and its typed enabled flag are unchanged.
- `buildMode` (`"release"` or `"debug"`, from `cfg!(debug_assertions)`): lets the api server distinguish dev-run crashes
  from production ones in the email summary.
- `shortId` (`CRASH-XXXXX`): generated at crash-file-write time via `crate::short_id::generate("CRASH")` (shared
  alphabet with error reports). Shown to the user in the next-launch dialog so they can reference the report.
- `diagId` (`diag_<uuid>`): the diagnostics id from `crate::install_id`, so sequential reports from one install group
  together. See the `CLAUDE.md` invariant on why this is never the `anal_` analytics id and is attached at assembly
  time, not in the signal handler.
- `email` (optional): a beta tester's contact email, supplied separately by the dialog at send time when the user ticks
  the attach-email box. The backend clears any email embedded in the previewed report, reapplies the delivery transform,
  and then attaches only this typed explicit-consent value verbatim.
- `systemSnapshot` (optional): the stable machine snapshot from [`crate::diagnostics_snapshot`] — Mac model, CPU counts,
  OS build, total RAM, the data-dir volume's free/total bytes, and drive-index sizes (total plus an unlabeled
  per-database list). Attached at next-launch assembly in `process_pending_crash`, never in the panic hook or signal
  handler; `live` is always `None` for crashes (see the `CLAUDE.md` invariant). PII-free: no hostname, paths, or volume
  names.
- `imageBase` (optional): the main executable's load address at crash time, as `"0x…"`. See § Image base.
- `osException` (optional) and `osFrames`: the OS's own verdict on the same crash: on macOS lifted from the report
  `ReportCrash` writes (§ macOS crash reports), or, when none matched, rendered from the handler's own fault record
  (faulting address, `si_code`, pc, main thread or not; § Our own fault record), on Windows rendered from the exception
  record and the module-relative stack walk (§ Windows native crashes).
- `appFate`: `"unknown"` / `"unconfirmed"` / `"ended"` / `"keptRunning"` (§ App fate). PII-free by construction: a
  four-value enum about the app's own behavior. Stored server-side in `crash_reports.app_fate`, where the nightly crash
  email reads it to rank a real crash apart from a panic the app walked away from
  (`apps/api-server/src/telemetry/DETAILS.md` § Crash reports). The server validates against exactly these four values,
  so renaming a variant here needs the server updated in the same change.
- `reportedInSession`: always `false` in anything that reaches the server, since a stamped report is deleted rather than
  uploaded (§ Told once, not twice). A bool that carries no information off the machine, kept in the payload only so the
  on-disk file stays self-describing.

### One delivery transform

`CrashReport::prepare_for_delivery` is the boundary shared by panic JSON, converted signal artifacts, next-launch
preview, automatic send, and manual send. It derives a valid `CRASH-XXXXX` from the crash (`short_id::derive` over timestamp, signal, and version, so every read of an unrewritable file agrees) when the stored ID is absent or malformed,
replaces an invalid diagnostics ID with the current `diag_` ID, drops unknown build-mode/provider strings and embedded
email, and uses `RedactionContext::for_report(short_id)` for the panic message, thread name (both re-capped), and every
stack and macOS exception string. It's idempotent, so next launch rewrites the pending file in its delivered form and
send re-applies it safely.

Preview is not an authority handoff. `pending_delivery.rs` accepts only the preview's id and optional email, then
reloads the pending artifact and reapplies the transform before adding the separately supplied `AttachedEmail`. It
rejects a stale id before upload, so a frontend mutation cannot alter any payload field or send the replacement under
consent for its predecessor.

**The send claims the file before uploading.** After the id check it renames `crash-report.json` to
`crash-report.sending.<short id>.json`, uploads from the claim, and deletes only the claim. The pending slot is free for
the whole upload, so a panic in this session writes a fresh `crash-report.json` that nothing in the send can reach. A
crash landing between the id check and the rename puts someone else's report under the claim; the send notices the id
mismatch after claiming and puts it back. The claim's name carries the id so the claiming rename never clobbers an older
claim still waiting.

**Putting a claim back never replaces anything** (`release_claim`): it hard-links the claim to `crash-report.json`,
which fails on an existing name where a rename would overwrite a crash written while the claim was out, then removes the
claim. A failed upload goes back this way, so the dialog's Send retries it. A claim that can't go back (a newer crash
holds the slot) waits, and so does one left by a crash or quit mid-upload. At the next launch `restore_unfinished_sends`
runs first in `process_pending_crash`: a claim moves back into a free slot, keeps waiting while another report holds it,
and is dropped when it duplicates the pending report's id. A crash after the server accepted the upload but before the delete means the
report goes out twice; the server doesn't dedupe by `shortId`, and that rare duplicate is the price of never losing
one. A field that cannot be transformed or proven to be
closed typed metadata stays out.

## Where a field is filled in

Two contexts, and every field belongs to one of them. **Capture** (`mod.rs`'s panic hook,
`signal_handler.rs`) runs compromised: the hook must not panic, the handler must stay async-signal-safe, so it writes
only what it can reach without allocating or locking. **Assembly** (`next_launch.rs`) runs at the next launch in an
ordinary process with the full stdlib, and fills in everything else: the settled `app_fate`, the system snapshot, the
diagnostics id on the signal path, and the macOS crash-report extract.

That's the seam the module split follows. When adding a field, the question is which side it belongs on, and anything
that reads the filesystem or allocates belongs on the assembly side.

## macOS crash reports

Our signal handler can only capture raw addresses, and the frames that matter in a native crash are almost always in
WebKit or AppKit, where our own symbols would be no help even with an `imageBase`. macOS writes a fully symbolicated
report for the same crash to `~/Library/Logs/DiagnosticReports/`, and `os_crash_report.rs` reads it at the next launch.

- ❗ **The whole `os_crash_report` module is `#[cfg(target_os = "macos")]`, not just its entry point.** `.ips` files
  are macOS's, so on Linux every parser and renderer in it is unreachable and the build fails on dead code (it did,
  after this shipped). `next_launch::attach_os_crash_report` has a non-macOS twin that returns `false`. ❌ Don't gate
  item-by-item and leave the parser compiled everywhere.
- **It exists because the handler re-raises.** The handler's crash path restores the default action and ends in
  `raise(sig)`, so the default disposition runs and `ReportCrash` does its work. ❌ Don't change either without
  understanding that this whole section depends on them.
- **Allowlist, never denylist**: the `exception` block and the faulting thread's frames, rendered against the report's
  own image table into `"<image> <symbol> + <offset>"` strings. A future macOS can add a field, and a denylist would
  ship it. Deliberately left behind: `crashReporterKey` (stable per machine), `bootSessionUUID`, `sleepWakeUUID`,
  `incident_id`, `userID`, and `parentProc` / `responsibleProc` / `coalitionName`, which name whatever launched Cmdr
  rather than Cmdr itself (a real report named the user's terminal app).
- **Our own frames come named by us.** macOS can't name a stripped app's functions, so a frame whose image carries our
  `LC_UUID` is looked up in the symbol file (`own_frames::names_in_image`) and rendered as macOS would have:
  `Cmdr cmdr_lib::run + 8238`, the text the server groups a native crash by. After
  an update the bundle's symbol file is another build's, so the lookup falls back to the copy each build keeps in the data
  dir (`crash-symbols/<uuid>.cmdrsym`, `own_frames::keep_symbols_in`). Only the last build's is kept, and only after this
  pass read its crash. A build with neither keeps its offsets (`Cmdr + 12345`).
- **Rendering here rather than shipping the JSON** is what keeps the payload small and the PII surface flat: the image
  table is consumed to produce names and then discarded, so no loaded-image path list ever travels. A real 21-frame
  extract is about 1.3 KB against a 64 KB budget (measured on a `Cmdr-*.ips`, macOS 26.6.2, 2026-09-18).
- **Gotcha: macOS pre-redacts a third-party app's report**, so `procPath` reads `/Users/USER/*/Cmdr` and the home paths
  the redactor exists for are already gone. Every line still goes through [`crate::redact`], which is insurance rather
  than the load-bearing defense. ❌ Don't let that tempt anyone into widening the allowlist: the fields above are not
  path-shaped and the redactor would pass them straight through.
- **Matching is by the raw crash file's mtime**, which is when the handler wrote it, so the report's `timestamp` is the
  moment the app DIED rather than when this launch assembled the report. The closest `.ips` within 120 s AFTER it wins
  (2 s slack before): `ReportCrash` writes after the handler (the handler runs, then re-raises, then macOS reports), so
  an earlier `.ips` is the previous crash's. A two-sided window gave a stack overflow, relaunched before `ReportCrash`
  finished, the abort stack from 66 s earlier (`CMDR_DEV_CRASH`, macOS 27.2, 2026-12-07).
  ❌ Never fall back to "the newest report for this process": a wrong stack costs more than a missing one, and the same
  rule is why an absent `faultingThread` yields no frames instead of thread 0.
- **A miss is normal, not a failure.** A panic that unwinds leaves macOS nothing to report; `ReportCrash` may not have
  finished when someone relaunches within a second or two; the directory may be unreadable. **macOS 10.15 and 11
  never match**: they write `.crash` text, not `.ips` JSON (the JSON format arrived in macOS 12, per Apple's "Interpreting the JSON format of a crash report";
  not checked on a 10.15 machine, 2026-12-02), so CRASH-XVVCA and
  CRASH-VWZHC (0.62.0, Catalina) shipped with neither field. On a signal crash a miss falls back to the handler's own
  record (§ Our own fault record). **Known gap**: there's no "look again next launch" retry, because that needs
  persisted state for a case that resolves itself the vast majority of the time. If misses turn out to be common, that
  retry is the fix.
- **Unverified**: whether reading that directory needs Full Disk Access. The file permissions allow it
  (`rwxrwx--- <user>:_analyticsusers`), and nothing here is gated on the FDA flag; if reports come back with
  `osFrames` always empty on machines without the grant, that's the answer.

## Our own fault record

When no `.ips` matches, the signal path fills `osException` / `osFrames` from what the handler recorded itself, the
way the Windows path fills them from its exception record (`platform/symbolicate.rs::render_own_fault`, called from
`next_launch::convert_raw_signal_crash`; each field only if the OS's report left it empty). Why it exists: CRASH-XVVCA
and CRASH-VWZHC (0.62.0, Catalina) stored 17 and 24 raw frames and nothing else, and the card read as "no stack".

- **What the handler adds** (raw file v3, all async-signal-safe): `si_addr` and `si_code` (plain reads of the
  kernel's `siginfo_t`), the interrupted program counter from the signal context (`__ss.__rip` / `__ss.__pc` on macOS,
  `gregs[REG_RIP]` / `pc` on Linux), whether it's the main thread (`pthread_main_np`; Linux compares `gettid` with
  `getpid`), and the main image's `__TEXT` size (resolved at `install` with `getsegmentdata`, like the base). The
  per-OS reads live in the `platform/` seam (`main_image_size`, `interrupted_pc`, `on_main_thread`).
- **Why the pc matters**: `backtrace()` walks frame pointers from inside the handler, so it returns the handler, the
  kernel's trampoline (`_sigtramp`), then the faulting function's CALLER. The faulting instruction is only in the
  context. In CRASH-VWZHC the frame after `_sigtramp` was a heap address.
- **Rendering**: `osException` reads `Captured by Cmdr's signal handler: SIGSEGV (SEGV_MAPERR) at 0x…, pc Cmdr+0x…, on
  the main thread`. `osFrames` lead with the pc, then the walk minus the handler prefix (the leading run of main-image
  frames plus one); a frame in `[imageBase, imageBase + size)` is `Cmdr+0x<offset>`, anything else a bare address.
  `backtraceFrames` still ship every raw address.
- **PII-free**: virtual addresses, a signal code, a thread bit. No image path or name list.
- **Known gaps**: system frames stay bare. Naming them needs each image's load address (dyld's image list, which
  embeds paths, or the shared-cache slide, a private dyld API), plus that OS build's shared cache to resolve against.
  No thread name (`pthread_getname_np` isn't async-signal-safe) and no breadcrumb of what the app was doing.
- **Tested** by a real segfault in a child process (`signal_handler_tests.rs`), which exits before macOS sees a crash
  (next section). Tests that convert a sample record age it out of the `.ips` match window, in case this test binary
  really crashed moments ago.

### A test that faults on purpose exits instead of dying

❌ **No Unix test may let a process die of SIGSEGV, SIGBUS, SIGABRT, or another core-dumping signal.** macOS files a
report for each such death and seems to store the test binary's symbols in
`/System/Library/Caches/com.apple.coresymbolicationd/data`, which it never trims: about 16 GB a week on the CI Mac,
168 GB by 2026-12-22 (#2205). Clearing the child's crash exception port (`task_set_exception_ports`) doesn't stop it.

- **The way out**: a child that faults sets `EXIT_ON_CRASH`, and `restore_default_action` then restores `exit_action`
  (an `_exit` with 100 plus the signal) where the app restores the default. The rest of the handler, the closing
  `raise` included, runs as shipped.
- **The app can't take it**: the one call in `signal_handler.rs` is `#[cfg(test)]`, and `exit_action` lives in the
  `#[cfg(test)]` test module, so no release, dev, or E2E build compiles either.
- **The app's own last step** has its own test: a child with no `EXIT_ON_CRASH` takes a SIGTERM through the same handler
  and must die of it. SIGTERM's default action ends a process with no crash report.
- **Windows** needs none of this: its crashing children set `SEM_NOGPFAULTERRORBOX` and turn off `abort()`'s report
  hand-off, which keeps Windows Error Reporting out (`exception_filter_tests.rs`).

## Uncaught Objective-C exceptions

An Objective-C exception nothing catches ends in `abort()`, so the report is a bare SIGABRT, and neither our raw file
nor the `.ips` says why: macOS 27 writes only `"asi": {"libsystem_c.dylib": ["abort() called"]}` (verified on macOS
27.0 with a throwing `NSFilePromiseProvider`, 2026-10-13). CRASH-K35S2 shipped exactly that. `objc_exception.rs` fills
the gap:

- **Capture**: `_objc_terminate` calls the `NSSetUncaughtExceptionHandler` handler before it aborts, on the throwing
  thread, in ordinary (not signal) context. Ours writes `<name>: <reason>` (capped at 4 KB) to
  `crash-report.objc-exception.txt` in the data dir, then chains to the handler that was there before it. `init`
  installs it after `process_pending_crash`, so the previous session's sidecar is read before anything can overwrite it.
- **Assembly**: `convert_raw_signal_crash` puts it in `panic_message` as `Uncaught Objective-C exception <name>:
  <reason>`, when the sidecar's mtime is within 60 s of the raw file's. `prepare_for_delivery` then redacts and caps it
  like any panic payload, which matters: the reason is free text from AppKit and can quote a path or filename (pinned
  by `an_uncaught_objc_exception_reason_ships_redacted_with_the_signal_crash`). `process_pending_crash` deletes the
  sidecar whatever happened, so it can't attach itself to a later crash.
- `panic_message` was the honest field to reuse: it's "the message the process died with", already redacted, capped,
  stored, and shown in the crash email, so no wire, schema, or policy change was needed.

## Windows native crashes

`platform/exception_filter.rs` captures, `platform/exception_record.rs` holds the format, and
`next_launch::convert_raw_exception_crash` assembles. Same file (`crash-report.raw`), same report, same consent flow, toast, endpoint, and delivery transform as
the Unix signal path; only the capture differs.

### What it catches

- **An unhandled structured exception**, through `SetUnhandledExceptionFilter`: access violation, stack overflow,
  illegal instruction, divide by zero, an uncaught C++ exception (`MSVC_CPP_EXCEPTION`, from WebView2's in-process
  code, say). The filter records, then hands on to the filter that was there before or returns
  `EXCEPTION_CONTINUE_SEARCH`, so Windows Error Reporting ends the process exactly as it would without us (the
  macOS re-raise's twin).
- **The C runtime's `abort()`**, through a CRT `SIGABRT` handler (`signal()`), which `abort()` calls before it ends the
  process. Recorded as `SIGABRT`, `osException: "abort() called"`.
- **Capture isn't a vectored handler**, on purpose: a VEH sees every first-chance exception, including the ones COM and
  WebView2 raise and catch themselves as a matter of course. The unhandled filter sees only the ones that would end the
  process. The one VEH in the process is the mapped-file recovery's, which records nothing (§ "A dead mapped page is
  recovered before anything is recorded").

### What it can't catch (known gaps)

- **`__fastfail`**: Rust's own `std::process::abort()` (and so a double panic or a panic across `extern "C"`), MSVC's
  stack-cookie failure (`STATUS_STACK_BUFFER_OVERRUN`), and heap corruption end the process in the kernel without
  running any handler. A panic that leads to one already wrote `crash-report.json` from the hook first, so the gap is
  a native fastfail with no panic before it. The fix, if these turn up, is reading WER's own report at the next launch
  (`Report.wer` under `%LOCALAPPDATA%\Microsoft\Windows\WER\ReportArchive`), the `.ips` reader's twin: unbuilt and
  unverified.
- **WebView2's own processes** (`msedgewebview2.exe`: the browser, renderer, and GPU processes) are not Cmdr's process,
  so nothing here sees them crash. Cmdr keeps running; the host is told through WebView2's `ProcessFailed` event, which
  nothing handles yet. Their crash dumps go to WebView2's own Crashpad folder, which we don't read.

### Why our own record, not a minidump or a crate

Candidates checked 2026-11-25 on crates.io and GitHub: `crash-handler` 0.8.1 (EmbarkStudios, MIT OR Apache-2.0,
2026-09-25, not archived), `minidumper` 0.11.0 (same repo, 2026-07-20), `minidump-writer` 0.14.0 (rust-minidump, MIT,
2026-11-17), `minidump-processor` 0.27.0 (MIT, 2026-08-11), `sentry` 0.49.6 (MIT), `crashpad-rs` 0.2.7 (MIT, 4,147
downloads, last release 2025-08-28).

- **A minidump holds memory**: stacks and, by default, the referenced heap, so file names, paths, and file contents.
  It can't be uploaded as is, so a minidump design means writing one and then running `minidump-processor` locally
  to extract what we'd send anyway: a large dependency tree to recover a stack we can walk directly.
- **`MiniDumpWriteDump` must run in another process** (Microsoft documents in-process use as unreliable), which is why
  `minidumper` is a client/server pair: a second Cmdr process alive the whole session, against "respect the user's
  resources".
- **`crash-handler`'s Windows arm is the same mechanism we use** (`SetUnhandledExceptionFilter`, a `SIGABRT` handler,
  plus a VEH and the CRT's purecall and invalid-parameter handlers), but its filter takes a `parking_lot` mutex and
  calls a boxed user callback, which our "no lock in the crash path" rule forbids (read in crash-handler's Windows
  `state.rs` on GitHub at 0.8.1, 2026-11-25).
- **Sentry and Crashpad** are built around a third-party service or a large C++ build.
- Our own: about 300 lines, no new crate (only `windows-sys` features), and the payload is exactly the fields macOS
  already sends.

### The crash path's rules

- **No allocation, no lock, no formatting.** The record is assembled through `exception_record::Sink` in a static
  buffer (about 6 KB, sized for the largest record; a piece that doesn't fit ends the record there) and written in one
  `WriteFile` to a handle opened at `install`. Calls made: `RtlCaptureStackBackTrace`, `VirtualQuery` (is this address
  in an image, and which), `NtQueryVirtualMemory(MemoryMappedFilenameInformation)` into a stack buffer (an image's file
  name; chosen over `GetMappedFileNameW`, whose wrappers may allocate), `SetFilePointerEx` / `SetEndOfFile` /
  `WriteFile`, atomics.
- **The walk starts at the fault.** `RtlCaptureStackBackTrace` from the filter walks through the filter and Windows'
  dispatcher first; frames above the exception address are dropped. If the walk never passes it, the address leads.
- **Stack overflow**: the filter runs on the overflowed thread. On a thread Rust's runtime made (the main thread and
  every `std::thread`, tokio's workers included) that's inside the 20 KB reserve std sets with
  `SetThreadStackGuarantee`, and the walk's stack buffers are under 2 KB (the record buffer is static for this
  reason). Rust's own stack-overflow VEH prints its line and continues the search, so our filter still runs (pinned by
  `a_stack_overflow_leaves_a_record_of_the_recursion` on the Windows lane). **A thread the OS made for someone else
  has no reserve**: COM's and the thread pool's workers, WebView2's callbacks on them, a thread an injected DLL starts.
  An overflow there gets only the guard page's few KB, so the record may stop after its header, or never be written.
  Cmdr itself starts no thread outside `std` (no `CreateThread` / `_beginthreadex` in our code, checked 2026-11-25), so
  there's no thread of ours to give a guarantee to.
- **One record per process** (`RECORDING`): a fault inside the capture, or a second thread crashing at once, can't
  overwrite the first.

### One record file per process, and the next launch's pass

Windows doesn't stop a second instance, so the record is per process: `crash-report.<pid>-<start ms>.raw`
(`platform::session_raw_crash_path`), made with `cmdr_fs::private_file::create_new` (owner-only, as is the
`crash-report.json` it becomes, written with `private_file::write_atomically` on every OS). The process holds it open
for writing for its whole life, and that is the liveness test: the next launch opens each record refusing to share
writing, and a sharing violation means a live instance still owns it (`platform::raw_crash_file_in_use`, by error
code). Pinned by `a_second_instance_leaves_a_live_instances_record_alone`, with a real second process.

`next_launch::process_evidence` then works the same on every OS: every `crash-report*.raw` not in use, oldest first;
an empty one (a clean session's) is deleted; the first non-empty one fills the pending slot if it's free; any further
one, or every one while a report is already pending, **waits for a later launch**. Unix has one fixed name, which the
new session's handler is about to recreate, so a record waiting there moves to `crash-report.kept-<ns>.raw` first (its
mtime, the crash time, survives the rename). Before, a native crash in a session that started with a report pending
was lost: the pass returned early and the handler truncated the file. Known gap: on macOS a record kept aside loses
its Objective-C exception sidecar, which the pass deletes every launch.

A native crash within 5 s of the launch that assembles it is flagged `possibleCrashLoop` (`native_crash_report`), so
the frontend asks instead of auto-sending; the panic path always did this, the native path on macOS and Linux didn't.

### What a Windows native crash report contains

The macOS field set, filled from Windows' exception record:

- `signal`: the exception's name (`EXCEPTION_ACCESS_VIOLATION`, `EXCEPTION_STACK_OVERFLOW`, `SIGABRT`), or
  `EXCEPTION 0x…` for a code without one.
- `osException`: one line, like `EXCEPTION_ACCESS_VIOLATION (0xC0000005): reading 0x0000000000000010, at
  cmdr.exe+0x1a2b`. For an access violation the operation and target address (as macOS's `KERN_INVALID_ADDRESS at
  0x…`), for an in-page error also the failed read's NTSTATUS.
- `osFrames`: the faulting thread's stack, up to 64 frames, as `<image file name>+0x<offset>` (`cmdr.exe+0x1a2b`,
  `ntdll.dll+0x9f3c`), or a bare address outside any image. The offset is stable across launches and machines, so it
  groups, and resolves against the release's PDB (our frames) or Microsoft's symbol server (Windows DLLs, keyed by the
  `osVersion` build). The crash card shows these under "Top of the stack".
- `backtraceFrames`: the same frames as bare addresses, as on the macOS signal path. `imageBase`: `cmdr.exe`'s load
  address. `uptimeSecs`: from the record. `threadCount`: 0 (unknown at assembly).
- Everything else as on every report (version, OS, arch, settings flags, `diagId`, `appFate: ended`, snapshot).

**Image names are file names, never paths**: the kernel spells an image `\Device\HarddiskVolume3\Users\<name>\…\cmdr.exe`,
and `write_module` keeps only what follows the last backslash before anything reaches the disk; `parse` cuts again on
read. A name can still name third-party software injected into Cmdr (a shell extension, an antivirus hook), like a
macOS `.ips` frame naming a third-party image; that's in the report preview the person sees.

### Panics on Windows: the PDB question

The release profile is `lto = "thin"` with cargo's defaults otherwise (`debug = false`, `strip = "none"`). On MSVC,
rustc then still links with `/DEBUG`, so the build writes `cmdr.pdb` (public symbols) BESIDE the exe, and the
installers ship only the exe. std's backtrace finds no PDB on the user's machine, names only the Windows DLLs' exports,
and prints our frames as `<unknown>` with no address, which nothing can resolve later (reasoned from the rustc MSVC
linker args and std's backtrace printer; **unverified on a shipped build**, check on a real machine).

So the panic hook, when std named none of our code (`prefer_named_frames`: no `cmdr_lib::` / `cmdr::` frame), takes
the same `module+0xoffset` walk instead (`platform::module_backtrace_frames`). Dev and test builds have the PDB and keep
std's names. Each Windows release keeps its PDB as the asset `Cmdr_<version>_x64.pdb` (the `Symbols` row of the
release asset manifest, `windows-build` copies it; nothing goes into an installer); resolving: § Image base. The
server's `topFunction` is the first `cmdr.exe+0x…` frame (`apps/api-server/src/telemetry/DETAILS.md`).

### Microsoft Store (MSIX) builds

Nothing here is Store-specific, and the capture works the same in a packaged app (the data dir moves under the
package's virtualized `LocalAppData`, which `config::resolved_app_data_dir` already answers). Two differences to know
when the `StorePackage` install kind lands (#1461): the Store collects Windows Error Reporting crashes for packaged apps
into Partner Center's health reports, which then overlap ours (our filter hands on, so WER still sees each crash). The
release's one PDB serves the Store copy too: the MSIX packs the unbundled exe and the NSIS a stamped copy of the same
link, and neither stamping nor the Store's signature moves code, so `Cmdr.exe+0x…` offsets match.

## A dead mapped page is recovered before anything is recorded

The SIGBUS / SIGSEGV / SIGABRT handler's first call is `cmdr_fs::mapped_file_faults::recover`: a read of a mapped file
whose disk went away (a `gix` pack on a pulled USB drive, `CRASH-33865`) gets a page of zeros and the handler returns,
so the load runs again and the app lives. What qualifies, why a page of a loaded image never does, and the evidence:
`crates/cmdr-fs/DETAILS.md` § "Mapped-file faults: a dead page reads as zeros".

- **Windows arms its own handler.** `install_native_crash_hooks` calls `mapped_file_faults::prepare`, whose vectored
  handler runs before the unhandled filter and answers only a read inside a view `gix` got from it. A page error in any
  other view, and every other exception, is recorded as ever (`exception_filter_tests.rs`,
  `a_write_to_a_view_the_recovery_made_is_recorded_as_the_crash_it_is`, and
  `a_page_error_in_a_view_the_recovery_didnt_make_is_recorded_with_its_details`, on a drive that's really pulled).
- **❌ No `SA_RESETHAND`.** A recovered fault returns, and the NEXT dead page (an 8 MiB pack is hundreds of them) must
  find the handler still installed. The crash path calls `restore_default_action` first instead, which is what
  `SA_RESETHAND` did, so the re-raise (or the re-executed fault) still ends the process.
- **`prepare()` runs in `install`**, normal context, because it registers dyld callbacks; the handler only reads atomics.
- **The handlers go in even when the raw crash file won't open**: recovery doesn't need it. With no fd, the crash path
  re-raises with the default action restored, which is what having no handler at all did.

## Signal-handler limits we accept

- **A stack overflow is recorded on macOS only.** The handler can't run on the overflowed stack, so it registers with
  `SA_ONSTACK` and runs on the alternate signal stack std gives the main thread and every `std` thread (128 KiB on
  macOS). Without it the record stayed empty (verified with `CMDR_DEV_CRASH=stack-overflow`, macOS 27.2, 2026-12-07);
  with it the record holds the recursion. Not on Linux: std's alternate stack there is 8 KB, and the handler's 2 KB
  frame buffer plus glibc's unwinder might outgrow it, trading ordinary segfault records for overflow ones. A thread
  with no alternate stack (a GCD worker) runs the handler on its own stack either way.
- **The pre-opened fd goes stale if the data dir is deleted while the app runs.** Acceptable: it takes deliberate user
  action and loses at most one report.
- **`backtrace()` from `execinfo.h` is async-signal-safe on macOS.** On Linux, glibc's is safe in practice but not
  POSIX-guaranteed; the Linux E2E container is the only place we run it.

## Crashing a dev build on purpose

`CMDR_DEV_CRASH=<kind>[@<seconds>]` in the backend's environment crashes a dev build that many seconds (default 3)
after `init` armed every capture path, on a `dev-crash` thread (`dev_crash.rs`). It's how a person checks native crash
capture end to end on a real desktop, Windows included: crash, relaunch without the variable, and read the
`crash-report.json` the next launch assembles in the data dir.

- **Kinds**: `access-violation` (alias `segfault`): a read at `0x10`. `stack-overflow`: unbounded recursion.
  `abort`: the C runtime's `abort()`, which raises SIGABRT (Rust's `std::process::abort` is a `__fastfail` on Windows,
  which nothing catches: § What it can't catch). `panic`: a panic on that background thread, which the app survives
  (the hook and Flow B).
- **Dev builds only, by construction**: `mod dev_crash` and its call are `#[cfg(debug_assertions)]`, so a release
  build, E2E builds included, has no code that reads the variable. A value that doesn't parse logs a `warn` and does
  nothing.
- **Relaunch after `ReportCrash` finishes** (about 10 s) to see macOS's `.ips` attached; a faster relaunch falls back to
  our own fault record, which is also worth checking.
- On Windows: `set CMDR_DEV_CRASH=stack-overflow` (or `$env:CMDR_DEV_CRASH = '…'`) before starting `cmdr.exe`, and
  point `CMDR_DATA_DIR` at a scratch folder so the record lands somewhere you know (else `%APPDATA%\<identifier>`).

## Image base

Signal-crash `backtraceFrames` are absolute virtual addresses, and ASLR re-slides the binary on every launch, so on
their own they can't be compared between two launches, let alone two users. `imageBase` is the missing half:
`frame - imageBase` is a stable per-build offset, which makes identical crash sites group across installs and lets
`atos -o <binary> -l <imageBase> <frame…>` resolve them wherever that build's symbols are available.

- **Resolved at `install()` time**, via `_dyld_get_image_header(0)` (index 0 is the main executable), and stored in an
  `AtomicU64`. The handler only does an atomic load, which is async-signal-safe; the dyld call is not, so it must never
  move into the handler.
- **The signal path reports the base recorded in the raw crash file, never the current process's.** The report is
  assembled after relaunch, and that process has a different slide, so using it would make every offset wrong. The panic
  path is the opposite case: it runs in the crashing process, so it reads the live value.
- **Raw crash file format is v3**: header (magic, version, signal, frame count), the 8-byte base, the fault record
  (§ Our own fault record), then frames, then the padded app version. The layout is commented at the top of
  `signal_handler.rs`. v2 (no fault record) is still read, so a crash just before an update reaches the updated build;
  anything older is discarded.
- **PII-free by construction**: a randomized virtual address, no user data. Deliberately only the numeric base and
  **never a loaded-image path list** — macOS's own `.ips` includes those, and they embed `/Users/<name>`.
- `None` on non-macOS Unix (no `_dyld_*`), and for reports written before the field existed.
- **Symbolication needs no dSYM: each release keeps its unstripped binaries.** The shipped executable is stripped, which
  keeps its `LC_UUID` and every address, so an address resolves against the same build from before
  (`Cmdr_<version>_<arch>.unstripped.tar.xz`, `docs/guides/releasing.md` § Symbols). Function names, no file or line:
  `gh release download v<version> -R getcmdr/cmdr -p 'Cmdr_<version>_<aarch64|x64>.unstripped.tar.xz'`, untar, then
  `atos -arch <x86_64|arm64> -o Cmdr -l <imageBase> <frame…>`. For a `Cmdr+0x…` offset, pass `-l 0x100000000` and the
  offset plus `0x100000000` (`-l 0` with the bare offset resolves nothing). **Releases up to 0.66.0 weren't stripped** and
  have no such asset: there the app's own binary does it, `-p '*universal.app.tar.gz'` and
  `-o Cmdr.app/Contents/MacOS/Cmdr`. Turning on `debug = true` for line numbers costs longer builds and hundreds of MB per
  release.
- **Windows: resolve against the release's PDB.** A Windows report's `osFrames` (native crash) and `backtraceFrames`
  (a panic std couldn't name) are `Cmdr.exe+0x<offset>`, the offset an RVA. Put the release's exe and PDB in one
  folder, the PDB renamed `Cmdr.pdb`: `gh release download v<version> -R getcmdr/cmdr -p 'Cmdr_<version>_x64.pdb' -p
  'Cmdr_<version>_x64-setup.exe'`, then `7z x Cmdr_<version>_x64-setup.exe Cmdr.exe`. Then
  `llvm-symbolizer --obj=Cmdr.exe --relative-address 0x<offset>…`, or in `cdb -z Cmdr.exe -y .`: `ln Cmdr+0x<offset>`.
  Function names only, no lines (public symbols). Unverified on a shipped build (no Windows release yet, 2026-12-07):
  whether the NSIS-stamped exe's CodeView record still matches the PDB (it should: stamping patches data bytes, not
  the debug directory), and whether `llvm-symbolizer` finds a PDB beside the exe when the recorded CI path is absent
  (`cdb -y` does). `ntdll.dll+0x…` and other Windows frames resolve against Microsoft's symbol server for the report's
  `osVersion` build.
- **Scope check before investing in any of that.** The panic path already carries real function names (§ Where a panic's
  names come from), and macOS's own report gets ours too (§ macOS crash reports), so symbols only matter for the SIGSEGV/SIGBUS/SIGABRT path, and only for frames in our own compiled
  code. Native crashes commonly land almost entirely in system frameworks, where our symbols wouldn't help either way:
  the WebKit teardown crash in `docs/notes/child-window-close-webkit-crash.md` had ~23 WebKit/AppKit frames and only
  event-loop boilerplate of ours. For those, macOS's own `.ips` is the better tool.

## Where a panic's names come from

`panic_frames.rs` asks `crate::own_frames` first, then `std::backtrace`. `std` reads the executable FILE, which is stripped in a shipped Mac app
and which an update can replace mid-session, so `own_frames` names the frames from the symbol file the app ships, or from
the running image (`../own_frames/DETAILS.md`). It answers `None` wherever `std` can do it: dev, test, and E2E builds, and
Linux. Windows' shipped build has neither, hence `prefer_named_frames`.

- **The text is `std`'s**, generics included, so a panic groups under the same `top_function` as before stripping.
- **With no name of ours at all, the place leads**: `cmdr_lib::panicked_at::crates::…::mod.rs:12`, from the panic's own
  location (`lead_with_the_place`). It covers a stripped build whose symbol file is missing or damaged, and a shipped
  Windows build. Without it the server files every such panic under `unknown`.
- **Same window, other symptom**: AppKit's out-of-process panels can refuse a process whose bundle was replaced, which is
  what CRASH-6AUVK itself was (`+[NSOpenPanel openPanel]` returned nil; rfd issue #111 has the same repro). Our own
  picker handles nil (`crates/cmdr-file-tools/DETAILS.md` § Open with), and so does `tauri-plugin-dialog`'s `rfd` through our
  vendored copy (`vendor/rfd/CMDR-PATCH.md`, Change 2).

## Checking a stripped build

After a change to capture, `own_frames`, `cmdr-symbols`, or the release's strip step, compare one release binary with itself:

1. Add a throwaway trigger to a release build (an environment variable that panics in generic code outside this module,
   calls `log_error!`, or reads address 0x10). `dev_crash.rs` won't do: it's debug-only, and the server skips every
   `crash_reporter` frame.
2. Build it with `release-profile-macos.toml`, put it in a bundle twice, and run `scripts/strip-mac-binary.sh` on one.
3. Launch each with `CI=true` (❗ or a release build may send its crash to the real server), a `CMDR_INSTANCE_ID`, and
   scratch `CMDR_DATA_DIR`, `CMDR_CACHE_DIR`, and `CMDR_LOG_DIR`.
4. Compare `crash-report.json`, the log's backtrace record, and after a relaunch the native crash's `osFrames`.

The first run of this (2027-01-02, macOS 27.2) is what found the walker's own frame leading every stripped stack.

## What we never send

- File paths, volume names, environment variables, window titles.
- Hostname, or any per-volume *names* in the index-size breakdown (sizes only, unlabeled).
- License key, transaction id, device id.
- Register dump, heap contents.
