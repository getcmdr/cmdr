//! `cmdr`: the command an agent (or a person) runs to reach Cmdr.
//!
//! - `cmdr mcp` speaks MCP over stdio and forwards every byte to the running Cmdr's agent socket.
//!   It holds no logic and no secrets, and starts in milliseconds: no async runtime off Windows,
//!   no Tauri, no index. If Cmdr isn't running, it starts it with no window and waits for the
//!   socket; when it can't, it answers each request with a typed error (`unreachable.rs`).
//! - Anything else (`cmdr <path>`, `--help`, `--version`) goes to the `sh` script that ships beside
//!   it in the bundle (`platform::delegate`), which has owned `cmdr <path>` since getcmdr/cmdr#95.
//!
//! Docs: `crates/cmdr-cli/DETAILS.md`.

mod locate;
mod platform;
mod reach;
mod unreachable;

use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;

// The library half's only dependency, used through `cmdr_cli::address`.
use sha2 as _;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match args.first().and_then(|arg| arg.to_str()) {
        Some("mcp") if args.len() == 1 => mcp(),
        Some("mcp") => {
            let _ = writeln!(std::io::stderr(), "cmdr: `cmdr mcp` takes no options");
            ExitCode::from(2)
        }
        _ => platform::delegate(&args),
    }
}

/// `cmdr mcp`: reach Cmdr (starting it if needed), then forward until either side closes.
fn mcp() -> ExitCode {
    let place = locate::Place::from_environment();
    match reach::connect_or_start(&place) {
        Ok(connection) => match platform::run(connection) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                let _ = writeln!(std::io::stderr(), "cmdr: the connection to Cmdr broke: {err}");
                ExitCode::FAILURE
            }
        },
        Err(why) => {
            let _ = writeln!(std::io::stderr(), "cmdr: {}", why.message(&place));
            unreachable::answer_every_request(why, &place, std::io::stdin().lock(), std::io::stdout().lock());
            ExitCode::FAILURE
        }
    }
}
