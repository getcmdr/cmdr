//! Cmdr's own PAC runner: `FindProxyForURL` in an embedded JavaScript engine (sandbolt), for the
//! Windows builds whose WinHTTP drops a PAC's versioned SOCKS answers (#1813,
//! `pac/versioned_socks.rs`).
//!
//! ❗ The script is untrusted: on a network with WPAD, whoever runs it can hand one over. It gets
//! the language and the PAC helpers (`helpers.rs`), nothing else: no files, no network but the
//! helpers' name lookups (counted, [`MAX_LOOKUPS`]), and hard limits on time, memory, and stack
//! that it can't catch. Every way it can go wrong is a [`Failure`], ❌ never an answer.
//!
//! Ships on Windows only; every OS's tests build it. Which engine and why: `DETAILS.md` § "The
//! engine".

mod answer;
mod calendar;
mod helpers;
pub(crate) mod script_source;
pub(crate) mod surroundings;

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime};

use reqwest::Url;
use sandbolt::{Clock, Engine, EngineError, Handle, ValueType};

use crate::entries::Entry;
use helpers::Helpers;
use surroundings::Surroundings;

/// The most a script may hold. A real PAC is a few KiB, a big one a table of a few thousand hosts.
const HEAP_LIMIT: usize = 64 << 20;
/// The stack for the script's own calls; a script past it gets a `RangeError`.
const SCRIPT_STACK: usize = 1 << 20;
/// The runner thread's stack: room for the engine's own recursion, which it caps at 768 KiB.
const THREAD_STACK: usize = 4 << 20;
/// The most names one run may look up, as Chromium caps it: lookups are the one thing a script can
/// make this machine send.
pub(crate) const MAX_LOOKUPS: usize = 20;
/// How long past its deadline a run may take to come back. The engine stops itself (26 ms late at
/// worst over the hostile scripts in `DETAILS.md` § "The engine"); this is for a bug in it.
const GRACE: Duration = Duration::from_millis(250);

/// Why a run gave no answer. ❌ None of them means "direct".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    /// The script doesn't parse, throws, recurses too deep, or defines no `FindProxyForURL`.
    Broken,
    /// It ran past its budget, a lookup's wait included.
    TooSlow,
    /// It wanted more than [`HEAP_LIMIT`].
    TooMuchMemory,
    /// It wanted more than [`MAX_LOOKUPS`] names.
    TooManyLookups,
    /// It returned something other than a proxy list.
    NoAnswer,
    /// It returned a list whose first choice Cmdr can't read.
    Unreadable,
    /// It has a `FindProxyForURLEx`, which Windows asks first and Cmdr has no helpers for.
    ExtendedOnly,
}

/// Runs the PAC `script` for `url` and reads its answer, giving up after `budget`.
pub(crate) fn run(
    script: &str,
    url: &str,
    surroundings: Arc<dyn Surroundings>,
    budget: Duration,
) -> Result<Vec<Entry>, Failure> {
    let deadline = Instant::now() + budget;
    let (script, url) = (script.to_string(), url.to_string());
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name(String::from("cmdr-http-pac-script"))
        .stack_size(THREAD_STACK)
        .spawn(move || {
            // The receiver may have given up already; nothing else to tell.
            let _ = sender.send(run_here(&script, &url, surroundings, deadline));
        })
        .map_err(|_| Failure::Broken)?;
    receiver.recv_timeout(budget + GRACE).unwrap_or_else(|gone| match gone {
        mpsc::RecvTimeoutError::Timeout => Err(Failure::TooSlow),
        // The runner panicked.
        mpsc::RecvTimeoutError::Disconnected => Err(Failure::Broken),
    })
}

/// [`run`], on this thread.
fn run_here(
    script: &str,
    url: &str,
    surroundings: Arc<dyn Surroundings>,
    deadline: Instant,
) -> Result<Vec<Entry>, Failure> {
    let host = bare_host(url).ok_or(Failure::Broken)?;
    let now = surroundings.now();
    let helpers = Arc::new(Helpers::new(surroundings, now.clone(), deadline));
    let mut engine = Engine::builder()
        .heap_limit(HEAP_LIMIT)
        .stack_limit(SCRIPT_STACK)
        .clock(ScriptClock::from(&now))
        .time_zone(offset_text(now.offset()))
        .build()
        .map_err(failure_of)?;
    engine.set_deadline(deadline.saturating_duration_since(Instant::now()));

    let result = find_proxy(&mut engine, script, url, &host, &helpers);
    // ❗ Before the script's own outcome, which may have swallowed the helper's error.
    if let Some(failure) = helpers.failure() {
        return Err(failure);
    }
    answer::read(&result?)
}

/// What `FindProxyForURL(url, host)` returned, as the proxy list's text.
fn find_proxy(
    engine: &mut Engine,
    script: &str,
    url: &str,
    host: &str,
    helpers: &Arc<Helpers>,
) -> Result<String, Failure> {
    engine
        .scope(|scope| helpers::define(scope, helpers))
        .map_err(failure_of)?;
    engine.run(script).map_err(failure_of)?;
    let extended: bool = engine
        .eval("typeof FindProxyForURLEx === 'function'")
        .map_err(failure_of)?;
    if extended {
        return Err(Failure::ExtendedOnly);
    }
    engine
        .eval_with("FindProxyForURL", |scope, function| {
            let returned: Handle<'_> = scope.call(function, (), (url, host))?;
            Ok(match scope.type_of(returned) {
                // The PAC format's own spelling of "no proxy".
                ValueType::Null => Some(String::from("DIRECT")),
                ValueType::String => scope.as_utf8_lossy(returned),
                _ => None,
            })
        })
        .map_err(failure_of)?
        .ok_or(Failure::NoAnswer)
}

fn failure_of(error: EngineError) -> Failure {
    match error {
        EngineError::DeadlineExceeded { .. } | EngineError::Interrupted { .. } => Failure::TooSlow,
        EngineError::OutOfMemory { .. } => Failure::TooMuchMemory,
        _ => Failure::Broken,
    }
}

/// `url`'s host as browsers hand it to a PAC: an IPv6 address without its brackets.
fn bare_host(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    Some(match url.host()? {
        url::Host::Ipv6(address) => address.to_string(),
        host => host.to_string(),
    })
}

/// `offset` as the `±HH:MM` the engine takes for a time zone.
fn offset_text(offset: jiff::tz::Offset) -> String {
    let minutes = offset.seconds() / 60;
    let sign = if minutes < 0 { '-' } else { '+' };
    let minutes = minutes.abs();
    format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60)
}

/// The script's clock: the run's `now`, moving on from there.
struct ScriptClock {
    start: SystemTime,
    started: Instant,
}

impl From<&jiff::ZonedDateTime> for ScriptClock {
    fn from(now: &jiff::ZonedDateTime) -> Self {
        Self {
            // Before 1970 only on a machine with no clock to speak of.
            start: SystemTime::UNIX_EPOCH
                + Duration::from_millis(u64::try_from(now.timestamp().as_millisecond()).unwrap_or_default()),
            started: Instant::now(),
        }
    }
}

impl Clock for ScriptClock {
    fn system_time(&mut self) -> SystemTime {
        self.start + self.started.elapsed()
    }

    fn monotonic(&mut self) -> Duration {
        self.started.elapsed()
    }
}

#[cfg(test)]
#[path = "own_runner_test.rs"]
mod tests;
