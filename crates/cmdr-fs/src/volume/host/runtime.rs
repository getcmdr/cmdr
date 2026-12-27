//! The tokio runtime a backend spawns background work onto.
//!
//! This seam is a real [`Handle`], not a trait. A backend needs to abort the
//! task it spawned (a watcher that has to stop when its volume unmounts), so it
//! needs a `JoinHandle`; wrapping that in a trait would rebuild tokio's API
//! badly. The host injects its own handle so there is exactly ONE thread pool in
//! the process.
//!
//! ## ❌ Never `tokio::spawn` background work from a backend
//!
//! `tokio::spawn` INHERITS an ambient runtime; [`VolumeHost::runtime`] RESOLVES
//! one. Backends routinely start tasks from places with no reactor running — a
//! `notify` watcher's OS thread, an SMB watcher thread, the app's synchronous
//! startup hook — and `tokio::spawn` panics there. Spawn background work through
//! the seam:
//!
//! ```text
//! let task = self.host.runtime().spawn(async move { … });
//! ```
//!
//! ## What has to run here, and what doesn't
//!
//! The question is whether anything outlives the call that started it. An Ask
//! Cmdr turn runs on a runtime of its own that ends with the turn, taking every
//! task and every socket opened on it along.
//!
//! - **Outlives the call: here.** A loop, a watchdog, a reconnect, a cleanup
//!   nobody waits for. ❗ And **a connection that is kept**: a socket belongs to
//!   the runtime that DIALED it, and protocol crates (`russh`, `smb2`, `hyper`)
//!   start their own loops with a bare `tokio::spawn` inside the dial. So the
//!   dial itself goes through [`run_on`].
//! - **Ends with the call: anywhere.** A `spawn_blocking` the caller awaits, a
//!   timer, a probe that opens a connection and closes it before answering.
//!
//! ## Thread scheduling class is NOT this seam's business
//!
//! ❌ Nothing here lowers a thread's QoS, and neither should a backend's spawned
//! task. A class sticks to a thread for its whole life, so setting one on a
//! pooled runtime worker leaks it onto whatever unrelated work lands there next.
//! A backend that needs a low-priority thread creates a **dedicated**
//! `std::thread` and calls [`crate::thread_qos`] at the top of its body.
//!
//! ## The fallback runtime
//!
//! With nothing injected, the first call lazily builds one multi-threaded
//! runtime and every later call reuses it. That's what keeps test binaries,
//! benches, and CLI tools working with a [`VolumeHost::detached`]; the shipped
//! app always injects, before any volume is constructed.
//!
//! The browser build (`wasm32`) has no threads to build one on; its runtime is the
//! page's own event loop ([`crate::rt::Runtime`], the type this seam hands out on
//! every target), so that's the fallback there.
//!
//! [`VolumeHost::runtime`]: super::VolumeHost::runtime
//! [`VolumeHost::detached`]: super::VolumeHost::detached

#[cfg(cmdr_host)]
use std::sync::OnceLock;

use crate::rt::Runtime as Handle;
#[cfg(cmdr_host)]
use tokio::runtime::{Builder, Runtime};

/// Built on first use, only when no host injected a handle. Never dropped: tasks
/// spawned onto it outlive any scope we could tie it to.
#[cfg(cmdr_host)]
static FALLBACK: OnceLock<Runtime> = OnceLock::new();

/// Test seam: whether anything in this process has built the shared fallback.
/// A harness that runs many inputs in one process (a fuzz target) asserts it
/// stays unbuilt, since tasks spawned onto it outlive the input that spawned
/// them, on threads its own paused clock doesn't stop.
#[cfg(all(cmdr_host, any(test, feature = "testing")))]
pub fn fallback_runtime_built() -> bool {
    FALLBACK.get().is_some()
}

/// Runs `work` here, with `runtime` as the one it spawns and dials on: whatever
/// it leaves behind, a protocol crate's own loops and sockets included, belongs to
/// `runtime` rather than to the caller's (module docs).
///
/// `work` is still the caller's to poll and to drop, so cancelling works as if it
/// had been awaited bare, and it may borrow. ❗ Boxed, ❌ not an `async fn` holding
/// it by value: a copy nests several of these on one worker's stack.
#[cfg(cmdr_host)]
pub fn run_on<F: Future>(runtime: Handle, work: F) -> impl Future<Output = F::Output> {
    let mut work = Box::pin(work);
    std::future::poll_fn(move |cx| {
        let _on_runtime = runtime.enter();
        work.as_mut().poll(cx)
    })
}

/// The page has one event loop, so everything is on it already.
#[cfg(target_family = "wasm")]
pub fn run_on<F: Future>(_runtime: Handle, work: F) -> impl Future<Output = F::Output> {
    work
}

/// The injected runtime, or the page's event loop (module docs).
#[cfg(target_family = "wasm")]
pub(super) fn resolve(injected: Option<&Handle>) -> Handle {
    injected.cloned().unwrap_or_default()
}

/// The injected handle, or the shared fallback.
#[cfg(cmdr_host)]
pub(super) fn resolve(injected: Option<&Handle>) -> Handle {
    if let Some(handle) = injected {
        return handle.clone();
    }
    FALLBACK
        .get_or_init(|| {
            log::debug!(
                target: "volume",
                "no runtime injected; building the volume host's shared fallback"
            );
            Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("building the volume host's fallback tokio runtime")
        })
        .handle()
        .clone()
}

#[cfg(all(test, cmdr_host))]
#[path = "runtime_test.rs"]
mod runtime_test;
