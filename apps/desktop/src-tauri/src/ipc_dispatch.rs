//! Times each IPC command's dispatch, so a sync `#[tauri::command]` that holds the main thread
//! names itself in the log.
//!
//! The invoke handler runs on the thread that received the call (the main thread), and a sync
//! command's body runs inside it before it returns, while an async one is only spawned there. So
//! the time `handler(invoke)` takes is exactly what that command cost the main thread, and a slow
//! one is the "Not responding" ghost window on Windows (#1307) or a beach ball on macOS. Past
//! [`SLOW_DISPATCH`] it's a warning naming the command; any dispatch past [`NOTED_DISPATCH`] is a
//! `debug` line under the `ipc_dispatch` target, for measuring a flow such as opening Settings
//! (`RUST_LOG=ipc_dispatch=debug`).
//!
//! It also watches how deep the main thread's stack has gone, where that can run out: Windows gives
//! it 1 MB, and overflowing it ends the app. Each new depth is a `debug` line naming the command it
//! was seen after, and past half the stack a warning. The Windows E2E smoke reads the lines and
//! holds the app to that half (`scripts/e2e-windows.sh`). What a dispatch costs, and why:
//! `commands/DETAILS.md` § "What a dispatch costs the main thread".

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use tauri::Runtime;
use tauri::ipc::Invoke;

use crate::platform::StackUse;

/// Past this, a command's dispatch is worth a warning: a frame and more of the main thread.
const SLOW_DISPATCH: Duration = Duration::from_millis(50);
/// Past this, a dispatch is a `debug` line, for measuring.
const NOTED_DISPATCH: Duration = Duration::from_millis(1);

/// What a dispatch's duration is worth in the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Quiet,
    Noted,
    Slow,
}

fn verdict(took: Duration) -> Verdict {
    if took >= SLOW_DISPATCH {
        Verdict::Slow
    } else if took >= NOTED_DISPATCH {
        Verdict::Noted
    } else {
        Verdict::Quiet
    }
}

/// How much deeper the stack must go before it's worth another line, so a session writes a handful.
const NOTED_STACK_STEP: usize = 16 * 1024;

/// The deepest main-thread stack logged so far.
static NOTED_STACK_PEAK: AtomicUsize = AtomicUsize::new(0);

/// What a stack's depth is worth in the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StackVerdict {
    /// No deeper than what's logged, or barely.
    Known,
    Deeper,
    PastHalf,
}

/// Judges a stack's depth, given the deepest one already logged.
fn stack_verdict(stack: StackUse, noted_peak: usize) -> StackVerdict {
    if stack.peak < noted_peak + NOTED_STACK_STEP {
        StackVerdict::Known
    } else if stack.peak > stack.reserve / 2 {
        StackVerdict::PastHalf
    } else {
        StackVerdict::Deeper
    }
}

/// Logs the main thread's stack when it has gone deeper than any line so far. `command` is only the
/// last thing that ran: a window procedure may have gone that deep before it.
fn note_stack(command: &str) {
    let Some(stack) = crate::platform::stack_use() else {
        return;
    };
    let verdict = stack_verdict(stack, NOTED_STACK_PEAK.load(Ordering::Relaxed));
    if verdict == StackVerdict::Known {
        return;
    }
    NOTED_STACK_PEAK.store(stack.peak, Ordering::Relaxed);
    let (peak, reserve) = (stack.peak / 1024, stack.reserve / 1024);
    // `scripts/e2e-windows.sh` reads `main_stack_peak_kb`.
    if verdict == StackVerdict::PastHalf {
        log::warn!(target: "ipc_dispatch", "main_stack_peak_kb={peak} of {reserve}, seen after {command}: past half the main thread's stack");
    } else {
        log::debug!(target: "ipc_dispatch", "main_stack_peak_kb={peak} of {reserve}, seen after {command}");
    }
}

/// `handler`, logging any command whose dispatch held the calling thread past [`NOTED_DISPATCH`].
pub(crate) fn timed<R: Runtime>(
    handler: impl Fn(Invoke<R>) -> bool + Send + Sync + 'static,
) -> impl Fn(Invoke<R>) -> bool + Send + Sync + 'static {
    move |invoke| {
        // A copy, since the handler takes the invoke; the name is a few bytes.
        let command = invoke.message.command().to_owned();
        let started = Instant::now();
        let handled = handler(invoke);
        let took = started.elapsed();
        match verdict(took) {
            Verdict::Quiet => {}
            Verdict::Noted => {
                log::debug!(target: "ipc_dispatch", "{command} held the IPC thread for {took:.1?}");
            }
            Verdict::Slow => log::warn!(
                target: "ipc_dispatch",
                "{command} held the IPC thread (the main thread) for {took:.1?}: a sync command doing slow work, which should be async (`commands/CLAUDE.md`)"
            ),
        }
        note_stack(&command);
        handled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dispatch_is_judged_by_its_duration() {
        assert_eq!(verdict(Duration::from_micros(200)), Verdict::Quiet);
        assert_eq!(verdict(NOTED_DISPATCH), Verdict::Noted);
        assert_eq!(verdict(Duration::from_millis(49)), Verdict::Noted);
        assert_eq!(verdict(SLOW_DISPATCH), Verdict::Slow);
    }

    #[test]
    fn a_stack_is_logged_when_it_goes_deeper_and_warned_about_past_half() {
        const KB: usize = 1024;
        let at = |peak: usize| StackUse {
            peak,
            reserve: 1024 * KB,
        };
        assert_eq!(stack_verdict(at(100 * KB), 0), StackVerdict::Deeper);
        assert_eq!(stack_verdict(at(100 * KB), 100 * KB), StackVerdict::Known);
        assert_eq!(stack_verdict(at(108 * KB), 100 * KB), StackVerdict::Known);
        assert_eq!(stack_verdict(at(512 * KB), 100 * KB), StackVerdict::Deeper);
        assert_eq!(stack_verdict(at(600 * KB), 100 * KB), StackVerdict::PastHalf);
        assert_eq!(stack_verdict(at(600 * KB), 600 * KB), StackVerdict::Known);
    }
}
