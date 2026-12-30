//! How the exit code of a `cmdr <verb>` gets from Cmdr to `cmdr`: Cmdr reads it off a tool's answer and
//! sends it in the MCP result's `_meta`, so `cmdr` never guesses what an answer means.

/// The key in a `tools/call` result's `_meta` that holds the code, a number.
pub const META_KEY: &str = "getcmdr.com/exitCode";

/// The key in a `tools/call` result's `_meta` that names the jobs an answer left going, which a verb waits
/// for: `{ "operationIds": […], "exit": 0 }`. `exit` is the code once all of them are over, or `null` when
/// it's the job's own, as `operation_status` answers it.
pub const WAIT_KEY: &str = "getcmdr.com/waitFor";

/// The experimental capability a Cmdr that sends [`META_KEY`] names in its answer to `initialize`.
/// `cmdr` looks for it before it asks for anything: with an older Cmdr it couldn't say whether a
/// change was done.
pub const CAPABILITY: &str = "getcmdr.com/exitCodes";
