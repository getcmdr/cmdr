//! One volume taking another's place in the registry, with something in the way: another takeover
//! at once, the same instance again, a caller gone midway. Whoever is displaced is retired once.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::super::register_replacing_predecessor;
use super::tracking;
use crate::testing::{OwnNetwork, Said};
use cmdr_fs::testing::test_volume_id;

/// Installing the instance that already serves the id displaces nobody: retiring it
/// would leave the id on a volume whose watcher and reconnect loop just stopped.
#[tokio::test]
async fn installing_the_serving_instance_again_retires_nobody() {
    let own = OwnNetwork::new();
    let volume_id = test_volume_id("test-reinstalled-instance");
    let (volume, hooks) = tracking::TrackingVolume::create_at("/Volumes/testshare", None);

    own.live.registry.register(&volume_id, Arc::clone(&volume));
    register_replacing_predecessor(&own.live, &volume_id, Arc::clone(&volume)).await;
    crate::connect_wiring::install_retiring_incumbent(&own.live, &volume_id, Arc::clone(&volume)).await;

    assert_eq!(hooks.times_superseded.load(Ordering::Relaxed), 0);
    let serving = own.live.registry.get(&volume_id).expect("still registered");
    assert!(Arc::ptr_eq(&serving, &volume));
}

/// Two panes can install one saved place at once. Whatever the interleaving, every
/// instance but the one left serving is retired, and retired once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn installs_racing_for_one_id_retire_every_displaced_instance_once() {
    let own = Arc::new(OwnNetwork::new());
    let volume_id = test_volume_id("test-racing-installs");
    let start = Arc::new(tokio::sync::Barrier::new(16));

    let installs: Vec<_> = (0..16)
        .map(|_| {
            let (volume, hooks) = tracking::TrackingVolume::create_at("/srv/data", None);
            let (own, start, id) = (Arc::clone(&own), Arc::clone(&start), volume_id.clone());
            let installed = Arc::clone(&volume);
            let task = tokio::spawn(async move {
                start.wait().await;
                crate::connect_wiring::install_retiring_incumbent(&own.live, &id, installed).await;
            });
            (volume, hooks, task)
        })
        .collect();

    let mut installed = Vec::new();
    for (volume, hooks, task) in installs {
        task.await.expect("an install finishes");
        installed.push((volume, hooks));
    }
    let serving = own.live.registry.get(&volume_id).expect("one of them serves");
    for (volume, hooks) in installed {
        let expected = usize::from(!Arc::ptr_eq(&serving, &volume));
        assert_eq!(hooks.times_superseded.load(Ordering::Relaxed), expected);
    }
}

/// Two upgrades of one share at once, with its second mount arriving in between: whoever is
/// displaced is retired once, ❌ never the kept incumbent, and the panes hear of the one serving.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn upgrades_racing_a_second_mount_retire_only_whom_they_displaced() {
    let own = Arc::new(OwnNetwork::new());
    let volume_id = test_volume_id("test-racing-upgrades");
    let start = Arc::new(tokio::sync::Barrier::new(16));

    let mut upgrades = Vec::new();
    for n in 0..16 {
        let root = ["/Volumes/testshare", "/Volumes/testshare-1"][n % 2];
        let (volume, hooks) = tracking::TrackingVolume::create_at(root, None);
        let (own, start, id) = (Arc::clone(&own), Arc::clone(&start), volume_id.clone());
        let installed = Arc::clone(&volume);
        let task = tokio::spawn(async move {
            start.wait().await;
            register_replacing_predecessor(&own.live, &id, installed).await;
        });
        upgrades.push((volume, hooks, task));
    }

    let mut done = Vec::new();
    for (volume, hooks, task) in upgrades {
        task.await.expect("an upgrade finishes");
        done.push((volume, hooks));
    }
    let serving = own.live.registry.get(&volume_id).expect("one of them serves");
    for (volume, hooks) in done {
        // One at the other root was never let in, so nobody displaced it.
        let displaced = volume.root() == serving.root() && !Arc::ptr_eq(&serving, &volume);
        assert_eq!(hooks.times_superseded.load(Ordering::Relaxed), usize::from(displaced));
        assert!(!hooks.unmounted.load(Ordering::Relaxed));
    }
    let said = own.news.said();
    assert!(
        said.iter()
            .any(|said| matches!(said, Said::BackendReplaced(id) if *id == volume_id))
    );
}

/// A connect the person calls off can be dropped right as its volume lands. The volume it
/// displaced has lost the id by then, so it's retired all the same.
#[tokio::test]
async fn an_install_dropped_as_it_lands_still_retires_whom_it_displaced() {
    let own = OwnNetwork::new();
    let volume_id = test_volume_id("test-dropped-install");
    let (old, old_hooks) = tracking::TrackingVolume::create_at("/srv/data", None);
    let (new, new_hooks) = tracking::TrackingVolume::create_at("/srv/data", None);
    own.live.registry.register(&volume_id, old);

    let mut install = Box::pin(register_replacing_predecessor(&own.live, &volume_id, Arc::clone(&new)));
    // One poll, whatever it answers: the swap happens in it.
    let _ = futures_util::poll!(install.as_mut());
    drop(install);

    let serving = own.live.registry.get(&volume_id).expect("still registered");
    assert!(Arc::ptr_eq(&serving, &new));
    cmdr_fs::testing::wait_until_async(Duration::from_secs(5), "the displaced volume to retire", || {
        old_hooks.times_superseded.load(Ordering::Relaxed) == 1
    })
    .await;
    assert_eq!(new_hooks.times_superseded.load(Ordering::Relaxed), 0);
}
