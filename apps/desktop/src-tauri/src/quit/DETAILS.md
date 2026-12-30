# Quit gate: architecture and decisions

Must-knows and the module map: `CLAUDE.md`.

## The problem this closes

Nothing owned an operation's lifetime except whichever webview happened to be alive. The main window's `beforeunload`
handler called `cancelAllWriteOperations()`, which walks the GLOBAL registry — so a dev hot-reload killed a
backgrounded transfer while the queue window still rendered a row for it, and on the production quit path the call was
a `void`-ed fire-and-forget that nothing awaited. Meanwhile `RunEvent::Exit` tore down window geometry, live search
walks, `ptpcamerad`, AI, MCP, and mDNS synchronously in Rust. Write operations were the one app-wide resource delegated
to a webview event. That asymmetry was the bug.

## The phase machine

`Phase::Idle` → `Waiting { decisions, deadline, host }` → `Quitting`, under one mutex, with `Idle` reachable again only
from `Waiting` (a cancel).

`Waiting` carries two things beyond the sender, both there for callers that aren't the dialog:

- **`deadline`**, so a second `request_quit` answers with what's LEFT of the countdown the user is watching rather than a
  fresh one. Pinned by `tests::asking_again_reports_the_time_left_not_a_fresh_countdown`. The windows hear
  `quit-requested` again with that time, since whoever asks again may never have seen the question; background mode has it
  shown again too (`ask_again`), for a rebuilt window and for a close while it's up.
- **`host`**, so `cancel` can announce the call-off. `request_quit` is the only place a host is handed in, and `cancel`
  has to reach the windows (see "Answering from outside the dialog").

Transitions:

- **`Idle` → `Waiting`**: `request_quit` found at least one operation matching `blocks_quit`. It emits `quit-requested`
  and spawns the deadline thread, which owns the whole rest of the flow.
- **`Waiting` → `Idle`** (`cancel`): the sender is dropped, so the thread's `recv_timeout` returns `Disconnected` and
  it stands down. A later ⌘Q gets a fresh countdown.
- **`Waiting` → `Quitting`**: either `confirm` (which sends `Decision::Quit`) or the thread's own
  `claim_deadline` after `recv_timeout` times out. Both are one atomic swap, which is what settles the
  cancel-lands-as-the-deadline-fires race: whoever takes `Waiting` out of the mutex wins, and the loser is a no-op.
- **`Quitting` → anywhere**: never. See "Why `Quitting` is terminal".

### Answering from outside the dialog

An MCP agent asks to quit (`crates/cmdr-tools/src/actions/quit.rs`) and answers the confirmation through the same two gate methods the
dialog calls. That's parity with ⌘Q by design: an agent must not have a quieter, more destructive exit than the keyboard
does. Three consequences the gate has to carry:

- **`request_quit` hands the held operations back.** A window learns them from `quit-requested`; a tool call has no
  event to listen to, and the whole point of its reply is telling the agent what it would be interrupting.
- **`confirm` / `cancel` return `QuitAnswer`.** `NoQuitPending` is a real outcome, not a no-op: the deadline may have
  claimed the decision, or another surface may have answered first. Dropping it is how the surface above invents a
  success (`discarded-outcome`), and the MCP layer maps it to a refusal.
- **`cancel` emits `quit-called-off`.** The dialog closes itself when the person clicks "Keep working"; when an agent
  answers, nothing else takes the prompt down, and a prompt counting toward a quit that will never come is a lie. The
  frontend's listener is idempotent, so the ordinary path (which closed the prompt first) sees a no-op. Pinned by
  `tests::calling_a_quit_off_tells_the_windows_so_no_prompt_is_left_counting`.

**The `quit` tool exits with its own `app.exit(0)`, not `app_lifecycle::quit_through_gate`**: that one stops the
background services (the MCP server among them) before exiting, so the tool's reply would never be sent. `request_quit`
already ran the gate, and `RunEvent::Exit` stops the services afterward.

**An unanswered agent-initiated quit ends exactly like an unanswered human one**: the deadline fires at `COUNTDOWN` and
the teardown runs. That is the accepted trade for UI parity, and the tool's reply says so in as many words.

### Why `Quitting` is terminal

`tear_down_and_exit` ends in `AppHandle::exit(0)`, and Tauri turns that into a fresh `RunEvent::ExitRequested`. Aborted
operations are still registered at that moment (tier 2 stops *waiting*; it doesn't wait for the records to clear), so a
gate that asked again would prompt over the very operations it just abandoned — and would do it every time round.
`Quitting` makes every later request a pass-through. Pinned by
`tests::once_the_decision_is_made_every_later_request_sails_through`.

### Why an OS thread, not a tokio task

The deadline exists precisely for the case where things are stuck. A `tokio::time::sleep` in a spawned task is
schedulable behind whatever the runtime is already doing, and the runtime is exactly what a wedged transfer congests. A
`std::sync::mpsc::Receiver::recv_timeout` on a dedicated thread has no such dependency: the kernel wakes it. It also
keeps the whole flow synchronous and readable — receive, decide, tear down, exit — with no cancellation-safety story to
get wrong.

## When macOS asks

`terminate:` is how macOS quits an app: ⌘Q and the app menu's Quit (a `PredefinedMenuItem`), the Dock's Quit, a quit
Apple event (`osascript`, Homebrew, an installer), and a logout, restart, or shutdown. AppKit then asks the app delegate
`applicationShouldTerminate:`, which tao 0.38 doesn't implement, so it used to go ahead at once: `applicationWillTerminate:`
→ `RunEvent::Exit`, with no `ExitRequested` and no question. (Verified on macOS 27.2 with a dev build and a paused copy:
the process ended with the copy's partial left behind, 2026-12-27.) `platform/macos.rs` adds the method to tao's delegate
class, and `app_lifecycle::on_os_quit` answers it:

- **Nothing holds it**: `TerminateNow`, and `RunEvent::Exit` flushes as on every exit.
- **The gate holds a plain quit**: `TerminateCancel`. The gate asks, and ends the process itself with
  `AppHandle::exit`, which sends no `terminate:`. An Apple event's sender hears "user canceled" (-128) meanwhile.
- **The gate holds a logout, restart, or shutdown** (the quit event carries `kAEQuitReason`): `TerminateLater`, so the
  computer waits for the person or the countdown. Then `replyToApplicationShouldTerminate:` says yes, which ends Cmdr
  and lets the logout go on, or no after "Keep working". ❗ AppKit waits in a loop of its own inside `terminate:`,
  which `AppHandle::exit` can't end. So the `ExitRequested` arm asks `quit::let_session_end` first, and answers from the main
  queue, since the reply runs Tauri's handler again. Windows, clicks, and IPC work during that loop.
- **The teardown runs already**: `TerminateCancel` too (`TerminateLater` for a logout), so an impatient second ⌘Q can't cut
  it short.
- **The question is up, or goes up** (any of the held cases): `on_os_quit` brings the main window forward
  (`background::open_main_window`). It may be minimized, hidden, or behind a viewer or another app, and a question nobody
  sees counts down and stops the work.
- **Background mode, no window**: the window comes back first and then asks. One that never comes would swallow the quit
  (macOS heard "no") or hang the logout, so after `WINDOW_TO_ASK_IN` (`../background/mod.rs`) the gate asks without it,
  and its countdown ends the wait. A window that comes up later still shows the question (`ask_again`).

The answer takes half a second at most, on the main thread: that's how long `RemoteEditing::unsent` gives the look at
every working copy (a second with no window, which asks twice). A logout allows far more.

"Upload and quit" may outlast the time macOS gives a logout. Then macOS says that Cmdr interrupted it, and Cmdr quits once
the uploads are done.

**Decision: add the method to tao's class, ❌ no custom menu item and no `tao` patch.** Why: a menu item covers one road
of five, and the class takes the method as it is (the Dock tile menu's recipe, `../platform/macos_app_delegate.rs`). If
tao grows the method, `add_method` refuses and warns, and the quit question is off until it's a swizzle.

Windows and Linux have no such question: a sign-out there ends Cmdr without asking.

## The two clocks

- **`COUNTDOWN` = 15 s**, the user-facing one. macOS gives an app a limited window to answer a logout or restart before
  the system complains or cancels the restart. One countdown serves every quit, so it has to fit that strictest case.
  20 s plus the ~2 s teardown sat too close to that window; 15 + 2 leaves margin.
- **`DRAIN` = 1.5 s**, how long the teardown waits for the cooperative cancel before firing tier 2. Polled every 20 ms
  (`DRAIN_POLL`), so an operation that answers promptly isn't waited out — pinned by
  `tests::a_cooperative_cancel_that_lands_skips_the_rest_of_the_drain`.

The 2 s budget is `DRAIN` plus a tier-2 abort (token flips, no I/O), a ledger flush (no syscall today), and the exit,
which waits 300 ms at most for the operation log (`operation_log_host::on_exit`; a healthy one takes milliseconds).

## The teardown's order, and why each step

0. **`keep_edits`**: every session editing a server's file is told its edit is kept for later, and stops its own upload.
   First, so the record says why it stopped. Waits half a second at most for the sessions to take it in.
1. **Cooperative cancel, `rollback = false`** (`cancel_all_write_operations`). This is `OperationIntent::Stopped`: every
   fully-copied file is kept, only the file in flight loses its partial. ❌ No rollback anywhere on the quit path — a
   teardown must never silently delete files with no visual feedback.
2. **Wait, bounded by `DRAIN`.** The healthy case ends here, with each backend having cleaned up its own partial (tier
   1's whole reason for existing, `transfer/DETAILS.md` § "Two tiers of cancel").
3. **`abort_all_write_operations`** (tier 2) for whatever didn't answer. It stops *waiting* rather than asking again, so
   a dead SMB mount can't hold the exit. The abandoned bytes become the staging layer's problem, which is safe because
   every write stages: an abandoned worker is only ever filling a `.cmdr-tmp-*` nobody will rename.
4. **`flush_in_flight_temps`.** Every temp is recorded at registration (before its first byte), but the line is
   QUEUED to the ledger's writer thread, never written on the async worker that registered it. This waits (at most
   2 s) for that queue to reach the kernel, so the next launch's sweep sees the last records.
5. **`AppHandle::exit(0)`**, which runs the existing `RunEvent::Exit` teardown (window geometry, search walks,
   `ptpcamerad`, AI, MCP, mDNS).

**What this deliberately does NOT promise:**

- **That every worker thread observed the cancel.** A thread wedged in `read()` on a dead mount may still be sitting
  there when the process dies, and no amount of tuning here changes that: a blocking regular-file read takes no
  timeout, so ending the WAIT is the only move available (`crates/cmdr-operations/DETAILS.md` § "A local blocking read or
  write cannot be given a timeout"). The user-visible contract is "the app quits in 2 s and nothing on disk is corrupt
  or misleading", not "every thread wound down politely".
- **That the 2 s covers a wedged Tauri event loop.** Step 5 posts to it, so a main thread that has stopped turning
  would swallow the exit. A wedged WEBVIEW can't cause that — the event loop is Rust's, and the deadline thread doesn't
  touch either — so the case this feature exists for is covered; a wedged event loop is a different bug, and the
  hammer for it (`std::process::exit`) would skip `RunEvent::Exit` and leave the user's `ptpcamerad` disabled. Not a
  trade worth making blind.
- **That the prompt is always seen.** A quit requested before the main window's `onMount` has wired the listener gets
  no dialog. The countdown still runs and the app still quits correctly; the user just doesn't get asked. The listener
  is registered first thing in `onMount` (ahead of the awaited setup) to keep that window as small as it can be.

## What counts as blocking the quit

`blocks_quit` takes the manager's snapshot and keeps a row when it is BOTH still going (`Queued` / `Running` /
`Paused`) and moves bytes (`Copy` / `Move` / `Delete` / `Trash` / `ArchiveEdit`). Notes:

- **A conflict prompt needs no arm of its own**: an operation waiting on an answer is still `Running`.
- **Nor does a scan-wait**: a transfer confirmed before its scan preview finished is registered from that moment and is
  `Running` with `phase: 'scanning'`, so ⌘Q during a scan now prompts where it used to walk straight past and let the
  scan die. Reusing `Running` rather than minting a status of its own is exactly what makes this correct with no edit
  here (`crates/cmdr-operations/DETAILS.md` § "The scan-wait").
- **Instant metadata ops never block** (`Rename` / `CreateFolder` / `CreateFile`, the `run_instant` family). They
  finish faster than a human could read a dialog about them, and a `Running` record for one is often already stale. One
  waiting for a dropped share is the exception that still doesn't block: its state is registered, so the quit's stop
  ends the wait (`crates/cmdr-operations/DETAILS.md` § "Managed instant ops").
- **Retained failures never block**: they're `Failed`, and there's nothing left to lose.

- **A save back to a server doesn't** (`Edit` that reverses nothing): cut off, it leaves the server's file as it was and the
  edit on this computer. Its file is among the **unsent edits**, which hold the quit beside the operations: a third
  answer, "Upload and quit", uploads them first. The gate stays `Waiting` meanwhile, its deadline moved to `UPLOADS`, so
  "quit now" and "keep working" still work; the thread quits once nothing uploads any more. A server that's away or a
  conflict isn't waited for. The drain does wait for a save's cancel (`is_moving_bytes`).

Both matches are written exhaustively so a new variant is a compile error here rather than a silent default into
"killable at quit".

## Relaunch

The update toast's Restart and onboarding's "Restart Cmdr" call `relaunch_app` (`relaunch.rs`). Whichever road it takes,
the next Cmdr gets our arguments minus what this launch was asked to do once (a settings link, a path, a task,
`--background`): `../shell_open/DETAILS.md` § "What a restart keeps". On macOS, from a `.app` bundle:

1. `relaunch` stores a `WaiterPlan` (our pid, the bundle, our args) in `ARMED` and calls `AppHandle::exit(0)`.
2. That's an ordinary `ExitRequested`, so the gate may hold it and ask. "Keep working" (`cancel`) calls `disarm`, or a
   later plain ⌘Q would reopen the app. Pinned by `tests::keep_working_calls_a_pending_relaunch_off`.
3. Last in `RunEvent::Exit`, after every flush, `on_exit` starts the waiter: `/bin/sh -c` with everything passed as
   positional params (no quoting), forking a subshell into the background and returning at once, so we reap the outer
   shell and the subshell, reparented to launchd, outlives us. Its own process group, stdio on `/dev/null`.
4. The waiter polls `kill -0 <pid>` every 100 ms; once we're gone it runs `/usr/bin/open <bundle> --args …` without
   `-n`. After 30 s it opens anyway (an `open` while we still run only activates us) and writes a line through
   `logger -t cmdr-relaunch`, as does a failed `open`. Read them with
   `log show --last 1h --predicate 'eventMessage CONTAINS "cmdr-relaunch"'`; Cmdr's own log can't hold them, since the
   process that owns it is gone.
5. If the waiter can't start, `on_exit` falls back to `tauri::process::restart` (Cmdr comes back, with the doubled
   tile) rather than leaving the person with no Cmdr.

Decisions:

- **Decision: wait for our exit, then `open` without `-n`.** Why: Tauri 2.12.2+ restarts with `open -n` while the old
  process lives, the Dock gives the second instance its own tile, and the pinned tile goes dark once the old one exits
  (`docs/notes/dock-duplicate-icon-2026-11-07.md`). One instance at a time, LaunchServices binds the new process to the
  pinned tile. Sparkle's relauncher has the same shape. It keeps what Tauri's change fixed: launchd owns the new
  process, so it never inherits our stdio.
- **Decision: through the gate, unlike Tauri's restart.** Why: a Restart with a copy running used to kill it with no
  prompt, which ⌘Q never does. Arming before the exit and spawning in `RunEvent::Exit` means the waiter exists only once
  the exit is certain.
- **Off macOS with an update staged**, Restart is "quit, install, reopen": `relaunch` sets `UPDATE_ARMED` and exits
  through the gate like ⌘Q, `disarm` ("Keep working") clears it with the macOS waiter, `before_flush` notes the
  install in the security log before it flushes, and `on_exit` hands the installer off last
  (`../updater/DETAILS.md` § Windows and Linux). macOS never stages one, so the flag stays down there.
- **Outside a bundle (a dev binary) and off macOS with nothing staged** it's Tauri's `request_restart`: nothing to
  double there, and it skips the gate as before.

Verified on macOS 27.0.1 (M1, 2026-11-07): a release build with this code, pinned in the Dock, took a real 0.60.0
update into its bundle, then onboarding's "Restart Cmdr" (pressed over AX; the update toast stayed behind the wizard)
ran `relaunch_app`. The new process was up within a second, never alongside the old one, and the pinned tile kept the
running dot with no extra tile. `open -n` plus quitting the old copy, same setup, gave the dark pinned tile and an extra
running one. Method: `docs/notes/dock-duplicate-icon-2026-11-07.md` § Reproducing.

The waiter's argv and both waits (opens after the exit, opens anyway at the bound) are tested against a stand-in opener
in `relaunch_tests.rs`.

## Testing it

`tests.rs` drives the real gate, the real thread, and the real channel against a `RecordingHost`, with the two
durations shrunk. That's what lets a test exercise the deadline without ending the test process — the trait's `exit` is
a recorded call, not `AppHandle::exit`.

The filtering policy lives in the GATE, not the host, so `RecordingHost` hands over an unfiltered registry and the
instant-op and settled-op cases are ordinary unit tests.
