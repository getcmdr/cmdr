//! Conditional-resolution tests for `conflict.rs`: `OverwriteSmaller` and
//! `OverwriteOlder` at the volume seam. A `#[path]` child of `conflict.rs`, so
//! `super::` is `conflict` and `super::super::` is `volume` — the same
//! one-level-shallower rule every `*_tests.rs` in this directory follows.

use super::*;
use cmdr_fs::app_path;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::InMemoryVolume;
use std::path::Path;
use std::sync::Arc;

// ======================================================================
// Conditional resolution (OverwriteSmaller / OverwriteOlder)
// ======================================================================
//
// Same data-safety contract as the local-FS path: a destination is
// overwritten ONLY when strictly smaller, or older by more than two seconds.
// The volume side has two extra wrinkles the local side doesn't:
//   1. Size hints from the caller (preview scan) can short-circuit the `get_metadata` round-trip;
//      tests cover both hint-provided and hint-absent paths.
//   2. Volume backends may not surface `modified_at` (SMB servers vary). OverwriteOlder must Skip
//      rather than overwrite when mtime is unknown on either side.

/// Build an InMemoryVolume holding a single file at `path` with the given
/// `size` and `modified_at`. The volume's `get_metadata` will return
/// exactly these values, letting tests pin the comparison behavior
/// independent of clock drift.
fn volume_with_file(name: &str, path: &str, size: u64, modified_at: Option<u64>) -> Arc<InMemoryVolume> {
    let entry = FileEntry {
        size: Some(size),
        modified_at,
        created_at: modified_at,
        permissions: 0o644,
        owner: "testuser".to_string(),
        group: "staff".to_string(),
        ..FileEntry::test_row(path.rsplit('/').next().unwrap_or(path), path, false, false)
    };
    Arc::new(InMemoryVolume::with_entries(name, vec![entry]))
}

/// An operation's state for the reducer's outage wait.
fn state() -> Arc<WriteOperationState> {
    Arc::new(crate::testing::TestOperations::new().new_operation_state(std::time::Duration::from_millis(0)))
}

// ----- OverwriteSmaller -----

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_smaller_overwrites_when_dest_strictly_smaller_via_hints() {
    let src: Arc<dyn Volume> = volume_with_file("src", "/f.bin", 1000, Some(100));
    let dst: Arc<dyn Volume> = volume_with_file("dst", "/f.bin", 500, Some(100));

    let resolved = reduce_volume_conditional_resolution(
        &state(),
        ConflictResolution::OverwriteSmaller,
        &src,
        app_path!("/f.bin"),
        &dst,
        app_path!("/f.bin"),
        Some(1000),
        Some(500),
    )
    .await
    .expect("the stats answer");

    assert_eq!(resolved, ConflictResolution::Overwrite);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_smaller_skips_when_dest_equal_size() {
    let src: Arc<dyn Volume> = volume_with_file("src", "/f.bin", 500, Some(100));
    let dst: Arc<dyn Volume> = volume_with_file("dst", "/f.bin", 500, Some(100));

    let resolved = reduce_volume_conditional_resolution(
        &state(),
        ConflictResolution::OverwriteSmaller,
        &src,
        app_path!("/f.bin"),
        &dst,
        app_path!("/f.bin"),
        Some(500),
        Some(500),
    )
    .await
    .expect("the stats answer");

    assert_eq!(
        resolved,
        ConflictResolution::Skip,
        "Equal-size dst must NOT be overwritten on a volume any more than on local FS"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_smaller_skips_when_dest_larger() {
    let src: Arc<dyn Volume> = volume_with_file("src", "/f.bin", 100, Some(100));
    let dst: Arc<dyn Volume> = volume_with_file("dst", "/f.bin", 9999, Some(100));

    let resolved = reduce_volume_conditional_resolution(
        &state(),
        ConflictResolution::OverwriteSmaller,
        &src,
        app_path!("/f.bin"),
        &dst,
        app_path!("/f.bin"),
        Some(100),
        Some(9999),
    )
    .await
    .expect("the stats answer");

    assert_eq!(
        resolved,
        ConflictResolution::Skip,
        "Larger dst must NOT be overwritten — would clobber the user's keeper file"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_smaller_falls_back_to_get_metadata_when_hints_missing() {
    // Critical: when the caller (move path, no scan phase) passes no hints,
    // the reducer must `get_metadata` from each volume rather than
    // defaulting to Skip on absent hints. Otherwise OverwriteSmaller would
    // never actually overwrite on moves.
    let src: Arc<dyn Volume> = volume_with_file("src", "/f.bin", 1000, Some(100));
    let dst: Arc<dyn Volume> = volume_with_file("dst", "/f.bin", 500, Some(100));

    let resolved = reduce_volume_conditional_resolution(
        &state(),
        ConflictResolution::OverwriteSmaller,
        &src,
        app_path!("/f.bin"),
        &dst,
        app_path!("/f.bin"),
        None,
        None,
    )
    .await
    .expect("the stats answer");

    assert_eq!(
        resolved,
        ConflictResolution::Overwrite,
        "With no hints, the reducer should still get_metadata and compare correctly"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_smaller_skips_when_dest_metadata_unavailable() {
    // Source is fine but dest get_metadata fails (path missing). Reducer
    // must Skip — we can't prove the destination is smaller, so we never
    // touch it.
    let src: Arc<dyn Volume> = volume_with_file("src", "/f.bin", 1000, Some(100));
    let dst: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dst")); // empty

    let resolved = reduce_volume_conditional_resolution(
        &state(),
        ConflictResolution::OverwriteSmaller,
        &src,
        app_path!("/f.bin"),
        &dst,
        app_path!("/f.bin"),
        None,
        None,
    )
    .await
    .expect("the stats answer");

    assert_eq!(resolved, ConflictResolution::Skip);
}

// ----- OverwriteOlder -----

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_older_overwrites_when_dest_strictly_older() {
    let src: Arc<dyn Volume> = volume_with_file("src", "/f.bin", 100, Some(1_700_000_000));
    let dst: Arc<dyn Volume> = volume_with_file("dst", "/f.bin", 100, Some(1_600_000_000));

    let resolved = reduce_volume_conditional_resolution(
        &state(),
        ConflictResolution::OverwriteOlder,
        &src,
        app_path!("/f.bin"),
        &dst,
        app_path!("/f.bin"),
        None,
        None,
    )
    .await
    .expect("the stats answer");

    assert_eq!(resolved, ConflictResolution::Overwrite);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_older_skips_when_dest_equal_mtime() {
    let src: Arc<dyn Volume> = volume_with_file("src", "/f.bin", 100, Some(1_600_000_000));
    let dst: Arc<dyn Volume> = volume_with_file("dst", "/f.bin", 100, Some(1_600_000_000));

    let resolved = reduce_volume_conditional_resolution(
        &state(),
        ConflictResolution::OverwriteOlder,
        &src,
        app_path!("/f.bin"),
        &dst,
        app_path!("/f.bin"),
        None,
        None,
    )
    .await
    .expect("the stats answer");

    assert_eq!(resolved, ConflictResolution::Skip);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_older_counts_times_two_seconds_apart_as_equal() {
    let src: Arc<dyn Volume> = volume_with_file("src", "/f.bin", 100, Some(1_600_000_003));

    for (dest_modified, expected) in [
        (1_600_000_002, ConflictResolution::Skip),
        (1_600_000_001, ConflictResolution::Skip),
        (1_600_000_000, ConflictResolution::Overwrite),
    ] {
        let dst: Arc<dyn Volume> = volume_with_file("dst", "/f.bin", 100, Some(dest_modified));
        let resolved = reduce_volume_conditional_resolution(
            &state(),
            ConflictResolution::OverwriteOlder,
            &src,
            app_path!("/f.bin"),
            &dst,
            app_path!("/f.bin"),
            None,
            None,
        )
        .await
        .expect("the stats answer");

        assert_eq!(resolved, expected, "destination modified at {dest_modified}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_older_skips_when_dest_strictly_newer() {
    let src: Arc<dyn Volume> = volume_with_file("src", "/f.bin", 100, Some(1_600_000_000));
    let dst: Arc<dyn Volume> = volume_with_file("dst", "/f.bin", 100, Some(1_700_000_000));

    let resolved = reduce_volume_conditional_resolution(
        &state(),
        ConflictResolution::OverwriteOlder,
        &src,
        app_path!("/f.bin"),
        &dst,
        app_path!("/f.bin"),
        None,
        None,
    )
    .await
    .expect("the stats answer");

    assert_eq!(
        resolved,
        ConflictResolution::Skip,
        "Newer dst must NOT be overwritten — would clobber the user's fresher file"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_older_skips_when_source_mtime_unknown() {
    // Many SMB servers don't surface modified_at reliably. The reducer
    // must fail closed to Skip rather than defaulting to overwrite.
    let src: Arc<dyn Volume> = volume_with_file("src", "/f.bin", 100, None);
    let dst: Arc<dyn Volume> = volume_with_file("dst", "/f.bin", 100, Some(1_600_000_000));

    let resolved = reduce_volume_conditional_resolution(
        &state(),
        ConflictResolution::OverwriteOlder,
        &src,
        app_path!("/f.bin"),
        &dst,
        app_path!("/f.bin"),
        None,
        None,
    )
    .await
    .expect("the stats answer");

    assert_eq!(
        resolved,
        ConflictResolution::Skip,
        "Unknown source mtime must fail closed; we cannot prove dst is older"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_older_skips_when_dest_mtime_unknown() {
    let src: Arc<dyn Volume> = volume_with_file("src", "/f.bin", 100, Some(1_700_000_000));
    let dst: Arc<dyn Volume> = volume_with_file("dst", "/f.bin", 100, None);

    let resolved = reduce_volume_conditional_resolution(
        &state(),
        ConflictResolution::OverwriteOlder,
        &src,
        app_path!("/f.bin"),
        &dst,
        app_path!("/f.bin"),
        None,
        None,
    )
    .await
    .expect("the stats answer");

    assert_eq!(
        resolved,
        ConflictResolution::Skip,
        "Unknown dest mtime must fail closed; we cannot prove it's older"
    );
}

// ----- Pass-through -----

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_non_conditional_variants_pass_through_unchanged() {
    let src: Arc<dyn Volume> = volume_with_file("src", "/f.bin", 100, Some(1_600_000_000));
    let dst: Arc<dyn Volume> = volume_with_file("dst", "/f.bin", 100, Some(1_600_000_000));

    for v in [
        ConflictResolution::Stop,
        ConflictResolution::Skip,
        ConflictResolution::Overwrite,
        ConflictResolution::Rename,
    ] {
        let resolved = reduce_volume_conditional_resolution(
            &state(),
            v,
            &src,
            app_path!("/f.bin"),
            &dst,
            app_path!("/f.bin"),
            Some(100),
            Some(100),
        )
        .await
        .expect("the stats answer");
        assert_eq!(resolved, v, "Variant {v:?} must pass through unchanged");
    }
}

// ----- Axis independence -----

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_smaller_ignores_mtime() {
    // Smaller AND newer dst: still overwrite under OverwriteSmaller.
    let src: Arc<dyn Volume> = volume_with_file("src", "/f.bin", 1000, Some(1_600_000_000));
    let dst: Arc<dyn Volume> = volume_with_file("dst", "/f.bin", 100, Some(1_700_000_000));

    let resolved = reduce_volume_conditional_resolution(
        &state(),
        ConflictResolution::OverwriteSmaller,
        &src,
        app_path!("/f.bin"),
        &dst,
        app_path!("/f.bin"),
        Some(1000),
        Some(100),
    )
    .await
    .expect("the stats answer");

    assert_eq!(resolved, ConflictResolution::Overwrite);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_older_ignores_size() {
    // Older AND larger dst: still overwrite under OverwriteOlder.
    let src: Arc<dyn Volume> = volume_with_file("src", "/f.bin", 100, Some(1_700_000_000));
    let dst: Arc<dyn Volume> = volume_with_file("dst", "/f.bin", 9999, Some(1_600_000_000));

    let resolved = reduce_volume_conditional_resolution(
        &state(),
        ConflictResolution::OverwriteOlder,
        &src,
        app_path!("/f.bin"),
        &dst,
        app_path!("/f.bin"),
        None,
        None,
    )
    .await
    .expect("the stats answer");

    assert_eq!(resolved, ConflictResolution::Overwrite);
}

/// A conditional the person approved is never quietly dropped (#1694): a stat
/// of either side that fails while deciding it fails the item, reported and
/// named, instead of reading as "date unknown" and skipping with no word. The
/// generated-sequences harness found it as a session blip on the source's stat
/// during a move under `OverwriteOlder`; here the source's stat stays refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conditional_whose_source_stat_fails_fails_the_item_instead_of_skipping() {
    let engine = crate::testing::TestOperations::new();
    let source = volume_with_file("src", "/f.bin", 100, Some(1_700_000_000));
    source.set_stat_failing(Path::new("/f.bin"));
    let source_dyn: Arc<dyn Volume> = source.clone();
    let dest = volume_with_file("dst", "/f.bin", 100, Some(1_600_000_000));
    let dest_dyn: Arc<dyn Volume> = dest.clone();
    let state = Arc::new(engine.new_operation_state(std::time::Duration::from_millis(0)));
    let apply_to_all = std::sync::Mutex::new(ApplyToAll::default());

    for policy in [ConflictResolution::OverwriteOlder, ConflictResolution::OverwriteSmaller] {
        let config = VolumeCopyConfig {
            conflict_resolution: policy,
            ..VolumeCopyConfig::default()
        };
        let result = resolve_volume_conflict(
            &source_dyn,
            app_path!("/f.bin"),
            &dest_dyn,
            app_path!("/f.bin"),
            &config,
            &crate::event_sinks::CollectorEventSink::new(),
            "op-conditional-stat-fails",
            &state,
            &apply_to_all,
            // No size hints, so `OverwriteSmaller` has to ask too.
            None,
            None,
            Some(false),
            None,
        )
        .await;
        let err = result.expect_err("a failed stat fails the item, never skips it");
        assert_eq!(err.role, PathRole::Source, "{policy:?}: {err:?}");
        assert!(
            matches!(err.error, VolumeError::IoError { .. }),
            "{policy:?}: the stat's own error, got {err:?}"
        );
    }
}

/// The destination's side of the same rule (#1694): its stat refused while a
/// conditional is decided fails the item on the destination, under both
/// conditionals.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conditional_whose_destination_stat_fails_fails_on_the_destination() {
    use super::super::faulty_volume::{FaultyOp, FaultyVolume};
    let src: Arc<dyn Volume> = volume_with_file("src", "/f.bin", 1000, Some(1_700_000_000));
    for policy in [ConflictResolution::OverwriteOlder, ConflictResolution::OverwriteSmaller] {
        let faulty = FaultyVolume::wrapping(volume_with_file("dst", "/f.bin", 100, Some(1_600_000_000)))
            .failing_call(
                FaultyOp::GetMetadata,
                1,
                VolumeError::PermissionDenied {
                    path: "/f.bin".into(),
                    raw_os_error: None,
                },
            )
            .arc();
        let dst: Arc<dyn Volume> = faulty.clone();

        let result = reduce_volume_conditional_resolution(
            &state(),
            policy,
            &src,
            app_path!("/f.bin"),
            &dst,
            app_path!("/f.bin"),
            Some(1000),
            None,
        )
        .await;

        assert!(faulty.fault_fired(FaultyOp::GetMetadata), "{policy:?}");
        let err = result.expect_err("a failed stat fails the item, never skips it");
        assert_eq!(err.role, PathRole::Destination, "{policy:?}: {err:?}");
        assert!(
            matches!(err.error, VolumeError::PermissionDenied { .. }),
            "{policy:?}: {err:?}"
        );
    }
}
