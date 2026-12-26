//! Whether two places are one file: what `find_copies` asks before a matching file may count as a
//! copy, and before two copies may count as two. A file listed as its own copy is a file trashed for good, so every doubt here lands on
//! "not proven a copy", ❌ never on "a copy". `../DETAILS.md` § The tool catalog.
//!
//! - **The node decides where the volume names one** (`Volume::reached_node`: device and inode on
//!   a local disk, the volume serial and index number on a direct SMB session): one node is one
//!   file however its path is spelled, two nodes are two files even when their names differ only in
//!   Unicode form.
//! - **No node: the spelling, checked against the listing.** Two paths on one volume that differ
//!   only in Unicode form or case (`fold_name`) are one file unless a folder really lists both
//!   names.
//! - **Two volumes can be one share** reached at two addresses (#335). [`kin`] says how they're
//!   related, and a pair that might be one file is [`Sameness::Maybe`].

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic as _};
use cmdr_fs::deadline::{Raced, race_detached};
use cmdr_fs::file_identity::FileId;
use cmdr_fs::name_fold::fold_name;
use cmdr_fs::volume::Volume;
use cmdr_fs::volume::app_paths::path_under;
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;

use crate::tools::resources::volumes::VolumeKind;
use cmdr_agent_tools::place::{VolumeFact, VolumeFacts};
use cmdr_fs::location::Location;

/// How long a volume may take to say which file is at a path. The read runs on in its own task
/// past it, ❌ never dropped midway.
const IDENTITY_WAIT: Duration = Duration::from_secs(5);

/// How two paths stand, each read from its own volume's root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spelling {
    /// Byte for byte the same.
    Exact,
    /// The same but for Unicode form or case.
    Folded,
    Different,
}

/// How the volumes of two places are related, with the two paths' spellings where that matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kin {
    SameVolume(Spelling),
    /// Two addresses proven to be one share, opened as one account.
    SameShare(Spelling),
    /// Two network volumes nothing proves to be on different servers. A path spelled alike counts
    /// only when the shares are named alike too (else it's `Different`).
    MaybeSameServer(Spelling),
    Unrelated,
}

/// Whether two places are one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sameness {
    /// The same path, however it's spelled.
    Itself,
    /// One file at another path: a hard link, a folder link, or the share at its other address.
    SameFile,
    /// Nothing tells whether it's the same file or a copy.
    Maybe,
    Distinct,
    /// The volume didn't answer.
    Silent,
}

/// How `a`'s and `b`'s volumes are related.
fn kin(facts: &VolumeFacts, a: &Location, b: &Location) -> Kin {
    let (Some(on_a), Some(on_b)) = (facts.get(&a.volume_id), facts.get(&b.volume_id)) else {
        return if a.volume_id == b.volume_id {
            Kin::SameVolume(spelling(&a.path, &b.path))
        } else {
            Kin::Unrelated
        };
    };
    let spelled = spelling(below_root(a, on_a), below_root(b, on_b));
    if on_a.id == on_b.id {
        return Kin::SameVolume(spelled);
    }
    if on_a.kind != on_b.kind || !matches!(on_a.kind, VolumeKind::Smb | VolumeKind::Network) {
        return Kin::Unrelated;
    }
    match (&on_a.share, &on_b.share) {
        (Some(a), Some(b)) if a.redirectable(b) => Kin::SameShare(spelled),
        (Some(a), Some(b)) if a.proven_other_server(b) => Kin::Unrelated,
        (Some(a), Some(b)) if !a.same_name(b) => Kin::MaybeSameServer(Spelling::Different),
        _ => Kin::MaybeSameServer(spelled),
    }
}

fn below_root<'a>(place: &'a Location, volume: &VolumeFact) -> &'a str {
    path_under(&place.path, &volume.root).unwrap_or(&place.path)
}

fn spelling(a: &str, b: &str) -> Spelling {
    if a == b {
        Spelling::Exact
    } else if fold_name(a) == fold_name(b) {
        Spelling::Folded
    } else {
        Spelling::Different
    }
}

/// What a volume says about which file is at a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Node {
    Known(FileId),
    /// The volume names no nodes, or nothing is there.
    Untold,
    /// No answer in time.
    Silent,
}

/// A file's place, and the volume that reads it.
pub(crate) struct Place {
    pub location: Location,
    pub volume: Arc<dyn Volume>,
    pub path: AppPathBuf,
    /// Asked of the volume once, and only when a comparison needs it.
    node: OnceCell<Node>,
}

impl Place {
    pub(crate) fn new(location: Location, volume: Arc<dyn Volume>, path: AppPathBuf) -> Self {
        Self {
            location,
            volume,
            path,
            node: OnceCell::new(),
        }
    }

    /// Which file the volume says is here. A fired `stop` asks nothing new.
    async fn node(&self, stop: &CancellationToken) -> Node {
        if let Some(node) = self.node.get() {
            return *node;
        }
        if stop.is_cancelled() {
            return Node::Silent;
        }
        *self.node.get_or_init(|| self.ask()).await
    }

    async fn ask(&self) -> Node {
        let work = {
            let (volume, path) = (Arc::clone(&self.volume), self.path.clone());
            async move { volume.reached_node(&path).await }
        };
        match race_detached(IDENTITY_WAIT, work).await {
            Raced::Answered(Ok(Some(id))) => Node::Known(id),
            Raced::Answered(Ok(None)) => Node::Untold,
            Raced::Answered(Err(_)) | Raced::StillRunning(_) => Node::Silent,
        }
    }

    fn on_this_computer(&self) -> bool {
        self.volume.local_path().is_some()
    }
}

/// Whether `a` and `b` are one file. `a` must be a place that opened. Once `stop` fires, a pair
/// that would take another look is [`Sameness::Silent`].
pub(crate) async fn sameness(facts: &VolumeFacts, a: &Place, b: &Place, stop: &CancellationToken) -> Sameness {
    let kin = kin(facts, &a.location, &b.location);
    let both_here = a.on_this_computer() && b.on_this_computer();
    match kin {
        Kin::SameVolume(Spelling::Exact) => return Sameness::Itself,
        // No id could match, so neither side is worth a round trip.
        Kin::Unrelated if !both_here => return Sameness::Distinct,
        _ => {}
    }
    let ids = Ids {
        // Device numbers are one machine's, so ids from two local volumes compare too.
        comparable: matches!(kin, Kin::SameVolume(_)) || both_here,
        direct: !a.on_this_computer() && !b.on_this_computer(),
    };
    match judge(kin, a.node(stop).await, b.node(stop).await, ids) {
        Judged::Settled(sameness) => sameness,
        Judged::AskTheListing if stop.is_cancelled() => Sameness::Silent,
        Judged::AskTheListing => match lists_both(&a.volume, &a.path, &b.path).await {
            Some(true) => Sameness::Distinct,
            Some(false) => Sameness::Itself,
            None => Sameness::Silent,
        },
    }
}

/// What two nodes' ids are worth against each other.
#[derive(Debug, Clone, Copy)]
struct Ids {
    /// One numbering, devices included.
    comparable: bool,
    /// Both straight from a server, so two different node numbers are two files. An OS mount may
    /// make its own up.
    direct: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Judged {
    Settled(Sameness),
    /// One volume, two spellings of one name, and no node to tell them apart.
    AskTheListing,
}

fn judge(kin: Kin, a: Node, b: Node, ids: Ids) -> Judged {
    use Judged::Settled;
    if a == Node::Silent || b == Node::Silent {
        return Settled(Sameness::Silent);
    }
    let both = match (a, b) {
        (Node::Known(a), Node::Known(b)) => Some((a, b)),
        _ => None,
    };
    if ids.comparable && both.is_some_and(|(a, b)| a == b) {
        return Settled(match kin {
            Kin::SameVolume(Spelling::Exact | Spelling::Folded) => Sameness::Itself,
            _ => Sameness::SameFile,
        });
    }
    // Across two addresses of one server only the node number carries over.
    let one_number = both.and_then(|(a, b)| Some(a.node_u64()? == b.node_u64()?));
    let two_files = one_number == Some(false) && ids.direct;
    Settled(match kin {
        Kin::SameVolume(Spelling::Folded) if both.is_none() => return Judged::AskTheListing,
        Kin::SameVolume(_) | Kin::Unrelated => Sameness::Distinct,
        Kin::SameShare(_) if one_number == Some(true) => Sameness::SameFile,
        Kin::MaybeSameServer(_) if one_number == Some(true) => Sameness::Maybe,
        _ if two_files => Sameness::Distinct,
        Kin::SameShare(Spelling::Exact) => Sameness::SameFile,
        Kin::SameShare(Spelling::Folded) | Kin::MaybeSameServer(Spelling::Exact | Spelling::Folded) => Sameness::Maybe,
        Kin::SameShare(Spelling::Different) | Kin::MaybeSameServer(Spelling::Different) => Sameness::Distinct,
    })
}

/// Whether some folder on `volume` lists both names where `a` and `b` (alike but for spelling)
/// part ways, so they're two files. `None` when a folder won't list.
async fn lists_both(volume: &Arc<dyn Volume>, a: &AppPath, b: &AppPath) -> Option<bool> {
    let mut pairs = Vec::new();
    let (mut up_a, mut up_b) = (Some(a), Some(b));
    while let (Some(x), Some(y)) = (up_a, up_b) {
        if let (Some(name_x), Some(name_y), Some(parent)) = (x.file_name(), y.file_name(), x.parent())
            && name_x != name_y
        {
            pairs.push((parent.to_owned(), name_x, name_y));
        }
        (up_a, up_b) = (x.parent(), y.parent());
    }
    // `a` is the place that opened, so its own spelling reaches every folder on the way.
    for (parent, name_a, name_b) in pairs {
        let work = {
            let volume = Arc::clone(volume);
            async move { volume.list_directory(&parent, None).await }
        };
        let Raced::Answered(Ok(Ok(entries))) = race_detached(IDENTITY_WAIT, work).await else {
            return None;
        };
        let lists = |name: &AppName| entries.iter().any(|entry| *entry.name == *name);
        if lists(name_a) && lists(name_b) {
            return Some(true);
        }
    }
    Some(false)
}

#[cfg(test)]
#[path = "same_file_test.rs"]
mod tests;
