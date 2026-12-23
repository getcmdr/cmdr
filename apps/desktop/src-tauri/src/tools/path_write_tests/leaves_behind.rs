//! The question about a move that COPIES says what stays (#2276), with the app's real rules: a move
//! off this disk to another volume, and one inside a bucket. It's information, so a yes changes
//! nothing about it, and a look that had to stop early never turns a yes down.
#![cfg(unix)]

use std::sync::Arc;

use cmdr_agent_tools::write::{TransferKind, start_transfer};
use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::types::Initiator;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::super::ask::{AskFacts, AskPlan, PathWriteLeavesBehind, gate};
use super::{FixedFacts, Rig, app_with_window, asked, call_agreed_to, is_refusal, person_saying_yes_after, rig_over};

/// The boot disk plus `cloud`, a bucket at a root of its own, so no path of this disk reads as
/// one of its. Its folders rename by copying.
async fn rig_with_a_bucket(label: &str) -> (Rig, Arc<InMemoryVolume>) {
    let cloud = Arc::new(
        InMemoryVolume::new("Cloud")
            .with_root("/bucket")
            .with_object_store_renames(),
    );
    crate::file_system::volume::manager::get_volume_manager().register_if_absent(
        &cmdr_fs::testing::test_volume_id("cloud"),
        Arc::clone(&cloud) as Arc<dyn Volume>,
    );
    let rig = rig_over(label, |mut facts| {
        let mut bucket = facts.volumes[0].clone();
        bucket.id = "cloud".into();
        bucket.name = "Cloud".into();
        bucket.root = "/bucket".into();
        facts.volumes.push(bucket);
        Arc::new(FixedFacts(facts))
    });
    put(&cloud, "/bucket/out/already.txt").await;
    (rig, cloud)
}

async fn put(volume: &InMemoryVolume, file: &str) {
    let file = AppPath::from_normalized(file).expect("canonical");
    volume
        .create_directory_all(file.parent().expect("a folder"))
        .await
        .expect("a folder");
    volume.create_file(file, b"x").await.expect("a file");
}

fn stays(facts: &AskFacts) -> Option<PathWriteLeavesBehind> {
    let AskFacts::PathWrite {
        leaves_behind,
        cautions,
        ..
    } = facts
    else {
        panic!("a path write: {facts:?}")
    };
    assert!(cautions.is_empty(), "it asks for no yes of its own: {cautions:?}");
    leaves_behind.clone()
}

fn in_the_bucket(path: &str) -> Value {
    json!({ "paths": [path], "volumeId": "cloud", "destination": "/bucket/out", "destinationVolumeId": "cloud" })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_question_names_what_a_move_to_another_volume_leaves_and_the_move_leaves_it() {
    let (rig, cloud) = rig_with_a_bucket("leaves-behind-volumes").await;
    rig.make("proj/a.txt", "a");
    rig.make("proj/.env", "SECRET=1");
    rig.make("proj/deploy/.ssh/id_ed25519", "key");
    let mut params = rig.params(&["proj"], "unused");
    params["destination"] = json!("/bucket/out");
    params["destinationVolumeId"] = json!("cloud");
    let app = app_with_window();
    person_saying_yes_after(&app, || {});

    let facts = asked(&app, &rig, TransferKind::Move, &params)
        .await
        .expect("a yes")
        .expect("it asked");
    assert_eq!(
        stays(&facts),
        Some(PathWriteLeavesBehind {
            first: Some(rig.path("proj/.env")),
            more: 1,
            may_be_more: false,
        })
    );

    start_transfer(&rig.host, &call_agreed_to(Some(facts)), TransferKind::Move, &params)
        .await
        .expect("it starts");
    rig.settled().await;
    assert!(rig.root.join("proj/.env").exists(), "a yes takes nothing private along");
    assert!(rig.root.join("proj/deploy/.ssh/id_ed25519").exists());
    assert!(!rig.root.join("proj/a.txt").exists(), "the rest moved");
    assert!(
        cloud
            .exists(AppPath::from_normalized("/bucket/out/proj/a.txt").expect("canonical"))
            .await
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inside_a_bucket_it_names_what_stays_and_stays_quiet_when_nothing_does() {
    let (rig, cloud) = rig_with_a_bucket("leaves-behind-bucket").await;
    put(&cloud, "/bucket/plain/a.txt").await;
    put(&cloud, "/bucket/proj/a.txt").await;
    put(&cloud, "/bucket/proj/.env").await;
    let app = app_with_window();
    person_saying_yes_after(&app, || {});
    for (source, expected) in [
        ("/bucket/plain", None),
        (
            "/bucket/proj",
            Some(PathWriteLeavesBehind {
                first: Some("/bucket/proj/.env".to_string()),
                more: 0,
                may_be_more: false,
            }),
        ),
    ] {
        let facts = asked(&app, &rig, TransferKind::Move, &in_the_bucket(source))
            .await
            .expect("a yes")
            .expect("it asked");
        assert_eq!(stays(&facts), expected, "{source}");
    }
}

/// `~/Library/Containers` holds private data by where it sits. A move that copies leaves it, so the
/// question says so, ❌ never "moving it takes all of that along".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_never_says_a_copying_move_takes_private_data_along() {
    let (rig, _cloud) = rig_with_a_bucket("leaves-behind-anchored").await;
    rig.make("Users/someone/Library/Containers/com.apple.mail/Data/inbox", "mail");
    let mut params = rig.params(&["Users/someone/Library/Containers"], "unused");
    params["destination"] = json!("/bucket/out");
    params["destinationVolumeId"] = json!("cloud");
    let app = app_with_window();
    person_saying_yes_after(&app, || {});

    let facts = asked(&app, &rig, TransferKind::Move, &params)
        .await
        .expect("a yes")
        .expect("it asked");

    let AskFacts::PathWrite {
        leaves_behind,
        cautions,
        ..
    } = &facts
    else {
        panic!("a path write")
    };
    assert!(
        !super::whys(cautions).contains(&super::PathWriteCaution::HoldsPrivateData),
        "{cautions:?}"
    );
    assert!(
        leaves_behind.as_ref().is_some_and(|left| left.first.is_some()),
        "{leaves_behind:?}"
    );
}

/// Two bounded looks at one big folder can end at different places. That's no reason to turn a yes
/// down; two whole looks that differ are.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_look_that_ended_early_never_turns_a_yes_down() {
    let (rig, cloud) = rig_with_a_bucket("leaves-behind-early").await;
    put(&cloud, "/bucket/proj/.env").await;
    put(&cloud, "/bucket/proj/a.txt").await;
    let app = app_with_window();
    person_saying_yes_after(&app, || {});
    let whole = asked(&app, &rig, TransferKind::Move, &in_the_bucket("/bucket/proj"))
        .await
        .expect("a yes")
        .expect("it asked");
    // The same plan, had the look found nothing before it ended (`complete`, or not).
    let having_found_nothing = |complete: bool| {
        let mut facts = whole.clone();
        let AskFacts::PathWrite {
            leaves_behind,
            intent: Some(intent),
            ..
        } = &mut facts
        else {
            panic!("a path write")
        };
        *leaves_behind = (!complete).then_some(PathWriteLeavesBehind {
            first: None,
            more: 0,
            may_be_more: true,
        });
        let left = intent.leaves_behind.as_mut().expect("it copies");
        left.left = cmdr_operations::SkippedItems::default();
        left.complete = complete;
        facts
    };

    for (second_look, holds) in [(having_found_nothing(false), true), (having_found_nothing(true), false)] {
        let looks = std::sync::Mutex::new(vec![second_look, whole.clone()]);
        let answer = gate(app.handle(), Initiator::AiClient, &CancellationToken::new(), || {
            let facts = looks.lock().expect("no poison").pop().expect("two looks");
            async move { AskPlan::Ask(facts) }
        })
        .await;
        match holds {
            true => assert_eq!(
                answer.expect("the yes holds"),
                Some(whole.clone()),
                "it runs what was shown"
            ),
            false => assert!(is_refusal(&answer.expect_err("it changed"), "changedWhileAsking")),
        }
    }
}
