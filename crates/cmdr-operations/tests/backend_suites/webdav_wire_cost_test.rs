//! What one upload costs a WebDAV server, counted on the wire.
//!
//! The transfer engine stages every write itself: the bytes go to a
//! `.cmdr-tmp-*` sibling and a rename (`MOVE`) gives them their name. The
//! backend's `write_from_stream` is a plain `PUT` to whatever path it's handed,
//! so a file costs ONE `PUT` and ONE `MOVE`. A backend that staged again under
//! the engine's temp would cost a second `MOVE` per file and put a second temp
//! in the user's folder; these cells count the requests so that can't come
//! back unnoticed. `crates/cmdr-webdav/DETAILS.md` § "Write staging" has the
//! decision.
//!
//! The counts come from the proxy in `webdav_refusing_proxy_test_support.rs`,
//! refusing nothing here: it sees every request, one per connection.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_archive::ArchiveVolume;
use cmdr_archive::test_fixtures::gzipped;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_webdav::volume::testing::scratch_dir_at;

use super::network_semantics_test_support::{local_volume, seed, try_read};
use super::network_transfer_test_support::{assert_no_staging_litter, clean_deep, self_describing_bytes};
use super::webdav_refusing_proxy_test_support::{Answer, PathRule, Refusal, RefusingProxy, through_a_refusing_proxy};
use super::webdav_test_support::{WebdavFixture, connect};
use crate::operations_host::app_engine;
use cmdr_operations::testing::new_operation_state;
use cmdr_operations::testing::{CollectorEventSink, copy_volumes_with_progress};
use cmdr_operations::{ConflictResolution, VolumeCopyConfig};

/// A live volume behind a proxy that only counts, and a scratch directory on it.
async fn counted() -> (RefusingProxy, Arc<dyn Volume>, PathBuf) {
    counted_refusing(Refusal::NOTHING).await
}

/// [`counted`], behind a proxy that also refuses what `refusal` names.
async fn counted_refusing(refusal: Refusal) -> (RefusingProxy, Arc<dyn Volume>, PathBuf) {
    let (proxy, volume) = through_a_refusing_proxy(refusal).await;
    let dir = cmdr_operations::testing::std_view(&scratch_dir_at(&volume).await);
    (proxy, Arc::new(volume), dir)
}

/// Copies `sources` from `local` into `dir` on the server under `policy`, and
/// insists it succeeded.
async fn copy_up(
    local: Arc<dyn Volume>,
    sources: &[PathBuf],
    remote: &Arc<dyn Volume>,
    dir: &Path,
    policy: ConflictResolution,
    label: &str,
) {
    let result = copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        label,
        &Arc::new(new_operation_state(app_engine(), Duration::from_millis(200))),
        local,
        &cmdr_operations::testing::app_paths_of(sources),
        Arc::clone(remote),
        &cmdr_operations::testing::app_path_of(dir),
        &VolumeCopyConfig {
            conflict_resolution: policy,
            ..VolumeCopyConfig::default()
        },
    )
    .await;
    assert!(result.is_ok(), "{label}: {:?}", result.err().map(|f| f.error));
}

/// A decoded length past what the backend reads before a request goes out (1 MiB).
const BIG: usize = 1024 * 1024 + 70_001;

/// A gzip of `content`, whose decoded length shows only at its end, on the local
/// disk and browsed as the folder holding `log.txt`. The dir outlives the volume.
fn gz_source(content: &[u8]) -> (TestDir, PathBuf, Arc<dyn Volume>) {
    let dir = TestDir::new("wire-cost-gz");
    let path = dir.join("log.txt.gz");
    std::fs::write(&path, gzipped(content)).expect("write the archive");
    let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    let volume = ArchiveVolume::new_at(
        parent,
        cmdr_operations::testing::app_path_of(&path),
        cmdr_archive::format_for_name("log.txt.gz").expect("a compressed suffix"),
        VolumeHost::detached(),
    );
    (dir, path, Arc::new(volume))
}

/// Copies a gzip's one file, `len` bytes of it, into `dir` and checks it landed
/// whole.
async fn copy_a_gz_up(len: usize, remote: &Arc<dyn Volume>, dir: &Path, label: &str) {
    let content = self_describing_bytes(len, label);
    let (_kept, archive, source) = gz_source(&content);
    let inner = archive.join("log.txt");
    copy_up(source, &[inner], remote, dir, ConflictResolution::Overwrite, label).await;
    let landed = try_read(remote.as_ref(), &dir.join("log.txt")).await;
    assert!(landed == Some(content), "{label}: the decoded file must land whole");
    assert_no_staging_litter(remote.as_ref(), dir, label).await;
}

/// A file whose length shows only at its end goes up as it decodes: one `PUT`,
/// naming no length, and one `MOVE`. The proxy refuses nothing, and counts what
/// it would have.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the WebDAV fixture stack: apps/desktop/test/webdav-servers/start.sh (webdav-fixture)"]
async fn webdav_integration_a_file_of_unknown_length_costs_one_put_and_one_move() {
    let (proxy, remote, dir) = counted().await;

    copy_a_gz_up(BIG, &remote, &dir, "wire-cost-unknown").await;

    assert_eq!(proxy.requests("PUT"), 1, "decoded and sent in one go");
    assert_eq!(proxy.requests("MOVE"), 1, "the engine's landing");
    assert!(remote.supports_unknown_length_writes(), "and the server took it");
    clean_up_past_the_proxy(&dir).await;
}

/// A small one ends before a request goes out, so it names its length like any
/// small file: a proxy that wants one on every upload has nothing to refuse.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the WebDAV fixture stack: apps/desktop/test/webdav-servers/start.sh (webdav-fixture)"]
async fn webdav_integration_a_small_file_of_unknown_length_is_sent_with_its_length() {
    let (proxy, remote, dir) = counted_refusing(Refusal {
        method: "PUT",
        path: PathRule::AnyWithoutALength,
        status: 411,
        answer: Answer::BeforeTheBody,
    })
    .await;

    copy_a_gz_up(2_000, &remote, &dir, "wire-cost-small").await;

    assert_eq!((proxy.refused(), proxy.requests("PUT")), (0, 1), "one PUT, taken");
    assert_eq!(proxy.requests("MOVE"), 1, "the engine's landing");
    assert!(remote.supports_unknown_length_writes(), "nothing was learned");
    clean_up_past_the_proxy(&dir).await;
}

/// Behind a proxy that wants a length on every upload, the first such file costs
/// one refused `PUT` and lands with its length measured; the next one is
/// measured from the start.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the WebDAV fixture stack: apps/desktop/test/webdav-servers/start.sh (webdav-fixture)"]
async fn webdav_integration_a_proxy_that_wants_lengths_costs_one_refused_put_per_connection() {
    let (proxy, remote, dir) = counted_refusing(Refusal {
        method: "PUT",
        path: PathRule::AnyWithoutALength,
        status: 411,
        answer: Answer::BeforeTheBody,
    })
    .await;

    copy_a_gz_up(BIG, &remote, &dir, "wire-cost-411").await;
    assert_eq!(
        (proxy.refused(), proxy.requests("PUT")),
        (1, 2),
        "one refused, one with its length"
    );

    copy_a_gz_up(BIG, &remote, &dir, "wire-cost-411-again").await;
    assert_eq!(
        (proxy.refused(), proxy.requests("PUT")),
        (1, 3),
        "the volume remembered"
    );
    clean_up_past_the_proxy(&dir).await;
}

/// The same behind a proxy that says it badly, with a 400: each file still lands
/// with its length measured, and it takes two refusals before the volume
/// measures from the start.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the WebDAV fixture stack: apps/desktop/test/webdav-servers/start.sh (webdav-fixture)"]
async fn webdav_integration_a_proxy_that_refuses_unknown_lengths_with_a_400_is_remembered_after_two() {
    let (proxy, remote, dir) = counted_refusing(Refusal {
        method: "PUT",
        path: PathRule::AnyWithoutALength,
        status: 400,
        answer: Answer::BeforeTheBody,
    })
    .await;

    for (label, expected) in [
        ("wire-cost-400", (1, 2)),
        ("wire-cost-400-again", (2, 4)),
        ("wire-cost-400-settled", (2, 5)),
    ] {
        copy_a_gz_up(BIG, &remote, &dir, label).await;
        assert_eq!((proxy.refused(), proxy.requests("PUT")), expected, "{label}");
    }
    clean_up_past_the_proxy(&dir).await;
}

/// Removes a cell's scratch directory through a direct connection, found again
/// by name (the proxied volume's paths carry the proxy's port).
async fn clean_up_past_the_proxy(dir: &Path) {
    let direct = connect(WebdavFixture::Stock).await;
    let name = dir.file_name().expect("a scratch dir has a name");
    clean_deep(&direct, &cmdr_operations::testing::std_view(direct.root()).join(name)).await;
}

/// Three new files in a folder: one `PUT` and one `MOVE` each.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the WebDAV fixture stack: apps/desktop/test/webdav-servers/start.sh (webdav-fixture)"]
async fn webdav_integration_a_new_file_costs_one_put_and_one_move() {
    let (proxy, remote, dir) = counted().await;
    let files: [(&str, &[u8]); 3] = [("a.txt", b"SRC-a"), ("b.txt", b"SRC-b"), ("c.txt", b"SRC-c")];
    let (local_dir, local) = local_volume("wire-cost-new");
    seed(local.as_ref(), Path::new("album"), &files).await;

    copy_up(
        local,
        &[local_dir.join("album")],
        &remote,
        &dir,
        ConflictResolution::Skip,
        "wire-cost-new",
    )
    .await;

    for (name, bytes) in files {
        assert_eq!(
            try_read(remote.as_ref(), &dir.join("album").join(name))
                .await
                .as_deref(),
            Some(bytes),
            "the copy of {name} must land whole"
        );
    }
    assert_no_staging_litter(remote.as_ref(), &dir.join("album"), "a finished upload").await;
    assert_eq!(proxy.requests("PUT"), 3, "one PUT per file");
    assert_eq!(
        proxy.requests("MOVE"),
        3,
        "❗ one MOVE per file: the engine's landing. A second means the backend staged under the engine's temp again"
    );
    clean_up_past_the_proxy(&dir).await;
}

/// An Overwrite: the upload rides the conflict layer's safe-replace temp, then
/// the original moves aside, the temp takes its name, and the aside goes
/// (WebDAV has no one-step replace, so the swap keeps the original whole until
/// the new bytes are at its name). One `PUT`, two `MOVE`s, and one `DELETE`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the WebDAV fixture stack: apps/desktop/test/webdav-servers/start.sh (webdav-fixture)"]
async fn webdav_integration_an_overwrite_costs_one_put_two_moves_and_one_delete() {
    let (proxy, remote, dir) = counted().await;
    seed(remote.as_ref(), &dir, &[("report.txt", b"DEST-old-report")]).await;
    let (local_dir, local) = local_volume("wire-cost-overwrite");
    seed(
        local.as_ref(),
        Path::new(""),
        &[("report.txt", b"SRC-new-report, longer")],
    )
    .await;
    // The seed went through the proxy too; count from here.
    let (puts, moves, deletes) = (proxy.requests("PUT"), proxy.requests("MOVE"), proxy.requests("DELETE"));

    copy_up(
        local,
        &[local_dir.join("report.txt")],
        &remote,
        &dir,
        ConflictResolution::Overwrite,
        "wire-cost-overwrite",
    )
    .await;

    assert_eq!(
        try_read(remote.as_ref(), &dir.join("report.txt")).await.as_deref(),
        Some(b"SRC-new-report, longer".as_slice())
    );
    assert_no_staging_litter(remote.as_ref(), &dir, "a finished overwrite").await;
    assert_eq!(proxy.requests("PUT") - puts, 1, "one PUT");
    assert_eq!(
        proxy.requests("MOVE") - moves,
        2,
        "❗ two MOVEs: the original aside, the temp onto its name. A third means the backend staged under the engine's temp again"
    );
    assert_eq!(
        proxy.requests("DELETE") - deletes,
        1,
        "one DELETE: the original's aside, once the new bytes are at its name"
    );
    clean_up_past_the_proxy(&dir).await;
}
