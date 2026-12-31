//! Reach the running Cmdr's agent socket, starting Cmdr with no window when nobody's running it.
//! Every way this can end short of a connection is a typed [`Unreachable`], which `cmdr mcp`
//! hands the agent as `data.refusal` (`unreachable.rs`).

use std::borrow::Cow;
use std::time::{Duration, Instant};

use cmdr_cli::address::MAX_SOCKET_PATH_BYTES;

use crate::locate::Place;
use crate::platform::{self, ConnectError, Connection};

/// How long a cold start gets to bring the socket up. A cold launch shows a window in about two
/// seconds on an Apple silicon Mac; the rest is headroom for a busy or older one, inside the 30 s
/// an MCP client typically gives `initialize`.
const START_BUDGET: Duration = Duration::from_secs(20);

/// How often to look for the socket while Cmdr starts.
const POLL_EVERY: Duration = Duration::from_millis(50);

/// Why `cmdr` couldn't reach Cmdr. [`Unreachable::token`] is what a caller branches on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unreachable {
    /// No data dir to look in: no `HOME` (or `APPDATA`), and no `CMDR_DATA_DIR`.
    NoDataDir,
    /// The data dir is so deep the socket path overflows the kernel's limit.
    AddressTooLong,
    /// Starting Cmdr didn't work: no bundle answered `open`, or this process may not run it.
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
    /// Cmdr took the connection and never answered `initialize` (`forward::HELLO_LIMIT`). A verb's alone:
    /// whoever runs `cmdr mcp` has a limit of its own.
    NotResponding,
    /// The OS refused this process Cmdr's address: a sandbox around the shell, most likely.
    SocketBlocked,
    /// The Cmdr that answered doesn't say how a verb ended (`cmdr_cli::answer_code`), so no verb runs
    /// there. `cmdr mcp` never asks.
    TooOld,
}

impl Unreachable {
    /// The token in the JSON-RPC error's `data.refusal`.
    pub(crate) fn token(self) -> &'static str {
        match self {
            Unreachable::NoDataDir => "noDataDir",
            Unreachable::AddressTooLong => "addressTooLong",
            Unreachable::NotFound => "cmdrNotFound",
            Unreachable::DidNotStart => "cmdrDidNotStart",
            Unreachable::NotAccepting => "notAcceptingAgents",
            Unreachable::CantStartHere => "cmdrNotRunning",
            Unreachable::CouldNotConnect => "couldNotConnect",
            Unreachable::NotResponding => "cmdrNotResponding",
            Unreachable::SocketBlocked => "socketBlocked",
            Unreachable::TooOld => "cmdrTooOld",
        }
    }

    /// The sentence a person (or the agent) reads: what happened and what to do next.
    /// `place` is where Cmdr was looked for, for the one that names the address to allow.
    pub(crate) fn message(self, place: &Place) -> Cow<'static, str> {
        let fixed = match self {
            Unreachable::NoDataDir => {
                "Can't tell where Cmdr keeps its data: neither HOME nor CMDR_DATA_DIR is set for this command."
            }
            Unreachable::AddressTooLong => {
                let address = place.data_dir.as_deref().map(platform::address).unwrap_or_default();
                return Cow::Owned(format!(
                    "Cmdr listens in its data folder, at {address}. That path's length is {}, over the system's limit of {MAX_SOCKET_PATH_BYTES}, so nothing can reach it. Set CMDR_DATA_DIR to a folder with a shorter path, for Cmdr and for this command alike, and open Cmdr again. It starts with fresh settings there.",
                    address.len()
                ));
            }
            Unreachable::NotFound => {
                "Couldn't start Cmdr from here. If it's installed, open it by hand. If not, get it from https://getcmdr.com. Then try again."
            }
            Unreachable::DidNotStart => "Cmdr didn't start in time. Open Cmdr, then try again.",
            Unreachable::NotAccepting => {
                "Cmdr is running but isn't accepting agents. Turn on Settings > AI > MCP server in Cmdr (or ask whoever manages this computer, if the switch is locked), then try again."
            }
            Unreachable::CantStartHere => {
                "Cmdr isn't running, and this copy of the command can't start it. Open Cmdr, then try again."
            }
            Unreachable::CouldNotConnect => {
                "Couldn't connect to Cmdr: something else answered at its address, or the connection broke. Quit and reopen Cmdr, then try again."
            }
            Unreachable::NotResponding => {
                "Cmdr is running but doesn't answer, so nothing happened. If its window doesn't react either, quit and reopen Cmdr, then try again."
            }
            Unreachable::TooOld => {
                "The Cmdr that's running is older than this command, so nothing happened. Quit and reopen Cmdr, or update it, then try again."
            }
            Unreachable::SocketBlocked => {
                let address = place.data_dir.as_deref().map(platform::address).unwrap_or_default();
                return Cow::Owned(format!(
                    "This command isn't allowed to connect to Cmdr, probably because it runs in a sandbox. Allow it to open {address}, then try again."
                ));
            }
        };
        Cow::Borrowed(fixed)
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
            ConnectError::Blocked => Unreachable::SocketBlocked,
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
            Unreachable::NotResponding,
            Unreachable::SocketBlocked,
            Unreachable::TooOld,
        ];
        let mut tokens: Vec<&str> = all.iter().map(|why| why.token()).collect();
        tokens.sort_unstable();
        tokens.dedup();
        assert_eq!(tokens.len(), all.len());
        for why in all {
            let message = why.message(&place_on("/data")).to_lowercase();
            // allowed-error-string-match: checks our own copy for the style guide's banned words
            assert!(!message.contains("error") && !message.contains("failed"), "{message}");
        }
    }

    fn place_on(data_dir: &str) -> Place {
        Place {
            bundle: None,
            bundle_id_override: None,
            data_dir: Some(data_dir.into()),
        }
    }

    /// A long account name is enough: the default folder leaves it 23 characters on a Mac.
    #[cfg(unix)]
    #[test]
    fn a_path_thats_too_long_says_by_how_much_and_what_to_do() {
        let place = |name: usize| {
            let name = "a".repeat(name);
            place_on(&format!(
                "/Users/{name}/Library/Application Support/com.veszelovszki.cmdr"
            ))
        };
        let address = |place: &Place| platform::address(place.data_dir.as_deref().expect("a data dir"));
        assert_eq!(address(&place(23)).len(), MAX_SOCKET_PATH_BYTES);
        let too_long = place(26);
        assert_eq!(
            Unreachable::AddressTooLong.message(&too_long),
            format!(
                "Cmdr listens in its data folder, at {}. That path's length is 106, over the system's limit of 103, so nothing can reach it. Set CMDR_DATA_DIR to a folder with a shorter path, for Cmdr and for this command alike, and open Cmdr again. It starts with fresh settings there.",
                address(&too_long)
            )
        );
    }

    /// Whoever runs the sandbox has to know what to allow, and nothing else tells them.
    #[test]
    fn a_blocked_socket_says_which_one_to_allow() {
        assert_eq!(Unreachable::from(ConnectError::Blocked).token(), "socketBlocked");
        let place = place_on("/Users/test_user_1/cmdr-data");
        let address = platform::address(place.data_dir.as_deref().expect("a data dir"));
        assert_eq!(
            Unreachable::SocketBlocked.message(&place),
            format!(
                "This command isn't allowed to connect to Cmdr, probably because it runs in a sandbox. Allow it to open {address}, then try again."
            )
        );
        #[cfg(unix)]
        assert_eq!(address, "/Users/test_user_1/cmdr-data/agent-socket/cmdr.sock");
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
