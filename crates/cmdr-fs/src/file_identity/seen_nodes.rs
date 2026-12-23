//! [`SizedNode`], one file's facts for a size total, and [`SeenNodes`], which counts a file with
//! several names once.

use std::collections::HashSet;

use super::{DeviceId, FileId, NodeStat};

/// What a size total asks of one file: its size, its node, and how many names the node has.
/// Read off the file itself (`From<&NodeStat>`) or off its folder's bulk listing
/// ([`SizedNode::listed`]), which carries no name count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SizedNode {
    len: u64,
    id: Option<FileId>,
    links: Option<u64>,
}

impl SizedNode {
    /// A file as its folder's bulk listing names it: the size and id, never a link count.
    pub fn listed(len: u64, id: Option<FileId>) -> Self {
        #[cfg(any(test, feature = "testing"))]
        let id = id.filter(|id| !super::hidden::hides(*id));
        Self { len, id, links: None }
    }

    /// The file's size in bytes.
    #[expect(clippy::len_without_is_empty, reason = "a file's size, as `Metadata::len`")]
    pub fn len(&self) -> u64 {
        self.len
    }

    /// The node's id, `None` where the filesystem gives no usable one.
    pub fn id(&self) -> Option<FileId> {
        self.id
    }

    /// How many names the node has, `None` where the read didn't say.
    pub fn link_count(&self) -> Option<u64> {
        self.links
    }
}

impl From<&NodeStat> for SizedNode {
    fn from(stat: &NodeStat) -> Self {
        Self {
            len: stat.metadata().len(),
            id: stat.id(),
            links: stat.link_count(),
        }
    }
}

/// The nodes one size walk has counted, so a hard-linked file's bytes count once.
// DEFAULT-OK: a walk that has counted nothing has seen no node.
#[derive(Debug, Default)]
pub struct SeenNodes {
    /// One per device the walk met, nearly always one.
    devices: Vec<DeviceNodes>,
}

#[derive(Debug)]
struct DeviceNodes {
    device: DeviceId,
    /// Ids that fit in 64 bits (every one but ReFS's).
    narrow: HashSet<u64>,
    wide: HashSet<u128>,
}

impl SeenNodes {
    /// Whether the walk meets `file`'s bytes for the first time.
    ///
    /// A file known to have one name counts and isn't kept. Any other is kept by its id. A
    /// file whose id came up before is its second name only when it has several: where the read
    /// didn't say (a bulk listing never does), `link_count` reads that off the file itself, so
    /// a server that hands one id to many files loses no bytes. That's one open per repeated id,
    /// ❌ never one per file. No id, or no answer, counts: over-counting a total beats losing
    /// some.
    pub fn first_sighting(&mut self, file: &SizedNode, link_count: impl FnOnce() -> Option<u64>) -> bool {
        if file.links.is_some_and(|links| links <= 1) {
            return true;
        }
        let Some(id) = file.id else {
            return true;
        };
        self.insert(id) || file.links.or_else(link_count).is_none_or(|links| links <= 1)
    }

    /// Notes `id`, and answers whether it's new.
    fn insert(&mut self, id: FileId) -> bool {
        let at = match self.devices.iter().position(|nodes| nodes.device == id.device) {
            Some(at) => at,
            None => {
                self.devices.push(DeviceNodes {
                    device: id.device,
                    narrow: HashSet::new(),
                    wide: HashSet::new(),
                });
                self.devices.len() - 1
            }
        };
        let nodes = &mut self.devices[at];
        match id.node_u64() {
            Some(node) => nodes.narrow.insert(node),
            None => nodes.wide.insert(id.node),
        }
    }
}

#[cfg(test)]
#[path = "seen_nodes_tests.rs"]
mod tests;
