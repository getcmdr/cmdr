//! What two looks at one file come to, field by field, and what a missing one means.

use super::*;

const DATED: u64 = 1_700_000_000;

fn row(change: impl FnOnce(&mut FileEntry)) -> Stamp {
    let mut entry = FileEntry::test_row("a.txt", "/a.txt", false, false);
    entry.size = Some(4);
    entry.modified_at = Some(DATED);
    entry.node_id = Some(ListedNode::InFolder(1));
    change(&mut entry);
    Stamp::of_listed(&entry)
}

fn local(change: impl FnOnce(&mut LocalStamp)) -> Stamp {
    let mut stamp = LocalStamp {
        size: 4,
        modified: Some(UNIX_EPOCH + Duration::from_secs(DATED)),
        node: None,
        changed: Some((1, 0)),
        sidecar: None,
        flags: UserFlags::NONE,
    };
    change(&mut stamp);
    Stamp::Local(stamp)
}

#[test]
fn a_file_nobody_touched_is_the_same() {
    assert_eq!(row(|_| {}).compare(&row(|_| {})), StillThe::Same);
    assert_eq!(local(|_| {}).compare(&local(|_| {})), StillThe::Same);
    let unnumbered = row(|entry| entry.node_id = None);
    assert_eq!(
        unnumbered.compare(&unnumbered),
        StillThe::Same,
        "most servers number nothing"
    );
}

#[test]
fn any_field_that_differs_is_a_change() {
    let before = row(|_| {});
    for (what, now) in [
        ("size", row(|entry| entry.size = Some(5))),
        ("date", row(|entry| entry.modified_at = Some(DATED + 1))),
        ("an older date", row(|entry| entry.modified_at = Some(DATED - 1))),
        ("node", row(|entry| entry.node_id = Some(ListedNode::InFolder(2)))),
        ("size gone", row(|entry| entry.size = None)),
        ("date gone", row(|entry| entry.modified_at = None)),
        ("node gone", row(|entry| entry.node_id = None)),
    ] {
        assert_eq!(before.compare(&now), StillThe::Changed, "{what}");
        assert_eq!(now.compare(&before), StillThe::Changed, "{what}, the other way round");
    }
    let sidecar = SidecarStamp {
        size: 1,
        modified: Some(UNIX_EPOCH),
    };
    let before = local(|_| {});
    for (what, now) in [
        ("size", local(|stamp| stamp.size = 5)),
        (
            "a date finer than a second",
            local(|stamp| {
                stamp.modified = stamp.modified.map(|date| date + Duration::from_micros(1));
            }),
        ),
        ("change time", local(|stamp| stamp.changed = Some((2, 0)))),
        ("a first tag", local(|stamp| stamp.sidecar = Some(sidecar))),
    ] {
        assert_eq!(before.compare(&now), StillThe::Changed, "{what}");
    }
}

/// ❗ Two missing sizes or dates are equal, and say nothing about a save.
#[test]
fn a_size_or_date_missing_both_times_cant_tell() {
    for (what, look) in [
        ("no size", row(|entry| entry.size = None)),
        ("no date", row(|entry| entry.modified_at = None)),
        (
            "epoch 0, a server's way to say no date",
            row(|entry| entry.modified_at = Some(0)),
        ),
        ("a local file with no date", local(|stamp| stamp.modified = None)),
        (
            "a sidecar with no date",
            local(|stamp| {
                stamp.sidecar = Some(SidecarStamp {
                    size: 1,
                    modified: None,
                });
            }),
        ),
    ] {
        assert_eq!(look.compare(&look), StillThe::CantTell, "{what}");
        assert_eq!(look.compare_with_a_stat(&look), StillThe::CantTell, "{what}");
    }
    let undated = row(|entry| entry.modified_at = None);
    let longer = row(|entry| {
        entry.modified_at = None;
        entry.size = Some(5);
    });
    assert_eq!(
        undated.compare(&longer),
        StillThe::Changed,
        "what it can tell still counts"
    );
}

/// A local disk gives a link no size. Its date is enough, for a link has nothing in it to lose.
#[test]
fn a_link_without_a_size_goes_by_its_date() {
    let link = |change: fn(&mut FileEntry)| {
        row(|entry| {
            entry.is_symlink = true;
            entry.size = None;
            change(entry);
        })
    };
    assert_eq!(link(|_| {}).compare(&link(|_| {})), StillThe::Same);
    let pointed_elsewhere = link(|entry| entry.modified_at = Some(DATED + 1));
    assert_eq!(link(|_| {}).compare(&pointed_elsewhere), StillThe::Changed);
    let a_file_now = link(|entry| entry.is_symlink = false);
    assert_eq!(link(|_| {}).compare(&a_file_now), StillThe::Changed);
    let undated = link(|entry| entry.modified_at = None);
    assert_eq!(undated.compare(&undated), StillThe::CantTell);
}

/// SMB numbers a file in its listings alone.
#[test]
fn a_stat_may_leave_the_node_out_and_nothing_else() {
    let listed = row(|_| {});
    let against = |now: Stamp| listed.compare_with_a_stat(&now);
    assert_eq!(against(row(|entry| entry.node_id = None)), StillThe::Same);
    assert_eq!(
        against(row(|entry| entry.node_id = Some(ListedNode::InFolder(2)))),
        StillThe::Changed
    );
    assert_eq!(
        against(row(|entry| {
            entry.node_id = None;
            entry.modified_at = None;
        })),
        StillThe::Changed
    );
    let unnumbered = row(|entry| entry.node_id = None);
    assert_eq!(
        unnumbered.compare_with_a_stat(&listed),
        StillThe::Changed,
        "only the stat may lack it"
    );
}

#[test]
fn a_row_never_vouches_for_an_lstat() {
    assert_eq!(local(|_| {}).compare(&row(|_| {})), StillThe::Changed);
    assert_eq!(row(|_| {}).compare(&local(|_| {})), StillThe::Changed);
}
