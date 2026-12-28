//! `forward_volume_methods!` covers the whole `Volume` trait, and its full
//! forward hands the engine the inner volume's answers, a server copy included.

use cmdr_operation_log::types::OperationId;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::volume::{InMemoryVolume, StreamLength, Volume};

use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::types::VolumeCopyConfig;

/// The trait's source, read so a method added to it without an arm fails here.
const TRAIT_SOURCE: &str = include_str!("../../../../cmdr-fs/src/volume/mod.rs");

/// The methods no arm forwards: `as_any` must answer the wrapper itself, and
/// `inject_error` is gated on a cmdr-fs feature the caller can't see.
const NOT_FORWARDED: [&str; 2] = ["as_any", "inject_error"];

/// Every method `pub trait Volume` declares, by name.
fn trait_method_names() -> BTreeSet<&'static str> {
    let body = TRAIT_SOURCE
        .split_once("\npub trait Volume: ")
        .expect("cmdr-fs declares `pub trait Volume`")
        .1;
    let body = body.split_once("\n}\n").expect("the trait's block closes").0;
    body.lines()
        .filter_map(|line| line.strip_prefix("    fn "))
        .map(|rest| rest.split(['<', '(']).next().expect("a method name"))
        .collect()
}

#[test]
fn every_trait_method_but_two_has_a_forwarding_arm() {
    let declared = trait_method_names();
    assert!(
        declared.len() > 100,
        "the trait parse found too few methods: {declared:?}"
    );
    let forwarded: BTreeSet<&str> = crate::forward_volume_methods!(@every_method_name)
        .iter()
        .copied()
        .collect();
    let expected: BTreeSet<&str> = declared
        .iter()
        .copied()
        .filter(|m| !NOT_FORWARDED.contains(m))
        .collect();
    assert_eq!(
        expected.difference(&forwarded).collect::<Vec<_>>(),
        Vec::<&&str>::new(),
        "trait methods with no arm in `forward_volume_methods!` (a wrapper would answer the trait default)"
    );
    assert_eq!(
        forwarded.difference(&expected).collect::<Vec<_>>(),
        Vec::<&&str>::new(),
        "arms naming no trait method"
    );
}

/// The full forward with nothing of its own: the engine sees the inner volume.
struct Passthrough {
    inner: Arc<InMemoryVolume>,
}

crate::forward_volume_methods!(impl Volume for Passthrough, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
});

/// A double that says something of its own about each file, in a module of its own as the full forward asks.
mod says_empty {
    use std::pin::Pin;
    use std::sync::Arc;

    use cmdr_fs::app_path::AppPath;
    use cmdr_fs::entry::FileEntry;
    use cmdr_fs::volume::{InMemoryVolume, VolumeError};

    pub(super) struct SaysEmpty {
        pub(super) inner: Arc<InMemoryVolume>,
    }

    crate::forward_volume_methods!(impl Volume for SaysEmpty, inner => every_other_method {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn get_metadata<'a>(
            &'a self,
            path: &'a AppPath,
        ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
            Box::pin(async move {
                let mut row = self.inner.get_metadata(path).await?;
                row.size = Some(0);
                Ok(row)
            })
        }
    });
}

fn passthrough(inner: InMemoryVolume) -> (Arc<InMemoryVolume>, Arc<Passthrough>) {
    let inner = Arc::new(inner);
    (Arc::clone(&inner), Arc::new(Passthrough { inner }))
}

#[tokio::test]
async fn the_full_forward_answers_as_the_inner_volume_does() {
    let (inner, wrapper) = passthrough(
        InMemoryVolume::new("test_share_1")
            .with_atomic_replace_rename()
            .with_copy_within()
            .with_single_shot_writes()
            .with_remote_window(2)
            .with_renames_by_copy(),
    );
    assert!(wrapper.supports_atomic_replace_rename());
    assert!(wrapper.supports_copy_within());
    assert!(!wrapper.operations_are_local());
    assert_eq!(wrapper.max_concurrent_ops(), inner.max_concurrent_ops());
    assert!(wrapper.write_is_single_shot(StreamLength::Known(10)).await);
    assert_eq!(
        wrapper.rename_work(app_path!("/")).await.ok(),
        inner.rename_work(app_path!("/")).await.ok()
    );
    assert!(
        wrapper.may_copy_on_server_from(wrapper.as_ref()),
        "the wrapper is the same volume as itself, so the inner's same-instance test says yes"
    );
    let other = InMemoryVolume::new("test_share_2").with_copy_within();
    assert!(
        !wrapper.may_copy_on_server_from(&other),
        "another volume is never the same server"
    );
}

/// ❗ The engine hands the destination the OUTERMOST wrapper as `source`: the
/// forward swaps it for the inner volume, or the copy would stream.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_within_one_wrapped_volume_runs_on_the_server() {
    let (inner, wrapper) = passthrough(InMemoryVolume::new("test_share_1").with_copy_within());
    inner.create_file(app_path!("/notes.txt"), b"some notes").await.unwrap();
    inner.create_directory(app_path!("/backup")).await.unwrap();
    let engine = TestOperations::new();

    super::copy::copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        &OperationId::from_wire("op-forward-copy-within"),
        &Arc::new(engine.new_operation_state(Duration::ZERO)),
        Arc::clone(&wrapper) as Arc<dyn Volume>,
        &[app_path!("/notes.txt").to_owned()],
        Arc::clone(&wrapper) as Arc<dyn Volume>,
        app_path!("/backup"),
        &VolumeCopyConfig::default(),
    )
    .await
    .expect("the copy lands");

    assert_eq!(inner.server_copies(), 1, "the server made the copy");
    assert!(inner.exists(app_path!("/backup/notes.txt")).await);
}

/// The engine looks at a file through both right before it deletes it, so a double that heard only one
/// would let its cell pass with nothing tested.
#[tokio::test]
async fn a_double_that_changes_a_files_look_changes_its_fresh_one_too() {
    let inner = Arc::new(InMemoryVolume::new("Source"));
    let file = app_path!("/a.txt");
    inner.create_file(file, b"alpha").await.expect("seed");
    let double = says_empty::SaysEmpty { inner };
    assert_eq!(double.get_metadata(file).await.expect("there").size, Some(0));
    assert_eq!(double.fresh_metadata(file).await.expect("there").size, Some(0));
}
