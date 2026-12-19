//! Reach the running Cmdr's agent socket, starting Cmdr with no window when nobody's running it.
//! Every way this can end short of a connection is a typed [`Unreachable`], which `cmdr mcp`
//! hands the agent as `data.reason` (`unreachable.rs`).

use std::time::{Duration, Instant};

use crate::locate::Place;
use crate::platform::{self, ConnectError, Connection};

/// How long a cold start gets to bring the socket up. A cold launch shows a window in about two
/// seconds on an Apple silicon Mac; the rest is headroom for a busy or older one, inside the 30 s
/// an MCP client typically gives `initialize`.
const START_BUDGET: Duration = Duration::from_secs(20);

/// How often to look for the socket while Cmdr starts.
const POLL_EVERY: Duration = Duration::from_millis(50);

/// Why `cmdr mcp` couldn't reach Cmdr. [`Unreachable::token`] is what a caller branches on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unreachable {
    /// No data dir to look in: no `HOME` (or `APPDATA`), and no `CMDR_DATA_DIR`.
    NoDataDir,
    /// The data dir is so deep the socket path overflows the kernel's limit.
    AddressTooLong,
    /// Nothing to start: no bundle answered `open`.
    NotFound,
    /// Cmdr was started, but it didn't come up in [`START_BUDGET`].
    DidNotStart,
    /// Cmdr is running, but it isn't listening for agents (the setting is off).
    NotAccepting,
    /// Cmdr isn't running, and this copy of the command can't start it: it isn't inside a bundle
    /// (and no `CMDR_BUNDLE_ID` names one), or no bundle ships it on this OS yet.
    CantStartHere,
    /// Something answers at the address, but it isn't this user's Cmdr, or the connection broke
    /// on the way in.
    CouldNotConnect,
}

impl Unreachable {
    /// The token in the JSON-RPC error's `data.reason`.
    pub(crate) fn token(self) -> &'static str {
        match self {
            Unreachable::NoDataDir => "noDataDir",
            Unreachable::AddressTooLong => "addressTooLong",
            Unreachable::NotFound => "cmdrNotFound",
            Unreachable::DidNotStart => "cmdrDidNotStart",
            Unreachable::NotAccepting => "notAcceptingAgents",
            Unreachable::CantStartHere => "cmdrNotRunning",
            Unreachable::CouldNotConnect => "couldNotConnect",
        }
    }

    /// The sentence a person (or the agent) reads: what happened and what to do next.
    pub(crate) fn message(self) -> &'static str {
        match self {
            Unreachable::NoDataDir => {
                "Can't tell where Cmdr keeps its data: neither HOME nor CMDR_DATA_DIR is set for this command."
            }
            Unreachable::AddressTooLong => {
                "Cmdr's data folder is too deep for a local socket. Point CMDR_DATA_DIR at a shorter path, or use the default one."
            }
            Unreachable::NotFound => {
                "Couldn't find Cmdr to start it. Install it from https://getcmdr.com, then try again."
            }
            Unreachable::DidNotStart => "Cmdr didn't start in time. Open Cmdr, then try again.",
            Unreachable::NotAccepting => {
                "Cmdr is running but isn't accepting agents. Turn on Settings > AI > MCP server in Cmdr, then try again."
            }
            Unreachable::CantStartHere => {
                "Cmdr isn't running, and this copy of the command can't start it. Open Cmdr, then try again."
            }
            Unreachable::CouldNotConnect => {
                "Couldn't connect to Cmdr: something else answered at its address, or the connection broke. Quit and reopen Cmdr, then try again."
            }
        }
    }
}

/// Connect to the socket; when nobody listens, start Cmdr (unless it's already running) and wait
/// for it.
pub(crate) fn connect_or_start(place: &Place) -> Result<Connection, Unreachable> {
    let data_dir = place.data_dir.as_deref().ok_or(Unreachable::NoDataDir)?;
    match platform::connect(data_dir) {
        Ok(connection) => return Ok(connection),
        Err(ConnectError::NotListening) => {}
        Err(other) => return Err(other.into()),
    }
    if platform::already_running(place) {
        return Err(Unreachable::NotAccepting);
    }
    platform::start(place)?;
    let deadline = Instant::now() + START_BUDGET;
    while Instant::now() < deadline {
        std::thread::sleep(POLL_EVERY);
        match platform::connect(data_dir) {
            Ok(connection) => return Ok(connection),
            Err(ConnectError::NotListening) => {}
            Err(other) => return Err(other.into()),
        }
    }
    match platform::already_running(place) {
        true => Err(Unreachable::NotAccepting),
        false => Err(Unreachable::DidNotStart),
    }
}

impl From<ConnectError> for Unreachable {
    fn from(error: ConnectError) -> Self {
        match error {
            ConnectError::NotListening => Unreachable::DidNotStart,
            ConnectError::AddressTooLong => Unreachable::AddressTooLong,
            ConnectError::NotOurs | ConnectError::Other => Unreachable::CouldNotConnect,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reason_has_its_own_token() {
        let all = [
            Unreachable::NoDataDir,
            Unreachable::AddressTooLong,
            Unreachable::NotFound,
            Unreachable::DidNotStart,
            Unreachable::NotAccepting,
            Unreachable::CantStartHere,
            Unreachable::CouldNotConnect,
        ];
        let mut tokens: Vec<&str> = all.iter().map(|why| why.token()).collect();
        tokens.sort_unstable();
        tokens.dedup();
        assert_eq!(tokens.len(), all.len());
        for why in all {
            let message = why.message().to_lowercase();
            // allowed-error-string-match: checks our own copy for the style guide's banned words
            assert!(!message.contains("error") && !message.contains("failed"), "{message}");
        }
    }

    #[test]
    fn no_data_dir_is_answered_before_anything_is_started() {
        let place = Place {
            bundle: None,
            bundle_id_override: None,
            data_dir: None,
        };
        assert_eq!(connect_or_start(&place).err(), Some(Unreachable::NoDataDir));
    }
}
