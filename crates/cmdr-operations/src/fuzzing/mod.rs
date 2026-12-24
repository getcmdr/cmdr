//! The generated write-sequences harness (#881): each side of a volume pair is
//! an `InMemoryVolume` playing a real backend's personality
//! (`personality.rs`), under a wrapper that traces every call the engine makes
//! (`scripted_volume.rs`). An input decodes to a [`Program`](program::Program)
//! (`program.rs`): a starting world (`world.rs`) and steps that
//! [`run_program`](run::run_program) drives through the engine's managed starts
//! on one paused runtime (`run.rs`). How it fits together: `DETAILS.md` beside
//! this file.

#![cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "a non-test `fuzzing` build reaches only what the fuzz entry point calls"
    )
)]

mod attribute_steps;
mod interrupt;
mod judge;
#[cfg(test)]
mod local;
mod personality;
mod picks;
mod program;
mod routes;
mod run;
mod scripted_volume;
mod seeds;
mod shrink;
mod sink;
mod world;

pub use program::MAX_INPUT_LEN;

/// The fuzz target's one call: decodes `data` into a program and runs it,
/// every step judged by the oracle, which panics on a finding. With
/// `CMDR_SEQ_DIGEST_OUT=<dir>` it also writes the run's trace digest to
/// `<dir>/<the input's hash>`, so two runs of one corpus can be diffed for
/// determinism (`DETAILS.md` § "Determinism").
pub fn write_sequences(data: &[u8]) {
    let digest_out = std::env::var_os("CMDR_SEQ_DIGEST_OUT").map(std::path::PathBuf::from);
    write_sequences_to(data, digest_out.as_deref());
}

/// [`write_sequences`], with the digest folder given.
fn write_sequences_to(data: &[u8], digest_out: Option<&std::path::Path>) {
    let ran = run::run_program(&program::Program::decode(data));
    if let Some(dir) = digest_out {
        use std::hash::{Hash, Hasher};
        // `DefaultHasher::new` is keyed alike in every process, so an input's
        // file name is the same in both runs the lane compares.
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        data.hash(&mut hasher);
        // allowed-std-join: a native folder on the fuzzing machine's own disk, named by the lane
        let path = dir.join(format!("{:016x}", hasher.finish()));
        #[allow(
            clippy::disallowed_methods,
            reason = "a digest named in hex, in the lane's own folder"
        )]
        if let Err(e) = std::fs::write(&path, format!("{:016x}\n", ran.digest)) {
            panic!("couldn't write the digest to {}: {e}", path.display());
        }
    }
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
