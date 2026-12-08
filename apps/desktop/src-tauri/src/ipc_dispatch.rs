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

use std::time::{Duration, Instant};

use tauri::Runtime;
use tauri::ipc::Invoke;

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
}
