//! The safety oracle: the ONE statement of what a copy, move, or delete must
//! have left behind, so no suite asserts data safety inline. Two APIs over the
//! same promise:
//!
//! - **The fixed spec** (`spec.rs`, [`assert_operation_was_safe`]): a cell
//!   writes down the source files, the deliveries, and the dest-only files of
//!   ONE operation by hand. Every merge and grid suite asserts through it.
//! - **The step oracle** (`step.rs`, [`assert_step_was_safe`]): judges any
//!   step from a [`Snapshot`] before and after it (`snapshot.rs`) and what the
//!   person asked for, so a generated program needs no spec of its own. Its
//!   clauses grow the fixed spec's three, plus what only a before/after pair can
//!   see: a copy that changed its source, a move that removed what didn't land,
//!   and a byte held only under a scratch or rescue name nothing reported.
//!
//! Both share the readers below. `DETAILS.md` § "The safety oracle".

// The step oracle's only caller is the generated-sequences harness.
#[cfg(any(test, feature = "fuzzing"))]
mod snapshot;
mod spec;
#[cfg(any(test, feature = "fuzzing"))]
mod step;

#[cfg(feature = "fuzzing")]
pub(crate) use snapshot::{Snapshot, entry_path};
pub use spec::{SafetySpec, assert_operation_was_safe};
#[cfg(feature = "fuzzing")]
pub(crate) use step::{
    Judged, Leniency, Outcome, ProgramWatch, StepAct, Transfer, ZipChange, assert_step_was_safe, messages,
};

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::Volume;
use std::borrow::Cow;
use std::sync::Arc;

/// A path the oracle reads: a listing row's (`FileEntry.path`) or a spec's text in the
/// volume's spelling, typed through the row door (`AppPath::from_listed_row`), the bridge's
/// value byte for byte for canonical text. `None` for a climbing row, which names no file.
fn row_path(text: &str) -> Option<Cow<'_, AppPath>> {
    AppPath::from_listed_row(text).ok()
}

/// Reads a whole file off a volume, or `None` when it isn't there.
pub(super) async fn try_read_all(vol: &Arc<dyn Volume>, path: &str) -> Option<Vec<u8>> {
    let mut stream = vol.open_read_stream(&row_path(path)?).await.ok()?;
    let mut out = Vec::new();
    while let Some(Ok(chunk)) = stream.next_chunk().await {
        out.extend_from_slice(&chunk);
    }
    Some(out)
}

/// Every path reachable under `root`, walked recursively, directories suffixed
/// with `/`. Diagnostic only: it makes a failure message show the tree that was
/// actually there instead of just naming the byte that went missing.
pub(super) async fn collect_paths(vol: &Arc<dyn Volume>, root: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_string()];
    while let Some(dir) = stack.pop() {
        let Some(dir) = row_path(&dir) else { continue };
        let Ok(entries) = vol.list_directory(&dir, None).await else {
            continue;
        };
        for entry in entries {
            if entry.is_directory {
                stack.push(entry.path.clone());
                out.push(format!("{}/", entry.path));
            } else {
                out.push(entry.path.clone());
            }
        }
    }
    out.sort();
    out
}

/// Every file content reachable under `root`, walked recursively.
///
/// Clause 1 searches this bag rather than guessing paths, because Rename moves
/// files out from under any path a test could predict.
pub(super) async fn collect_contents(vol: &Arc<dyn Volume>, root: &str) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_string()];
    while let Some(dir) = stack.pop() {
        let Some(dir) = row_path(&dir) else { continue };
        let Ok(entries) = vol.list_directory(&dir, None).await else {
            continue;
        };
        for entry in entries {
            if entry.is_directory {
                stack.push(entry.path.clone());
            } else if let Some(bytes) = try_read_all(vol, &entry.path).await {
                out.push(bytes);
            }
        }
    }
    out
}
