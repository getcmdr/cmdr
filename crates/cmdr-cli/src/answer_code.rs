//! What Cmdr and a `cmdr <verb>` tell each other beside an MCP answer. How its exit code gets to `cmdr`: Cmdr reads it off a tool's answer and
//! sends it in the MCP result's `_meta`, so `cmdr` never guesses what an answer means.

/// The key in a `tools/call` result's `_meta` that holds the code, a number.
pub const META_KEY: &str = "getcmdr.com/exitCode";

/// The key in a `tools/call` result's `_meta` that names the jobs an answer left going, which a verb waits
/// for: `{ "operationIds": […], "exit": 0 }`. `exit` is the code once all of them are over, or `null` when
/// it's the job's own, as `operation_status` answers it. For a job the call itself started, it stands in for a
/// 0 of the job's: the call left something out before the job began, and `leftOut` says what, in a sentence.
pub const WAIT_KEY: &str = "getcmdr.com/waitFor";

/// The experimental capability a Cmdr that sends [`META_KEY`] names in its answer to `initialize`.
/// `cmdr` looks for it before it asks for anything: with an older Cmdr it couldn't say whether a
/// change was done.
pub const CAPABILITY: &str = "getcmdr.com/exitCodes";

/// Beside [`CAPABILITY`]: how Cmdr's window writes a size, `"binary"` (MiB) or `"si"` (MB), as the person
/// set it. Plain output writes sizes the same way.
pub const SIZE_UNITS: &str = "sizeUnits";

/// The experimental capability a `cmdr <verb>` names in its `initialize`: it reads for as long as it lives, so
/// when what it sends ends, it's gone, and a question it raised has nobody waiting for the answer. `cmdr mcp`
/// says nothing of the sort: it stops sending when its client does, and still wants what's in flight.
pub const LEAVES_WITH_ITS_INPUT: &str = "getcmdr.com/leavesWithItsInput";
