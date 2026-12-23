//! The PAC's own text, which WinHTTP never hands over: fetched beside WinHTTP's evaluation, kept
//! per URL, and the answer it leads to. The rules are `pac/versioned_socks.rs`'s; what's here is
//! the fetching, the budget, and the memory. WinHTTP itself comes in as a closure, so every OS's
//! tests run all of it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use super::surroundings::Surroundings;
use crate::Refusal;
use crate::entries::Entry;
use crate::pac::versioned_socks::{names_socks, settle};

/// The biggest script read; real ones are a few KiB.
const SCRIPT_CAP: usize = 1 << 20;
/// Scripts kept before the memory starts over: a machine has one PAC, two with WPAD.
const SCRIPTS_KEPT: usize = 8;

/// The scripts read so far, by PAC URL.
pub(crate) struct Scripts {
    /// How long a script stands before it's fetched again.
    good_for: Duration,
    /// How long a fetch that got nothing stands, so a PAC server that hangs costs one budget and
    /// not one per host.
    retry_after: Duration,
    /// Which network this is, as `crate::pac`'s cache asks it.
    network: fn() -> u64,
    kept: Mutex<HashMap<String, Kept>>,
}

struct Kept {
    /// `None` when it couldn't be read.
    script: Option<Arc<str>>,
    network: u64,
    until: Instant,
}

impl Scripts {
    pub(crate) fn new(good_for: Duration, retry_after: Duration, network: fn() -> u64) -> Self {
        Self {
            good_for,
            retry_after,
            network,
            kept: Mutex::default(),
        }
    }

    /// What the PAC at `pac_url` answers for `url`, within `timeout`: Cmdr's own run of its script
    /// where it names a SOCKS proxy, else what `windows` says given the time it may take.
    pub(crate) fn answer(
        &self,
        pac_url: &str,
        url: &str,
        timeout: Duration,
        surroundings: Arc<dyn Surroundings>,
        windows: impl FnOnce(Duration) -> Option<Vec<Entry>> + Send + 'static,
    ) -> Option<Vec<Entry>> {
        let deadline = Instant::now() + timeout;
        let left = move || deadline.saturating_duration_since(Instant::now());
        let run = move |script: &str| match super::run(script, url, surroundings, left()) {
            Ok(entries) => Some(entries),
            Err(failure) => {
                log::warn!(target: "cmdr_http", "couldn't run the PAC, which names a SOCKS proxy: {failure:?}");
                None
            }
        };
        if let Some(script) = self.current(pac_url) {
            return settle(script.as_deref(), run, || windows(left()));
        }
        // ❗ Side by side, ❌ not in turn: each gets the whole budget, so a slow PAC server leaves
        // WinHTTP as long as it would have had alone, and a script that hangs WinHTTP is still read.
        let (sender, receiver) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name(String::from("cmdr-http-pac-os"))
            .spawn(move || {
                // Cmdr's own run may have answered already; nothing else to tell.
                let _ = sender.send(windows(timeout));
            });
        let script = self.fetch(pac_url, timeout);
        settle(script.as_deref(), run, || {
            spawned.ok()?;
            // The margin is for an answer already on its way when the budget ran out.
            receiver
                .recv_timeout(left() + Duration::from_millis(100))
                .ok()
                .flatten()
        })
    }

    /// What's known of a PAC whose evaluation never came back: refused when its script names a
    /// SOCKS proxy, `None` (couldn't run) otherwise.
    pub(crate) fn after_overrun(&self, pac_url: &str) -> Option<Vec<Entry>> {
        let script = self.current(pac_url).flatten()?;
        names_socks(&script).then(|| vec![Entry::Refused(Refusal::DroppedVersionedSocks)])
    }

    /// The script kept for `pac_url`, while it stands: `Some(None)` for one that couldn't be read.
    fn current(&self, pac_url: &str) -> Option<Option<Arc<str>>> {
        let network = (self.network)();
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.get(pac_url)
            .filter(|kept| kept.network == network && Instant::now() < kept.until)
            .map(|kept| kept.script.clone())
    }

    /// Fetches the script and keeps it. A fetch that gets nothing leaves the last script this
    /// network gave standing.
    fn fetch(&self, pac_url: &str, budget: Duration) -> Option<Arc<str>> {
        let network = (self.network)();
        let fetched: Option<Arc<str>> = fetch(pac_url, budget).map(Arc::from);
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let stands = if fetched.is_some() {
            self.good_for
        } else {
            self.retry_after
        };
        let script = fetched.or_else(|| {
            kept.get(pac_url)
                .filter(|kept| kept.network == network)
                .and_then(|kept| kept.script.clone())
        });
        // Fetched across a network change, it's this ask's alone.
        if (self.network)() == network {
            if kept.len() >= SCRIPTS_KEPT {
                kept.clear();
            }
            let until = Instant::now() + stands;
            kept.insert(
                pac_url.to_string(),
                Kept {
                    script: script.clone(),
                    network,
                    until,
                },
            );
        }
        script
    }
}

/// The PAC script's text, fetched direct (as WinHTTP's own fetch goes), within `budget`: `None`
/// when it can't be had in time (or wants the Windows sign-in, which reqwest doesn't speak).
pub(crate) fn fetch(pac_url: &str, budget: Duration) -> Option<String> {
    if budget.is_zero() {
        return None;
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    #[allow(
        clippy::disallowed_methods,
        reason = "fetching the PAC itself goes direct, as WinHTTP's own fetch does; this crate is the one door"
    )]
    let client = reqwest::Client::builder().no_proxy().timeout(budget).build().ok()?;
    runtime.block_on(async {
        let mut response = client.get(pac_url).send().await.ok()?.error_for_status().ok()?;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            body.extend_from_slice(&chunk);
            if body.len() > SCRIPT_CAP {
                return None;
            }
        }
        Some(String::from_utf8_lossy(&body).into_owned())
    })
}

#[cfg(test)]
#[path = "script_source_test.rs"]
mod tests;
