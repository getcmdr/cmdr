//! What a pane's Finder tag sweep costs against a real share, against what it cost through
//! the macOS mount. The numbers it produced: `docs/notes/smb-finder-tags-2026-10-31.md`.
//!
//! ```text
//! CMDR_NAS_PASSWORD=… cargo run --release -p cmdr-smb --example tag_sweep_bench -- \
//!     <host> <share> <user> <scratch dir in the share> <seed N | sweep [mount path] | clean> \
//!     [--inflight N]
//! ```
//!
//! `CMDR_TAG_POOL_SIZE=N` sets how many extra sessions a sweep spreads over (default 4, the app's; 1 is
//! the main session alone, what a sweep cost before `tag_pool.rs`). `--inflight N` reads N chunks at once.
//!
//! `seed` makes the folder and N files, 5% of them tagged. `sweep` runs the same 500-path
//! chunks the backend sweep reads (`TAG_CHUNK` in `cmdr-listing`'s `fact_sweep.rs`). `clean` removes the folder. It touches nothing else.

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{Volume, XattrReadMode};
use cmdr_smb::volume::{MountAnchor, SmbConnectionParams, connect_smb_volume};
use futures_util::StreamExt;
use std::time::{Duration, Instant};

const TAGS: &str = "com.apple.metadata:_kMDItemUserTags";
/// macOS's own plist for `["Red\n6"]`.
const RED: &[u8] =
    b"bplist00\xa1\x01URed\n6\x08\x0a\0\0\0\0\0\0\x01\x01\0\0\0\0\0\0\0\x02\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x10";
/// `TAG_CHUNK` in `cmdr-listing`'s `fact_sweep.rs`.
const SWEEP_CHUNK: usize = 500;
const RUNS: usize = 3;
const MOUNT_ROOT: &str = "/Volumes/tag-sweep-bench";

fn usage() -> ! {
    panic!("usage: <host> <share> <user> <scratch dir> <seed N | sweep [mount path] | clean>");
}

/// A share-relative row path for `text`.
fn row(text: &str) -> AppPathBuf {
    AppPath::from_listed_row(text)
        .expect("a share-relative path")
        .into_owned()
}

/// `name` in the scratch folder, as a share-relative row path.
fn child(scratch: &str, name: &str) -> AppPathBuf {
    row(&format!("{}/{name}", scratch.trim_end_matches('/')))
}

/// Files a second, and the slowest chunk, for one run of the sweep.
fn report(label: &str, files: usize, took: Duration, slowest: Duration) {
    let rate = files as f64 / took.as_secs_f64();
    let note = format!("{label:<36} {rate:>7.0} files/s, {took:>9.2?} for {files}, slowest chunk {slowest:.2?}");
    std::io::Write::write_all(&mut std::io::stdout(), format!("{note}\n").as_bytes()).expect("stdout");
}

#[tokio::main]
async fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // `--inflight N`: sweep chunks read at once. The app's `TAG_READS` budget allows four; the default
    // is one after another, as the 2026-10-31 numbers were taken.
    let mut inflight = 1;
    if let Some(at) = args.iter().position(|arg| arg == "--inflight") {
        inflight = args.get(at + 1).and_then(|n| n.parse().ok()).unwrap_or_else(|| usage());
        args.drain(at..at + 2);
    }
    // `--every K`: every Kth seeded file is tagged (default 20, 5%). `sweep` must be given the same K.
    let mut every = 20;
    if let Some(at) = args.iter().position(|arg| arg == "--every") {
        every = args.get(at + 1).and_then(|n| n.parse().ok()).unwrap_or_else(|| usage());
        args.drain(at..at + 2);
    }
    let [host, share, user, scratch, command, rest @ ..] = args.as_slice() else {
        usage();
    };
    let password = std::env::var("CMDR_NAS_PASSWORD").expect("CMDR_NAS_PASSWORD");
    let params = SmbConnectionParams::new(host, share, 445, Some(user), Some(&password));
    let id = cmdr_fs::volume::smb_volume_id(host, 445, share).into_unswept();
    let anchor = MountAnchor::at_share_root(MOUNT_ROOT);
    let volume = connect_smb_volume(share, anchor, &id, params, VolumeHost::detached())
        .await
        .expect("connect");
    let scratch_row = row(scratch);

    match command.as_str() {
        "seed" => {
            let count: usize = rest.first().unwrap_or_else(|| usage()).parse().expect("a count");
            volume
                .create_directory(&scratch_row)
                .await
                .expect("the scratch folder is new");
            let volume = &volume;
            futures_util::stream::iter(0..count)
                .map(|i| async move {
                    let file = child(scratch, &format!("file-{i:05}.txt"));
                    volume.create_file(&file, b"x").await.expect("create");
                    if i % every == 0 {
                        volume.write_xattr(&file, TAGS, RED).await.expect("tag");
                    }
                })
                .buffer_unordered(16)
                .collect::<Vec<_>>()
                .await;
        }
        "sweep" => {
            let entries = volume.list_directory(&scratch_row, None).await.expect("list");
            let paths: Vec<AppPathBuf> = entries.iter().map(|entry| child(scratch, &entry.name.wire())).collect();
            for run in 0..RUNS {
                for (label, mode) in [
                    ("smb2, Verified", XattrReadMode::Verified),
                    ("smb2, AssumePathsExist", XattrReadMode::AssumePathsExist),
                ] {
                    let started = Instant::now();
                    let mut slowest = Duration::ZERO;
                    let mut tagged = 0;
                    let volume = &volume;
                    let mut results = futures_util::stream::iter(paths.chunks(SWEEP_CHUNK))
                        .map(|chunk| async move {
                            let chunk_started = Instant::now();
                            let answers = volume.read_xattr_many(chunk, TAGS, mode).await;
                            (answers, chunk_started.elapsed())
                        })
                        .buffer_unordered(inflight);
                    while let Some((answers, took)) = results.next().await {
                        slowest = slowest.max(took);
                        tagged += answers.iter().filter(|answer| matches!(answer, Ok(Some(_)))).count();
                        assert!(answers.iter().all(Result::is_ok), "a read failed");
                    }
                    drop(results);
                    assert_eq!(tagged, paths.len().div_ceil(every), "the seed's tagged files read back");
                    report(&format!("run {run}: {label}"), paths.len(), started.elapsed(), slowest);
                }
                // The mount half reads xattrs through the OS, which only the Unixes offer this way.
                #[cfg(unix)]
                if let Some(mount) = rest.first() {
                    let started = Instant::now();
                    let mut slowest = Duration::ZERO;
                    for chunk in paths.chunks(SWEEP_CHUNK) {
                        let chunk_started = Instant::now();
                        for path in chunk {
                            let _ = xattr::get(
                                std::path::Path::new(mount).join(path.to_native_row().expect("a row the OS spells")),
                                TAGS,
                            );
                        }
                        slowest = slowest.max(chunk_started.elapsed());
                    }
                    report(
                        &format!("run {run}: mount, serial getxattr"),
                        paths.len(),
                        started.elapsed(),
                        slowest,
                    );
                }
            }
        }
        "clean" => {
            let entries = volume.list_directory(&scratch_row, None).await.expect("list");
            let volume = &volume;
            futures_util::stream::iter(entries)
                .map(|entry| async move {
                    volume
                        .delete(&child(scratch, &entry.name.wire()))
                        .await
                        .expect("delete")
                })
                .buffer_unordered(16)
                .collect::<Vec<_>>()
                .await;
            volume.delete(&scratch_row).await.expect("the scratch folder is empty");
        }
        _ => usage(),
    }
}
