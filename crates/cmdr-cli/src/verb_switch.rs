//! Whether `cmdr <verb>` runs. ❗ The one place that decides, for this binary and for the bundle's script,
//! which hears it from the binary (`platform::delegate`).
//!
//! Dev builds have the verbs. A release build doesn't, unless [`TURNS_THEM_ON`] says so: there,
//! `cmdr copy` opens something named `copy`, as before there were verbs, and `cmdr --help` lists none.
//!
//! ❗ Two things have to be done before this file goes, since the first release with verbs fixes what a
//! script may rely on (`docs/specs/cli-output-contract.md`):
//!
//! 1. **Waiting** (card 5 there). Until then a copy ends with 10 the moment it starts.
//! 2. **#1994's rule for naming an agent.** Until then a verb's agent is the shell above `cmdr`, so one
//!    grant would cover every program that runs from that shell.

use std::ffi::OsStr;

/// The variable that decides over the build: `1` turns the verbs on, `0` off, and anything else is as if it
/// weren't there.
const TURNS_THEM_ON: &str = "CMDR_CLI_VERBS";

/// Whether a first word can be a verb here.
pub(crate) fn verbs_run() -> bool {
    decided(cfg!(debug_assertions), std::env::var_os(TURNS_THEM_ON).as_deref())
}

fn decided(dev_build: bool, asked: Option<&OsStr>) -> bool {
    match asked.and_then(OsStr::to_str) {
        Some("1") => true,
        Some("0") => false,
        _ => dev_build,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_build_has_no_verbs_until_the_variable_says_so() {
        for (dev_build, asked, runs) in [
            (false, None, false),
            (false, Some(""), false),
            (false, Some("yes"), false),
            (false, Some("0"), false),
            (false, Some("1"), true),
            (true, None, true),
            (true, Some(""), true),
            (true, Some("1"), true),
            (true, Some("0"), false),
        ] {
            assert_eq!(decided(dev_build, asked.map(OsStr::new)), runs, "{dev_build} {asked:?}");
        }
    }
}
