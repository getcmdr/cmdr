//! What an E2E spec steers in the assistant's fakes (`e2e_fake.rs`): which script a wake plays, and whether the "Tell me
//! about this" take holds before its last delta. Set by `playwright-e2e` commands (`commands/e2e.rs`).

use std::sync::LazyLock;
use std::sync::atomic::{AtomicU8, Ordering};

/// Whether the "Tell me about this" AI take's paced fake holds before its last delta, under
/// `CMDR_E2E_ABOUT_VERDICT_PACE=<ms>,held` (`e2e_fake.rs`). Starts held; the
/// `playwright-e2e` command `hold_about_verdict` releases and re-arms it, so a spec ends a held
/// take by an order it controls. A release reaches a take already holding and every later one,
/// until re-armed. Strictly additive: nothing reads it without that pace.
static ABOUT_VERDICT_HELD: LazyLock<tokio::sync::watch::Sender<bool>> =
    LazyLock::new(|| tokio::sync::watch::channel(true).0);

/// Hold (`true`) or release (`false`) the AI take's paced fake.
pub fn set_about_verdict_held(held: bool) {
    ABOUT_VERDICT_HELD.send_replace(held);
}

/// What a paced fake's hold watches.
pub fn about_verdict_hold() -> tokio::sync::watch::Receiver<bool> {
    ABOUT_VERDICT_HELD.subscribe()
}

/// Which script the WAKE slot's fake assistant plays, set by the `playwright-e2e`
/// `force_agent_wake` command.
///
/// A wake can end three materially different ways, and each has a surface a spec has to be
/// able to reach: an ordinary reply (a thread appears), nothing to suggest (the thread goes
/// away again), and a staged proposal (the toast). None of them is reachable from a scripted
/// reply alone, because two of the three are decided by a TOOL CALL.
///
/// **Strictly additive**: it only picks between scripts of a fake that exists solely under
/// `CMDR_E2E_ASK_CMDR_FAKE`. Left at its default, the wake path is exactly what it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeFakeScript {
    /// "I had a look at what changed." A thread, and nothing staged.
    Reply,
    /// Calls `nothing_to_suggest`, so the wake deletes its own thread.
    Quiet,
    /// Calls `propose_suggestions`, so the wake leaves something to review.
    Propose,
}

/// The selected script, as its discriminant. An atomic rather than a lock: it is written by
/// an IPC command and read on the wake thread, and neither may wait on the other.
static WAKE_FAKE_SCRIPT: AtomicU8 = AtomicU8::new(0);

/// Point the next wake's scripted fake at one of the three scripts.
pub fn set_wake_fake_script(script: WakeFakeScript) {
    let value = match script {
        WakeFakeScript::Reply => 0,
        WakeFakeScript::Quiet => 1,
        WakeFakeScript::Propose => 2,
    };
    WAKE_FAKE_SCRIPT.store(value, Ordering::Relaxed);
}

/// Which script the wake slot's fake should play. Always [`WakeFakeScript::Reply`] in
/// production: only the feature-gated force-wake command ever sets it, and the fake itself is
/// unreachable without `CMDR_E2E_ASK_CMDR_FAKE`.
pub fn wake_fake_script() -> WakeFakeScript {
    match WAKE_FAKE_SCRIPT.load(Ordering::Relaxed) {
        1 => WakeFakeScript::Quiet,
        2 => WakeFakeScript::Propose,
        _ => WakeFakeScript::Reply,
    }
}
