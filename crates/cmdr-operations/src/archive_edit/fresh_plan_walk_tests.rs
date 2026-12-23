//! How the planning walk spells the children it goes on with: the scan walk's
//! rule (`cmdr_fs::app_path::ListedFolder`), pinned at the plan.

use cmdr_fs::app_path;
use std::future::Future;
use std::sync::Mutex;

use super::*;
use crate::testing::TestOperations;
use crate::transfer::volume::forward_volume_methods;
use crate::types::LeftOutReason;
use cmdr_fs::volume::InMemoryVolume;

/// A source that records every folder the walk lists.
struct RecordingListing {
    inner: InMemoryVolume,
    listed: Mutex<Vec<String>>,
}

impl Volume for RecordingListing {
    forward_volume_methods!(inner => name, root, exists, is_directory, get_metadata, get_space_info);

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(cmdr_fs::volume::ListingProgress) + Sync)>,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            self.listed.lock().unwrap().push(path.as_str().to_string());
            self.inner.list_directory(path, on_progress).await
        })
    }
}

async fn plan_of(source: RecordingListing, top: &str) -> (Arc<RecordingListing>, Result<FreshPlan, EditError>) {
    let engine = TestOperations::new();
    let source = Arc::new(source);
    let as_volume: Arc<dyn Volume> = Arc::clone(&source) as Arc<dyn Volume>;
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let plan = plan_sources_with_context(
        &as_volume,
        // The selection as spelled, a non-canonical one included (the row door keeps it).
        &[AppPath::from_listed_row(top).expect("a row").into_owned()],
        ConflictResolution::Stop,
        &state,
        None,
        None,
    )
    .await;
    (source, plan)
}

/// ❗ A listed name that isn't one plain name never reaches the plan: re-pinned at the row
/// door, which refuses `a/b` and `..` where a backend lists them (the listing skips and
/// counts each), so no plan joins one. `Path::join` of `a/b` packed a different file under
/// the folder's name, and of `..` re-listed the parent.
#[test]
fn a_listed_name_that_is_no_plain_name_is_no_row() {
    for name in ["a/b", ".."] {
        let refused = FileEntry::from_listed_text(name, "/src/x.txt", false, false);
        assert!(
            matches!(refused, Err(cmdr_fs::entry::NotARow::Name(_))),
            "{name}: {refused:?}"
        );
    }
}

/// A selection spelled with a doubled `/` lists its own children by their
/// canonical path, the spelling every other walk hands a volume.
#[tokio::test]
async fn a_doubled_separator_in_a_selection_walks_its_children_canonically() {
    let inner = InMemoryVolume::new("remote");
    for dir in [app_path!("/src"), app_path!("/src/sub"), app_path!("/src/sub/d")] {
        inner.create_directory(dir).await.expect("mkdir");
    }
    inner
        .create_file(app_path!("/src/sub/d/f.txt"), b"x")
        .await
        .expect("seed");
    let source = RecordingListing {
        inner,
        listed: Mutex::default(),
    };

    let (source, plan) = plan_of(source, "/src//sub").await;

    assert!(plan.is_ok(), "the plan packs the folder");
    assert_eq!(*source.listed.lock().unwrap(), ["/src//sub", "/src/sub/d"]);
}

/// #2224: a link back up its own path, on a share that lists it as the folder it leads to, is
/// left out and counted like any link, and a link to a folder beside it still packs.
#[cfg(unix)] // `LocalPosixVolume`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_back_up_that_lists_as_a_folder_is_left_out_of_the_plan() {
    use cmdr_fs::testing::{FolderIds, hide_links_under, skip_without_symlinks};
    if skip_without_symlinks() {
        return;
    }
    for ids in [FolderIds::Kept, FolderIds::MadeUpPerPath] {
        let dir = crate::hidden_loop_tests::share("hidden-loop-plan");
        let _hidden = hide_links_under(&dir, ids);
        let source = crate::hidden_loop_tests::mounted_share(&dir);
        let state = Arc::new(TestOperations::new().new_operation_state(Duration::ZERO));

        let plan = plan_sources_with_context(
            &source,
            &[AppPath::from_listed_row("/album").expect("a row").into_owned()],
            ConflictResolution::Stop,
            &state,
            None,
            None,
        )
        .await
        .unwrap_or_else(|_| panic!("{ids:?}: the walk ends"));

        let mut names: Vec<&str> = plan.entries.iter().map(|entry| entry.name.as_str()).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "album/",
                "album/a.txt",
                "album/link/",
                "album/link/other.txt",
                "album/sub/",
                "album/sub/b.txt"
            ],
            "{ids:?}"
        );
        let left_out = plan.left_out.for_event().expect("the link is left out");
        assert_eq!(
            (left_out.item_count, left_out.reason),
            (1, LeftOutReason::Links),
            "{ids:?}"
        );
    }
}
