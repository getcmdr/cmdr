//! A mirror that puts a file where the share has a folder (`synchronize/run_replacement.rs`): the
//! old folder goes file by file, off a review whose listing called a link in it a folder, and what
//! the link leads to stays.

use super::*;

/// Every item of `picked` as the mount lists it, the link's contents among them.
pub(super) const REVIEWED: [&str; 8] = [
    "picked",
    "picked/own.txt",
    "picked/sub",
    "picked/sub/more.txt",
    "picked/link",
    "picked/link/keep.txt",
    "picked/link/deep",
    "picked/link/deep/below.txt",
];

impl Rig {
    /// The mirror's steps: `items` of the share's folder `picked` go, and the disk's file of that
    /// name takes its place.
    pub(super) async fn file_for_picked(&self, items: &[&str]) -> Vec<SyncStep> {
        let newer = self.disk.join("picked");
        std::fs::write(&newer, b"a file now").expect("write");
        let volume = Self::volume(&self.share, Reached::Mounted, &self.questions);
        let mut steps = Vec::new();
        for rel in items {
            let target = TargetExpectation::read(&*volume, &app_path_of(&self.at(rel))).await;
            steps.push(SyncStep::Delete {
                side: SyncSide::Right,
                rel_path: (*rel).to_string(),
                how: SyncDeleteHow::Permanent,
                target: target.expect("readable"),
                size_hint: None,
                replacement: Some("picked".to_string()),
            });
        }
        steps.push(SyncStep::Copy {
            from: SyncSide::Left,
            rel_path: "picked".to_string(),
            landing_rel_path: None,
            overwrite: false,
            source: crate::SourceFingerprint::capture_local(&newer).expect("a fingerprint"),
            target: TargetExpectation::Absent,
            size_hint: None,
            replacement: Some("picked".to_string()),
        });
        steps
    }

    pub(super) async fn mirror(&self, steps: Vec<SyncStep>, accept: bool) -> Arc<CollectorEventSink> {
        let run = SyncRun {
            left_volume_id: "root".to_string(),
            left_root: app_path_of(&self.disk),
            right_volume_id: SHARE.to_string(),
            right_root: app_path_of(&self.share),
            steps,
            progress_interval_ms: 0,
            space_shortfall: crate::types::SpaceShortfall::Refuse,
            accept_hidden_links: accept,
        };
        let events = Arc::new(CollectorEventSink::new());
        let started = self.engine.start_sync(Arc::clone(&events) as _, run, Initiator::User);
        let started = started.await.map(|started| WriteOperationStartResult {
            operation_id: started.operation_id,
            operation_type: crate::types::WriteOperationType::Sync,
        });
        Self::outcome(&events, started).await.expect("the run finishes");
        events
    }
}

/// The server names the link when the old folder is looked at again, so the review doesn't hold.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_never_replaces_a_folder_through_a_link_in_it() {
    if skip_without_symlinks() {
        return;
    }
    let old_server = Ok(Reached::DirectlyOnAServerWithHints);
    for (name, direct, accept) in [
        ("mirror", Ok(Reached::Directly), false),
        ("mirror-old", old_server, true),
    ] {
        let rig = Rig::new(name, direct);
        let steps = rig.file_for_picked(&REVIEWED).await;
        let events = rig.mirror(steps, accept).await;
        rig.assert_nothing_moved(name);
        let done = events.source_items_done.lock_ignore_poison();
        assert!(done.iter().all(|item| item.skip_reason.is_some()), "{name}: {done:?}");
    }
}

/// A folder with no link in it is still replaced, over the connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_still_replaces_a_folder_with_no_link_in_it() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("mirror-plain");
    crate::local_disk::platform::remove_leaf(&rig.at("picked/link")).expect("clear");
    let steps = rig.file_for_picked(&REVIEWED[..4]).await;
    rig.mirror(steps, false).await;
    assert_eq!(std::fs::read(rig.at("picked")).expect("landed"), b"a file now");
    rig.assert_target_kept("a mirror");
}

/// The person went on without a connection, and it came up before the old folder went: it goes over
/// the connection then, which knows the link, ❌ never through the mount the run started on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_removes_the_old_folder_over_a_connection_that_came_up_meanwhile() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::new("mirror-late", Err(LinkDoubt::SignInNeeded));
    let mut steps = rig.file_for_picked(&REVIEWED).await;
    std::fs::write(rig.at("extra.txt"), b"extra").expect("write");
    let mounted = Rig::volume(&rig.share, Reached::Mounted, &rig.questions);
    let extra = TargetExpectation::read(&*mounted, &app_path_of(&rig.at("extra.txt"))).await;
    steps.push(SyncStep::Delete {
        side: SyncSide::Right,
        rel_path: "extra.txt".to_string(),
        how: SyncDeleteHow::Permanent,
        target: extra.expect("readable"),
        size_hint: None,
        replacement: None,
    });
    // `extra.txt` goes before the replacement's turn, and the connection is up from then on.
    let (volumes, root) = (Arc::clone(rig.engine.volumes()), app_path_of(&rig.share));
    let direct = Rig::volume(&rig.share, Reached::Directly, &rig.questions);
    let comes_up: Hook = Box::new(move || volumes.play_share(SHARE, &root, Ok(direct)));
    let mount = Rig::volume_with(&rig.share, Reached::Mounted, &rig.questions, Some(comes_up));
    rig.engine.volumes().register(SHARE, mount);

    let events = rig.mirror(steps, true).await;

    rig.assert_target_kept("a mirror whose connection came up late");
    assert_eq!(std::fs::read(rig.at("picked")).expect("landed"), b"a file now");
    assert!(
        is_link(&rig.at("picked (recovered)/link")),
        "what stayed is kept beside it"
    );
    assert_eq!(events.complete.lock_ignore_poison()[0].kept_aside.len(), 1);
}
