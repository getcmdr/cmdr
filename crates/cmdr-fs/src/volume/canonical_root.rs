//! Which mount root a volume ID publishes, when one filesystem is mounted at
//! several paths.
//!
//! A volume ID is identity, and one filesystem can legitimately be reached
//! through more than one mount point: macOS mounts the same SMB share at
//! `/Volumes/testshare` and `/Volumes/testshare-1`, and on Linux a bind mount or a
//! container mount does the same thing routinely. All of them derive the ID the
//! first one did (a share keys on `(server, port, share)`, a local disk on its
//! filesystem UUID), so publishing every mount hands one identity several
//! locations, and everything downstream keys on the ID.
//!
//! Both platform discovery modules funnel their enumeration through
//! [`collapse_by_volume_id`] here, because the rule is a pure list transform
//! over `(volume id, mount root)` pairs rather than platform knowledge. What IS
//! platform-specific is deriving the ID from a mount (macOS `getfsstat` plus the
//! filesystem UUID, Linux `/proc/mounts` plus `/dev/disk/by-uuid`), and that
//! stays in each platform's module.
//!
//! **This only decides what discovery PUBLISHES.** The registry keeps every
//! mount root it learns about and promotes a survivor when the active one dies
//! (`crates/cmdr-volumes/src/registry/DETAILS.md` § "A volume ID owns a set of mount roots"),
//! so collapsing a row out of the switcher never makes a root unfindable and
//! never moves a pane that already sits on one.

use crate::volume::VolumeId;

/// A discovered mount, as the canonical-root collapse sees it: an identity, and
/// where that identity is currently reachable.
///
/// [`LocationInfo`](super::LocationInfo) is one, and so is a mount a platform hasn't
/// made a row of yet, so the collapse asks for the two fields it needs.
pub trait MountRootCandidate {
    /// The volume ID this mount derives, minted through `super::ids`.
    fn volume_id(&self) -> &VolumeId;

    /// The mount root this candidate would publish, as an absolute path.
    fn mount_root(&self) -> &str;

    /// Where inside its filesystem this mount's root sits (`""` at the filesystem's own root,
    /// `sub` for a share mounted at its `sub` folder), when the caller can PROVE it. Two mounts
    /// of one volume name the same folder only when both answer and the answers match. The
    /// default `None` ("can't tell") never makes an alias: a Linux bind mount of a subfolder
    /// carries its disk's id, and rebasing `/mnt/bind/x` onto `/data/x` would name another folder.
    fn content_anchor(&self) -> Option<&str> {
        None
    }

    /// Records `root`, a mount the collapse dropped that names this candidate's very root, as
    /// another spelling of it. The default keeps nothing.
    fn add_alias_root(&mut self, _root: &str) {}
}

/// Collapse candidates that share a volume ID down to one, at a canonical root.
///
/// The survivor is the one [`is_more_canonical_root`] prefers; everything else
/// with that ID is dropped, and a dropped mount at the survivor's own
/// [`MountRootCandidate::content_anchor`] is handed to it as an alias root
/// (#1391: a share's second mount, `/Volumes/testshare-1`). Candidates that hold
/// the only copy of their ID pass through untouched, and the surviving order is
/// first-seen, so a caller's own sort still decides presentation.
///
/// Pure and order-independent: which root wins, and which aliases it carries,
/// can't depend on the order the kernel happened to list the mounts in.
pub fn collapse_by_volume_id<T: MountRootCandidate>(candidates: Vec<T>) -> Vec<T> {
    let mut winner_of_id: std::collections::HashMap<VolumeId, usize> = std::collections::HashMap::new();
    let mut first_seen: Vec<VolumeId> = Vec::new();
    for (at, candidate) in candidates.iter().enumerate() {
        match winner_of_id.get(candidate.volume_id()) {
            Some(&winner) if !is_more_canonical_root(candidate.mount_root(), candidates[winner].mount_root()) => {}
            Some(_) => {
                winner_of_id.insert(candidate.volume_id().clone(), at);
            }
            None => {
                winner_of_id.insert(candidate.volume_id().clone(), at);
                first_seen.push(candidate.volume_id().clone());
            }
        }
    }

    // Every dropped mount that provably names the winner's own folder, in root order.
    let mut aliases: Vec<(usize, String)> = candidates
        .iter()
        .enumerate()
        .filter_map(|(at, candidate)| {
            let winner = *winner_of_id.get(candidate.volume_id())?;
            let same_folder = at != winner
                && candidate
                    .content_anchor()
                    .is_some_and(|anchor| Some(anchor) == candidates[winner].content_anchor());
            same_folder.then(|| (winner, candidate.mount_root().to_string()))
        })
        .collect();
    aliases.sort_by(|a, b| a.1.cmp(&b.1));

    let mut slots: Vec<Option<T>> = candidates.into_iter().map(Some).collect();
    for (winner, root) in aliases {
        if let Some(survivor) = slots[winner].as_mut() {
            survivor.add_alias_root(&root);
        }
    }
    first_seen
        .iter()
        .filter_map(|id| slots[*winner_of_id.get(id)?].take())
        .collect()
}

/// Whether `candidate` should win over `current` as a volume's published root:
/// shorter first, then lexicographic so the choice never depends on order.
///
/// The shortest path wins because the OS suffixes the LATER mount
/// (`/Volumes/testshare-1`), so the shortest is the original: the root every saved
/// path, favorite, and index row already refers to. The registry ranks its own
/// roots by the same path shape, one rank below liveness
/// (`crates/cmdr-volumes/src/registry/roots.rs`).
pub fn is_more_canonical_root(candidate: &str, current: &str) -> bool {
    (candidate.len(), candidate) < (current.len(), current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::test_volume_id;
    use crate::volume::VolumeId;

    /// The two fields the collapse needs, and nothing else. Standing in for
    /// `LocationInfo`, which is the point: the rule is a list
    /// transform, so it needs no mounts, no syscalls, and no platform.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Mount {
        id: VolumeId,
        root: &'static str,
    }

    impl MountRootCandidate for Mount {
        fn volume_id(&self) -> &VolumeId {
            &self.id
        }
        fn mount_root(&self) -> &str {
            self.root
        }
    }

    fn mount(id: &'static str, root: &'static str) -> Mount {
        Mount {
            id: test_volume_id(id),
            root,
        }
    }

    fn roots(collapsed: &[Mount]) -> Vec<&str> {
        collapsed.iter().map(|m| m.root).collect()
    }

    #[test]
    fn two_roots_for_one_volume_collapse_to_the_shortest_path() {
        // The `/Volumes/testshare` + `/Volumes/testshare-1` shape: the OS suffixes the
        // later mount, so the shortest path is the original one every saved path
        // already refers to.
        let collapsed = collapse_by_volume_id(vec![
            mount("smb-testshare", "/Volumes/testshare-1"),
            mount("smb-testshare", "/Volumes/testshare"),
        ]);
        assert_eq!(roots(&collapsed), ["/Volumes/testshare"]);
    }

    #[test]
    fn the_winner_does_not_depend_on_the_order_mounts_arrive_in() {
        // Discovery order is the kernel's, not ours, so it must not decide
        // identity: both orders publish the same root.
        let forward = collapse_by_volume_id(vec![mount("v", "/mnt/data"), mount("v", "/srv/backup-data")]);
        let reverse = collapse_by_volume_id(vec![mount("v", "/srv/backup-data"), mount("v", "/mnt/data")]);
        assert_eq!(roots(&forward), ["/mnt/data"]);
        assert_eq!(roots(&reverse), ["/mnt/data"]);
    }

    #[test]
    fn equal_length_roots_break_ties_lexicographically() {
        let collapsed = collapse_by_volume_id(vec![mount("v", "/mnt/bbb"), mount("v", "/mnt/aaa")]);
        assert_eq!(roots(&collapsed), ["/mnt/aaa"]);
    }

    #[test]
    fn distinct_volumes_all_survive_in_first_seen_order() {
        // Collapsing is per-ID. Three filesystems stay three rows, and the order
        // they came in is preserved so the caller's own sort still decides.
        let collapsed = collapse_by_volume_id(vec![
            mount("vol-usb", "/media/user/USB"),
            mount("root", "/"),
            mount("smb-testshare", "/mnt/testshare"),
        ]);
        assert_eq!(roots(&collapsed), ["/media/user/USB", "/", "/mnt/testshare"]);
    }

    #[test]
    fn a_volume_mounted_many_times_still_publishes_once() {
        // Bind mounts are routine on Linux, so "one ID, several roots" can be
        // more than two.
        let collapsed = collapse_by_volume_id(vec![
            mount("vol-data", "/srv/containers/app/data"),
            mount("vol-data", "/mnt/data"),
            mount("vol-data", "/home/user/data"),
            mount("vol-other", "/mnt/other"),
        ]);
        assert_eq!(roots(&collapsed), ["/mnt/data", "/mnt/other"]);
    }

    /// A candidate that knows where its mount sits in its filesystem, and keeps aliases.
    #[derive(Debug)]
    struct Anchored {
        id: VolumeId,
        root: &'static str,
        anchor: Option<&'static str>,
        aliases: Vec<String>,
    }

    impl MountRootCandidate for Anchored {
        fn volume_id(&self) -> &VolumeId {
            &self.id
        }
        fn mount_root(&self) -> &str {
            self.root
        }
        fn content_anchor(&self) -> Option<&str> {
            self.anchor
        }
        fn add_alias_root(&mut self, root: &str) {
            self.aliases.push(root.to_string());
        }
    }

    fn anchored(root: &'static str, anchor: Option<&'static str>) -> Anchored {
        Anchored {
            id: test_volume_id("smb-testshare"),
            root,
            anchor,
            aliases: Vec::new(),
        }
    }

    /// #1391: a share's second mount names the same folder, so the survivor carries it as an
    /// alias, whichever order the mounts arrive in.
    #[test]
    fn a_dropped_mount_at_the_same_anchor_becomes_the_survivors_alias() {
        for order in [
            vec![
                anchored("/Volumes/testshare-1", Some("")),
                anchored("/Volumes/testshare", Some("")),
            ],
            vec![
                anchored("/Volumes/testshare", Some("")),
                anchored("/Volumes/testshare-1", Some("")),
            ],
        ] {
            let collapsed = collapse_by_volume_id(order);
            assert_eq!(collapsed.len(), 1);
            assert_eq!(collapsed[0].root, "/Volumes/testshare");
            assert_eq!(collapsed[0].aliases, ["/Volumes/testshare-1"]);
        }
    }

    /// A mount at another folder of the share (`mount_smbfs //server/share/sub`), or one whose
    /// anchor nobody can prove (a Linux bind mount), names other folders: no alias.
    #[test]
    fn a_dropped_mount_at_another_or_an_unknown_anchor_is_no_alias() {
        let collapsed = collapse_by_volume_id(vec![
            anchored("/Volumes/testshare", Some("")),
            anchored("/Volumes/sub", Some("sub")),
            anchored("/Volumes/unknown", None),
        ]);
        assert_eq!(collapsed[0].root, "/Volumes/sub", "shortest wins as before");
        assert!(collapsed[0].aliases.is_empty());
    }

    #[test]
    fn an_empty_list_collapses_to_an_empty_list() {
        assert!(collapse_by_volume_id(Vec::<Mount>::new()).is_empty());
    }

    #[test]
    fn canonical_ranking_is_shortest_then_lexicographic() {
        assert!(is_more_canonical_root("/Volumes/testshare", "/Volumes/testshare-1"));
        assert!(!is_more_canonical_root("/Volumes/testshare-1", "/Volumes/testshare"));
        assert!(is_more_canonical_root("/mnt/aaa", "/mnt/bbb"));
        assert!(!is_more_canonical_root("/mnt/bbb", "/mnt/aaa"));
        // Not strictly better than itself, so a re-scan can't flip a live choice.
        assert!(!is_more_canonical_root("/mnt/data", "/mnt/data"));
    }
}
