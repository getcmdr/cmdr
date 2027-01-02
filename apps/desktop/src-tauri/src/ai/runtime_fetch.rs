//! Downloading the pinned llama.cpp runtime: with the model when local AI is set up ([`install`]), and
//! by itself when a start finds another release ([`refresh_in_background`]).
//!
//! The archive (about 6 MB) stays in memory until its SHA-256 matches, and the bytes that were checked
//! are the bytes that get unpacked. So there's no partial file to resume or clean up, and nothing
//! unverified is ever on the disk. `ai/DETAILS.md` § The downloaded runtime.

use std::time::Duration;

use futures_util::StreamExt;

use super::extract::{PinnedState, RuntimeError, commit_pinned, discard_staged, ensure_pinned_runtime, stage_pinned};
use super::runtime_pin::{PinnedRuntime, is_from_an_earlier_cmdr};
use super::state::{MANAGER, ManagerState, ServerEvent, announce, installed_model, is_model_complete};
use crate::ignore_poison::IgnorePoison;

/// How long the server may stay silent, connecting or between two chunks.
const SILENCE_LIMIT: Duration = Duration::from_secs(30);

/// How long the whole download may take: 6 MB at 7 kB/s. A server that trickles can't hold up a setup.
const TIME_LIMIT: Duration = Duration::from_secs(15 * 60);

/// How soon a cancel is noticed while nothing arrives.
const CANCEL_CHECK_EVERY: Duration = Duration::from_millis(200);

/// Whether a download's reason is gone. Takes the locked state, so the last look and the commit can
/// share one critical section: a cancel or a delete never loses to a runtime that lands after it.
type CancelCheck = fn(&ManagerState) -> bool;

/// Why the runtime didn't arrive.
#[derive(Debug, thiserror::Error)]
pub(super) enum FetchError {
    #[error("cancelled")]
    Cancelled,
    #[error("couldn't reach the download server: {0}")]
    Request(#[from] reqwest::Error),
    #[error("the download server answered {0}")]
    Status(reqwest::StatusCode),
    #[error("the download server sent something of another size")]
    WrongSize,
    #[error(transparent)]
    Store(#[from] RuntimeError),
    #[error("unpacking stopped: {0}")]
    Unpacking(#[from] tauri::Error),
}

/// Downloads the pinned runtime and puts it in place, unless it's there already. Answers how many
/// bytes that took.
pub(super) async fn install(
    pin: &'static PinnedRuntime,
    is_cancelled: CancelCheck,
    on_bytes: impl FnMut(u64),
) -> Result<u64, FetchError> {
    let fetching = with_manager(|m| m.runtime_fetching.clone()).unwrap_or_default();
    let is_cancelled_now = || with_manager(|m| is_cancelled(m)).unwrap_or(true);
    let Some(_fetching) = unless_cancelled(is_cancelled_now, fetching.lock()).await else {
        return Err(FetchError::Cancelled);
    };
    let in_place = with_manager(|m| {
        // A running server was checked when it started, and its files stay put.
        m.child_pid.is_some()
            || matches!(
                ensure_pinned_runtime(pin, &m.ai_dir, is_from_an_earlier_cmdr),
                Ok(PinnedState::Current)
            )
    });
    if in_place == Some(true) {
        return Ok(0);
    }
    fetch_and_commit(pin, is_cancelled, on_bytes).await?;
    Ok(pin.size_bytes)
}

/// Downloads the pinned runtime for the next start, quietly: local AI keeps working with the one it
/// has. Does nothing while a download is under way. One that doesn't work is tried again at the next
/// start, and it stops when local AI is turned off or deleted.
pub(super) fn refresh_in_background(pin: &'static PinnedRuntime) {
    tauri::async_runtime::spawn(async move {
        let fetching = with_manager(|m| m.runtime_fetching.clone()).unwrap_or_default();
        let Ok(_fetching) = fetching.try_lock() else { return };
        // Like the model download: egress, so it reads the policy fresh.
        if super::managed::local_ai_allowed(&*crate::managed_policy::for_egress().await).is_err() {
            return;
        }
        match fetch_and_commit(pin, |m| !is_wanted(m), |_bytes| {}).await {
            Ok(()) => log::info!("AI: downloaded the llama-server runtime this version of Cmdr uses"),
            Err(FetchError::Cancelled) => log::debug!("AI: local AI is off, so its runtime stays as it is"),
            Err(e) => {
                log::warn!("AI: couldn't download the llama-server runtime, trying again at the next start: {e}")
            }
        }
    });
}

/// Whether local AI is still set up and picked.
fn is_wanted(m: &ManagerState) -> bool {
    // The model on disk, not `state.installed`: that flag is lost with a set-aside `ai-state.json`, and
    // the install works on without it (`is_fully_installed`).
    m.provider == "local" && is_model_complete(m, installed_model(m))
}

fn with_manager<T>(f: impl FnOnce(&mut ManagerState) -> T) -> Option<T> {
    MANAGER.lock_ignore_poison().as_mut().map(f)
}

/// The caller holds [`ManagerState::runtime_fetching`].
async fn fetch_and_commit(
    pin: &'static PinnedRuntime,
    is_cancelled: CancelCheck,
    on_bytes: impl FnMut(u64),
) -> Result<(), FetchError> {
    let is_cancelled_now = || with_manager(|m| is_cancelled(m)).unwrap_or(true);
    let archive = fetch(&client()?, &pin.url, pin.size_bytes, is_cancelled_now, on_bytes).await?;
    // No manager means the app is on its way out.
    let ai_dir = with_manager(|m| m.ai_dir.clone()).ok_or(FetchError::Cancelled)?;
    tauri::async_runtime::spawn_blocking(move || stage_pinned(pin, &archive, &ai_dir)).await??;

    // Under one lock with the last look at the cancel, so a deleted local AI doesn't come back.
    let (committed, events) =
        with_manager(|m| (commit(m, is_cancelled), m.events.clone())).ok_or(FetchError::Cancelled)?;
    if committed? == Repaired::Yes {
        // Settings re-reads the Server row, which said "Couldn't start".
        announce(events.as_ref(), ServerEvent::Down);
    }
    Ok(())
}

/// Whether a commit made up for a start that didn't work.
#[derive(Debug, PartialEq, Eq)]
enum Repaired {
    Yes,
    No,
}

/// Commits a staged runtime, and lets a start that lacked one be tried again.
fn commit(m: &mut ManagerState, is_cancelled: CancelCheck) -> Result<Repaired, FetchError> {
    if is_cancelled(m) {
        discard_staged(&m.ai_dir);
        return Err(FetchError::Cancelled);
    }
    commit_pinned(&m.ai_dir, m.child_pid.is_some())?;
    let repaired = if m.start_failed { Repaired::Yes } else { Repaired::No };
    m.start_failed = false;
    m.changes.send_replace(());
    Ok(repaired)
}

/// Redirects are refused: our host serves the file itself, so one is a captive portal's.
fn client() -> reqwest::Result<reqwest::Client> {
    cmdr_http::client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(SILENCE_LIMIT)
        .read_timeout(SILENCE_LIMIT)
        .timeout(TIME_LIMIT)
        .build()
}

/// Reads exactly `size` bytes of `url` into memory, never more. Judging them is the caller's.
async fn fetch(
    client: &reqwest::Client,
    url: &str,
    size: u64,
    is_cancelled: impl Fn() -> bool,
    mut on_bytes: impl FnMut(u64),
) -> Result<Vec<u8>, FetchError> {
    let download = async {
        let response = client.get(url).send().await?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(FetchError::Status(response.status()));
        }
        if response.content_length().is_some_and(|length| length != size) {
            return Err(FetchError::WrongSize);
        }
        let mut body = Vec::new();
        let mut chunks = response.bytes_stream();
        while let Some(chunk) = chunks.next().await {
            let chunk = chunk?;
            if (body.len() + chunk.len()) as u64 > size {
                return Err(FetchError::WrongSize);
            }
            body.extend_from_slice(&chunk);
            on_bytes(body.len() as u64);
        }
        if body.len() as u64 == size {
            Ok(body)
        } else {
            Err(FetchError::WrongSize)
        }
    };
    unless_cancelled(is_cancelled, download)
        .await
        .unwrap_or(Err(FetchError::Cancelled))
}

/// Waits for `work`, or answers `None` soon after a cancel, whatever `work` is waiting for.
async fn unless_cancelled<T>(is_cancelled: impl Fn() -> bool, work: impl Future<Output = T>) -> Option<T> {
    let cancelled = async {
        while !is_cancelled() {
            tokio::time::sleep(CANCEL_CHECK_EVERY).await;
        }
    };
    tokio::select! {
        biased;
        () = cancelled => None,
        result = work => Some(result),
    }
}

#[cfg(test)]
#[path = "runtime_fetch_test.rs"]
mod tests;
