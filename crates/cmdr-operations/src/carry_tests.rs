use std::sync::Arc;

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{InMemoryVolume, StreamWritten, Volume, VolumeError};

use super::*;
use crate::testing::app_path_buf;
use crate::transfer::volume::{FaultyOp, FaultyVolume};

/// A volume holding `/d/a.txt`, `/d/deep/b.txt`, and nothing else.
async fn holding_a_folder(volume: InMemoryVolume) -> Arc<InMemoryVolume> {
    volume
        .create_directory_all(app_path!("/d/deep"))
        .await
        .expect("a folder");
    for (path, bytes) in [("/d/a.txt", b"a"), ("/d/deep/b.txt", b"b")] {
        volume.create_file(&app_path_buf(path), bytes).await.expect("a file");
    }
    Arc::new(volume)
}

fn object_store() -> InMemoryVolume {
    InMemoryVolume::new("Store")
        .with_object_store_renames()
        .with_copy_within()
}

/// Stops a carry once `left` files went.
pub(crate) struct StopsAfter(std::sync::atomic::AtomicUsize);

impl StopsAfter {
    pub(crate) fn files(left: usize) -> Self {
        Self(std::sync::atomic::AtomicUsize::new(left))
    }
}

impl Along for StopsAfter {
    fn stops(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst) == 0
    }

    fn moved(&self, _file: &AppPath) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

async fn there(volume: &dyn Volume, path: &str) -> bool {
    volume.get_metadata(&app_path_buf(path)).await.is_ok()
}

/// A folder is at its new name whole, and nothing is at the old one, whether the volume renames
/// it or it goes file by file.
#[tokio::test]
async fn a_folder_arrives_whole() {
    for volume in [InMemoryVolume::new("Disk"), object_store()] {
        let volume = holding_a_folder(volume).await;

        let carried = carry(&*volume, app_path!("/d"), app_path!("/kept"), &ToTheEnd).await;

        assert_eq!(carried.expect("carried"), Carried::Whole);
        assert!(there(&*volume, "/kept/a.txt").await && there(&*volume, "/kept/deep/b.txt").await);
        assert!(!there(&*volume, "/d").await, "nothing stays behind");
    }
}

/// ❗ A name something holds is refused, ❌ never filled up beside it.
#[tokio::test]
async fn a_taken_name_is_refused() {
    for volume in [InMemoryVolume::new("Disk"), object_store()] {
        let volume = holding_a_folder(volume).await;
        volume.create_directory(app_path!("/kept")).await.expect("a folder");

        let carried = carry(&*volume, app_path!("/d"), app_path!("/kept"), &ToTheEnd).await;

        assert!(matches!(carried, Err(VolumeError::AlreadyExists(_))), "{carried:?}");
        assert!(there(&*volume, "/d/a.txt").await && !there(&*volume, "/kept/a.txt").await);
    }
}

/// A carry a stop or a refusal cut off between two files goes home again, whole.
#[tokio::test]
async fn a_carry_cut_off_halfway_goes_home_whole() {
    let volume = holding_a_folder(object_store()).await;
    let after_one = StopsAfter::files(1);
    let stopped = carry(&*volume, app_path!("/d"), app_path!("/kept"), &after_one).await;
    assert!(matches!(stopped, Err(VolumeError::Cancelled(_))), "{stopped:?}");
    assert!(
        there(&*volume, "/kept").await && there(&*volume, "/d").await,
        "it's at both names"
    );

    let back = carry_back(&*volume, app_path!("/kept"), app_path!("/d"), &ToTheEnd).await;

    assert_eq!(back.expect("back"), Carried::Whole);
    assert!(there(&*volume, "/d/a.txt").await && there(&*volume, "/d/deep/b.txt").await);
    assert!(!there(&*volume, "/kept").await);
}

/// ❗ Going home never replaces what took a name meanwhile: that file stays where it was.
#[tokio::test]
async fn going_home_keeps_what_took_a_name() {
    let volume = holding_a_folder(object_store()).await;
    carry(&*volume, app_path!("/d"), app_path!("/kept"), &ToTheEnd)
        .await
        .expect("carried");
    volume.create_directory(app_path!("/d")).await.expect("a folder");
    volume
        .create_file(app_path!("/d/a.txt"), b"newer")
        .await
        .expect("a file");

    let back = carry_back(&*volume, app_path!("/kept"), app_path!("/d"), &ToTheEnd).await;

    assert_eq!(back.expect("back"), Carried::InPart);
    let newer = volume.get_metadata(app_path!("/d/a.txt")).await.expect("there");
    assert_eq!(newer.size, Some(5), "the newer file");
    assert!(
        there(&*volume, "/kept/a.txt").await,
        "and ours, still at its other name"
    );
    assert!(there(&*volume, "/d/deep/b.txt").await);
}

/// A volume's own refusal is the answer, and nothing goes file by file on a volume that renames.
#[tokio::test]
async fn a_refused_rename_stays_a_refusal() {
    let disk = holding_a_folder(InMemoryVolume::new("Disk")).await;
    let volume = FaultyVolume::wrapping(disk).failing_call(FaultyOp::Rename, 1, VolumeError::NotSupported);

    let carried = carry(&volume, app_path!("/d"), app_path!("/kept"), &ToTheEnd).await;

    assert!(matches!(carried, Err(VolumeError::NotSupported)), "{carried:?}");
    assert!(there(&volume, "/d/a.txt").await && !there(&volume, "/kept").await);
}

/// The kept names: an original keeps its extension last, a folder's part takes the suffix last,
/// and a taken name goes on to the next number.
#[tokio::test]
async fn an_entry_kept_beside_its_name_says_what_it_is() {
    let volume = InMemoryVolume::new("Disk");
    let keep = |from: &'static str, beside| {
        let volume = &volume;
        async move {
            let from: &AppPath = &app_path_buf(from);
            let kept = keep_beside(volume, from, app_path!("/v1.2"), beside, &ToTheEnd).await;
            kept.map(|kept| kept.wire().into_owned())
        }
    };
    for (beside, names) in [
        (Beside::Recovered, ["/v1 (recovered).2", "/v1 (recovered) (1).2"]),
        (Beside::Unfinished, ["/v1.2 (unfinished)", "/v1.2 (unfinished) (1)"]),
    ] {
        for name in names {
            volume.create_directory(app_path!("/x")).await.expect("a folder");
            assert_eq!(keep("/x", beside).await.as_deref(), Some(name));
        }
    }
}

/// A store whose every file is too big to rename in one call, as S3's past 64 MiB: it copies one on
/// the server, and refuses a copy onto a taken name.
struct BigObjects {
    inner: Arc<InMemoryVolume>,
    /// How many bytes each copy comes out short of its source.
    short_by: u64,
}

crate::forward_volume_methods!(impl Volume for BigObjects, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn rename<'a>(
        &'a self,
        _from: &'a AppPath,
        _to: &'a AppPath,
        _force: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    fn renames_can_copy(&self) -> bool {
        true
    }

    fn copy_on_server<'a>(
        &'a self,
        _source: &'a dyn Volume,
        from: &'a AppPath,
        to: &'a AppPath,
        mode: WriteMode,
        _progress: &'a dyn ServerCopyProgress,
    ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            assert!(mode.refuses_occupied(), "a copy that could replace something");
            let size = self.inner.get_metadata(from).await?.size.unwrap_or(0);
            let bytes = vec![b'x'; usize::try_from(size - self.short_by).expect("small")];
            self.inner.create_file(to, &bytes).await?;
            Ok(StreamWritten::nothing_refused(size))
        })
    }
});

/// A file too big for one call is copied on the server, and its original goes only after the copy
/// is there in full.
#[tokio::test]
async fn a_file_too_big_to_rename_is_copied_then_deleted() {
    for (short_by, arrives) in [(0, true), (1, false)] {
        let inner = holding_a_folder(InMemoryVolume::new("Store")).await;
        let volume = BigObjects { inner, short_by };

        let carried = carry(&volume, app_path!("/d/a.txt"), app_path!("/a"), &ToTheEnd).await;

        assert_eq!(carried.is_ok(), arrives, "{carried:?}");
        assert_eq!(
            there(&volume, "/d/a.txt").await,
            !arrives,
            "the original goes only for a whole copy"
        );
    }
}
