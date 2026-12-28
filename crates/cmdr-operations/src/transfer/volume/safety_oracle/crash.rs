//! The crash oracle: judges what a volume holds once the app died in the middle of a step and the
//! next launch swept the ledger. Three rules (#881): every original is whole under its name, or
//! under a ` (recovered)` name a notice reports; new bytes are whole or absent; no scratch name is
//! left that nothing explains.
//!
//! An original may only be gone where the person asked for that and it's done: a deleted item, a
//! replaced file whose replacement is whole at the name, a moved one that's whole where it was sent.
//! `../DETAILS.md` § "The crash oracle".

use std::collections::BTreeSet;

use super::super::snapshot::{NameClass, Node, Snapshot, is_at_or_under, name_class, outer_file, same};
use super::landing::{landed, matches_place, may_land};
use super::messages::{CRASH_LEFT_PARTIAL, CRASH_LEFT_SCRATCH, CRASH_LOST_ORIGINAL, CRASH_UNREPORTED};
use super::plan::{join, leaf, parent, plan};
use super::{StepAct, Transfer, ZipChange, describe, rewritten};
use crate::unique_name::is_recovered_name_of;

/// What the person had asked for when the app died.
#[derive(Clone)]
pub(crate) enum CrashedAct {
    /// A program's step.
    Step(StepAct),
    /// A save of an edited file over the one at `path` (as the snapshot names it, an archive's entry
    /// too), or as a new file there.
    #[cfg(test)]
    Save {
        volume: String,
        path: String,
        bytes: Vec<u8>,
        /// The archive the save rewrites.
        rewrites: Option<String>,
    },
}

impl std::fmt::Debug for CrashedAct {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Step(act) => act.fmt(f),
            #[cfg(test)]
            Self::Save { volume, path, .. } => write!(f, "a save at {volume}:{path}"),
        }
    }
}

/// A notice that something is kept under another name than its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeptNotice {
    /// The volume's name.
    pub(crate) volume: String,
    /// The item's own name.
    pub(crate) name: String,
    /// The name it's kept under, in the same folder.
    pub(crate) kept_name: String,
}

/// One crash, once the next launch's sweep is done.
pub(crate) struct Crash<'a> {
    pub(crate) before: &'a Snapshot,
    pub(crate) after: &'a Snapshot,
    pub(crate) act: &'a CrashedAct,
    /// `(volume, path)` of each file the step landed before the person asked to roll it back: the
    /// rollback takes it away, and what it had replaced stays gone, as without a crash.
    pub(crate) undone: &'a BTreeSet<(String, String)>,
    pub(crate) notices: &'a [KeptNotice],
    /// Whether something explains the scratch name `path` on `volume`.
    pub(crate) is_explained: &'a dyn Fn(&str, &str) -> bool,
    /// Where the app died, for a failure's message.
    pub(crate) at: String,
}

/// Asserts the crash rules.
pub(crate) fn assert_crash_was_safe(crash: &Crash<'_>) {
    crash.assert_originals_whole();
    crash.assert_new_bytes_whole();
    crash.assert_no_scratch();
}

impl Crash<'_> {
    fn assert_originals_whole(&self) {
        let replaced = match self.act {
            CrashedAct::Step(StepAct::Transfer(transfer)) => plan(self.before, transfer).authorized,
            _ => BTreeSet::new(),
        };
        // Files first: where one is says more than that its folder is gone.
        let entries = |folders: bool| {
            self.before.volume_names().flat_map(move |volume| {
                let entries = self.before.entries(volume);
                entries
                    .filter(move |(_, node)| matches!(node, Node::Dir) == folders)
                    .map(move |(path, node)| (volume, path, node))
            })
        };
        for (volume, path, node) in entries(false).chain(entries(true)) {
            if name_class(path) == NameClass::Scratch
                || same(self.after.get(volume, path), Some(node))
                || self.is_kept(volume, path, node)
                || self.was_let_go(volume, path, node, &replaced)
            {
                continue;
            }
            let held_at = node.bytes().and_then(|bytes| {
                let mut files = self.after.files();
                files.find(|(_, _, held)| *held == bytes)
            });
            match held_at {
                Some((volume, at, _)) => panic!(
                    "{CRASH_UNREPORTED}: {volume}:{path} ({}) is at {at}, and the notices say {:?}{}",
                    describe(Some(node)),
                    self.notices,
                    self.scene()
                ),
                None => panic!(
                    "{CRASH_LOST_ORIGINAL}: {volume}:{path} was {}, is {}{}",
                    describe(Some(node)),
                    describe(self.after.get(volume, path)),
                    self.scene()
                ),
            }
        }
    }

    /// Whether `node`, or a folder it's in, is whole under a name a notice gives, which has to be its
    /// ` (recovered)` one.
    fn is_kept(&self, volume: &str, path: &str, node: &Node) -> bool {
        let file = outer_file(path);
        let mut at = file;
        while at != "/" {
            let told = self
                .notices
                .iter()
                .filter(|notice| notice.volume == volume && notice.name == leaf(at))
                .filter(|notice| is_recovered_name_of(&notice.kept_name, &notice.name));
            for notice in told {
                let kept = format!("{}{}", join(parent(at), &notice.kept_name), &path[at.len()..]);
                if same(self.after.get(volume, &kept), Some(node)) {
                    return true;
                }
            }
            at = parent(at);
        }
        false
    }

    /// Whether the person's own request took `node` from its place, and is done there.
    fn was_let_go(&self, volume: &str, path: &str, node: &Node, replaced: &BTreeSet<(String, String)>) -> bool {
        // A rewritten archive's own bytes: what it held is judged entry by entry.
        if self.rewrites() == Some((volume, path)) {
            return self.after.is_expanded(volume, path);
        }
        match self.act {
            #[cfg(test)]
            CrashedAct::Save {
                volume: on,
                path: over,
                bytes,
                ..
            } => on == volume && over == path && self.after.get(volume, path).and_then(Node::bytes) == Some(bytes),
            CrashedAct::Step(StepAct::Delete { volume: on, targets }) => {
                on == volume && targets.iter().any(|target| is_at_or_under(path, target))
            }
            CrashedAct::Step(StepAct::ZipEdit { volume: on, change, .. }) if on == volume => match change {
                ZipChange::Delete(targets) => targets.iter().any(|target| is_at_or_under(path, target)),
                ZipChange::Rename { from, to } => {
                    is_at_or_under(path, from)
                        && same(
                            self.after.get(volume, &format!("{to}{}", &path[from.len()..])),
                            Some(node),
                        )
                }
                ZipChange::Mkdir(_) => false,
            },
            CrashedAct::Step(StepAct::Transfer(transfer)) => {
                self.was_moved(transfer, volume, path, node)
                    || (transfer.dest_volume == volume && self.was_replaced(transfer, path, node, replaced))
            }
            CrashedAct::Step(_) => false,
        }
    }

    /// The archive the act rewrites, and the volume it's on.
    fn rewrites(&self) -> Option<(&str, &str)> {
        match self.act {
            CrashedAct::Step(act) => rewritten(act),
            #[cfg(test)]
            CrashedAct::Save { volume, rewrites, .. } => Some((volume, rewrites.as_deref()?)),
        }
    }

    fn was_moved(&self, transfer: &Transfer, volume: &str, path: &str, node: &Node) -> bool {
        transfer.is_move
            && transfer.source_volume == volume
            && transfer
                .sources
                .iter()
                .any(|root| is_at_or_under(path, root) && landed(self.before, self.after, transfer, root, (path, node)))
    }

    /// Whether `path` at the destination, or a folder it's in, gave its name to what the person let
    /// replace it, and all of that is there. A rollback that took the new file away excuses a file
    /// that's gone, ❌ not one that's still somewhere the step put it.
    fn was_replaced(
        &self,
        transfer: &Transfer,
        path: &str,
        node: &Node,
        replaced: &BTreeSet<(String, String)>,
    ) -> bool {
        let volume = &transfer.dest_volume;
        // Up through the folders in an archive first, then through the ones the archive is in.
        let mut names = Vec::new();
        for from in [path, outer_file(path)] {
            let mut at = from;
            while at != "/" {
                names.push(at);
                at = parent(at);
            }
        }
        names
            .into_iter()
            .filter(|at| replaced.contains(&(volume.clone(), (*at).to_owned())))
            .any(|at| match self.after.get(volume, at) {
                Some(Node::File { bytes, .. }) => self.sources(transfer).any(|(root, source, node)| {
                    node.bytes() == Some(bytes) && matches_place(transfer, (root, source), false, at, |_| false)
                }),
                Some(Node::Dir) => self
                    .sources(transfer)
                    .filter(|(root, source, node)| {
                        matches!(node, Node::Dir) && matches_place(transfer, (root, source), true, at, |_| false)
                    })
                    .any(|(root, source, _)| {
                        self.before.under(&transfer.source_volume, source).all(|(under, node)| {
                            let place = |landed: &str| {
                                matches_place(transfer, (root, under), matches!(node, Node::Dir), landed, |_| false)
                            };
                            let mut landed = self.after.under(volume, at);
                            landed.any(|(landed, now)| same(Some(now), Some(node)) && place(landed))
                        })
                    }),
                None => self.undone.contains(&(volume.clone(), at.to_owned())) && !self.sits_elsewhere(volume, node),
            })
    }

    /// Whether `volume` has a file with `node`'s bytes at a name that didn't hold them before.
    fn sits_elsewhere(&self, volume: &str, node: &Node) -> bool {
        let Some(bytes) = node.bytes() else { return false };
        self.after.files().any(|(on, at, held)| {
            on == volume && held == bytes && self.before.get(on, at).and_then(Node::bytes) != Some(bytes)
        })
    }

    /// Everything the transfer carries: the picked item, the entry at or under it, and what it is.
    fn sources<'t>(&'t self, transfer: &'t Transfer) -> impl Iterator<Item = (&'t str, &'t str, &'t Node)> {
        transfer.sources.iter().flat_map(|root| {
            self.before
                .under(&transfer.source_volume, root)
                .map(move |(path, node)| (root.as_str(), path, node))
        })
    }

    fn assert_new_bytes_whole(&self) {
        #[cfg_attr(not(test), expect(unused_mut, reason = "only a save, a test's act, adds its bytes"))]
        let mut whole: BTreeSet<&[u8]> = self.before.files().map(|(_, _, bytes)| bytes).collect();
        #[cfg(test)]
        if let CrashedAct::Save { bytes, .. } = self.act {
            whole.insert(bytes);
        }
        for (volume, path, bytes) in self.after.files() {
            assert!(
                name_class(path) == NameClass::Scratch
                    || whole.contains(bytes)
                    // A rewritten archive has bytes of its own, and its entries are judged one by one.
                    || self.after.is_expanded(volume, path),
                "{CRASH_LEFT_PARTIAL}: {volume}:{path} is {}, which is no whole file{}",
                describe(self.after.get(volume, path)),
                self.scene()
            );
        }
    }

    fn assert_no_scratch(&self) {
        for volume in self.after.volume_names() {
            for (path, _) in self.after.entries(volume) {
                // What's in a scratch folder or archive rides on that one's name.
                let is_outermost = name_class(path) == NameClass::Scratch
                    && outer_file(path) == path
                    && name_class(parent(path)) != NameClass::Scratch;
                assert!(
                    !is_outermost
                        || self.before.get(volume, path).is_some()
                        || self.is_carried(volume, path)
                        || (self.is_explained)(volume, path),
                    "{CRASH_LEFT_SCRATCH}: {volume}:{path}{}",
                    self.scene()
                );
            }
        }
    }

    /// Whether what's at `path` is a scratch file from before the step, where the person's own copy or
    /// move brought it: one they can see in a folder goes along with the folder. A scratch folder (what
    /// an earlier step set aside and couldn't remove) goes the same way, and nothing may be in it that
    /// neither came along nor is explained itself.
    fn is_carried(&self, volume: &str, path: &str) -> bool {
        let CrashedAct::Step(StepAct::Transfer(transfer)) = self.act else {
            return false;
        };
        let came_along = |source: &str| {
            self.after.under(volume, path).all(|(at, node)| {
                let from = format!("{source}{}", &at[path.len()..]);
                same(self.before.get(&transfer.source_volume, &from), Some(node)) || (self.is_explained)(volume, at)
            })
        };
        transfer.dest_volume == volume
            && self.sources(transfer).any(|(root, source, node)| {
                name_class(source) == NameClass::Scratch
                    && same(self.after.get(volume, path), Some(node))
                    && may_land(transfer, root, source, matches!(node, Node::Dir), path)
                    && came_along(source)
            })
    }

    fn scene(&self) -> String {
        format!(
            "\n  crash: {}\n  asked for: {:?}\n  notices: {:?}\n  after the sweep:{}\n  before:{}",
            self.at,
            self.act,
            self.notices,
            self.after.listing(),
            self.before.listing()
        )
    }
}

#[cfg(test)]
#[path = "crash_tests.rs"]
mod tests;
