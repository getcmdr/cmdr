//! What a holder scan asks the OS: which processes hold a volume, and what kind each one is. A
//! platform seam (`docs/guides/platform-seams.md`); the budget, the two stages, and what an
//! unanswered scan means are every OS's (`holders/mod.rs`).

use std::path::Path;
use std::time::Instant;

use super::PathScan;
use super::facts::{Classified, Surroundings};

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows/mod.rs")]
mod imp;

/// Takes each pid's kind as it lands.
type RecordKind<'a> = &'a mut dyn FnMut(u32, Classified);

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&Path) -> PathScan = scan_path;
    let _: fn(&[u32], &Surroundings, Instant, RecordKind<'_>) = name_the_kinds;
}

/// Every process holding the volume mounted at a path, by its executable's name. Blocking, and can
/// hang on a wedged drive: only for the scan's own abandonable thread.
pub(super) use imp::scan_path;

/// What kind of holder each pid is, and its better name, handing every answer over as it lands.
/// Stops at the deadline; a pid it never reached stays named and `Unclassified`.
pub(super) use imp::name_the_kinds;
