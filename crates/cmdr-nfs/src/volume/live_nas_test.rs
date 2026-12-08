//! The manual pass against a real NAS over the LAN: connect, list, stream an
//! existing file at several window depths, and write, rename, and delete inside
//! one scratch folder of its own. Every cell is `#[ignore]`d and needs
//! `NFS_LIVE_HOST` and `NFS_LIVE_EXPORT`; nothing in CI sets them. What it
//! measured, and how to run it: `crates/cmdr-nfs/DETAILS.md` § "Live NAS pass".
//!
//! ❗ It READS only the export's root and what the env vars name, and writes
//! only under `NFS_LIVE_SCRATCH` (default `cmdr-nfs-test-<unix secs>`), a
//! folder it creates fresh at the export's root and removes at the end.
#![allow(
    clippy::print_stderr,
    reason = "a manual measurement pass: the numbers on stderr are its output"
)]

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic};
use std::time::Instant;

use cmdr_fs::volume::{ChannelReadStream, StreamLength, Volume, VolumeReadStream, WriteMode};

use super::NfsVolume;
use super::testing::{app_path, clean_deep, connect};
use crate::params::{NfsConnectionParams, NfsIdentity, NfsServer};

const IGNORE: &str = "needs a real NAS: NFS_LIVE_HOST, NFS_LIVE_EXPORT (DETAILS.md § \"Live NAS pass\")";

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

fn required(name: &str) -> String {
    env(name).unwrap_or_else(|| panic!("{IGNORE}: {name} is unset"))
}

/// The uid and gid to act as: `NFS_LIVE_UID` / `NFS_LIVE_GID`, else 1000/100
/// (the first user on a QNAP, group `everyone`).
fn identity() -> NfsIdentity {
    let num = |name: &str, default: u32| env(name).and_then(|value| value.parse().ok()).unwrap_or(default);
    NfsIdentity::new(num("NFS_LIVE_UID", 1000), num("NFS_LIVE_GID", 100))
}

async fn connect_live() -> NfsVolume {
    let server = NfsServer::new(&required("NFS_LIVE_HOST"), None);
    let started = Instant::now();
    let volume = connect(NfsConnectionParams::new(
        server,
        &required("NFS_LIVE_EXPORT"),
        identity(),
    ))
    .await
    .unwrap_or_else(|err| panic!("the NAS must accept the dial: {err:?}"));
    eprintln!("live-nas: connected in {} ms", started.elapsed().as_millis());
    volume
}

fn under(dir: &AppPath, name: &str) -> AppPathBuf {
    dir.join(AppName::from_app_spelling(name).expect("a plain name"))
        .expect("joins")
}

/// Drains `stream`, answering its byte count and an FNV-1a digest of every byte.
async fn drain(mut stream: Box<dyn VolumeReadStream>) -> (u64, u64) {
    let mut digest: u64 = 0xcbf2_9ce4_8422_2325;
    let mut total = 0u64;
    while let Some(chunk) = stream.next_chunk().await {
        let chunk = chunk.expect("the stream reads to its end");
        for &byte in &chunk {
            digest = (digest ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
        }
        total += chunk.len() as u64;
    }
    (total, digest)
}

fn mb_per_s(bytes: u64, secs: f64) -> f64 {
    bytes as f64 / 1_000_000.0 / secs
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a real NAS: NFS_LIVE_HOST, NFS_LIVE_EXPORT (DETAILS.md § \"Live NAS pass\")"]
async fn live_nas_lists_the_root_and_a_big_folder() {
    let volume = connect_live().await;
    let mut folders = vec!["/".to_string()];
    folders.extend(env("NFS_LIVE_BIG_DIR"));
    for folder in folders {
        let started = Instant::now();
        let entries = volume
            .list_directory(&app_path(&volume, &folder), None)
            .await
            .unwrap_or_else(|err| panic!("{folder} must list: {err:?}"));
        let ms = started.elapsed().as_millis();
        eprintln!("live-nas: listed {} entries in {ms} ms", entries.len());
        if env("NFS_LIVE_PRINT_NAMES").is_some() {
            let mut names: Vec<String> = entries.iter().map(|entry| entry.name.wire().into_owned()).collect();
            names.sort_unstable();
            eprintln!("live-nas: {names:?}");
        }
        assert!(!entries.is_empty(), "a NAS folder the pass names has entries");
    }
}

/// `NFS_LIVE_READ` (export-relative) streamed whole at each depth in
/// `NFS_LIVE_DEPTHS` (default `4,8,16,32`), `NFS_LIVE_ROUNDS` rounds (default
/// 3) after one warm-up read, so the NAS's cache serves every timed round and
/// the window, not the disks, is what varies.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a real NAS: NFS_LIVE_HOST, NFS_LIVE_EXPORT (DETAILS.md § \"Live NAS pass\")"]
async fn live_nas_streams_a_file_at_each_depth() {
    let volume = connect_live().await;
    let path = app_path(&volume, &required("NFS_LIVE_READ"));
    let depths: Vec<usize> = env("NFS_LIVE_DEPTHS")
        .unwrap_or_else(|| "4,8,16,32".to_string())
        .split(',')
        .map(|depth| depth.trim().parse().expect("a depth is a number"))
        .collect();
    let rounds: usize = env("NFS_LIVE_ROUNDS").and_then(|r| r.parse().ok()).unwrap_or(3);

    let warm = volume
        .open_read_stream_at_depth(&path, 8)
        .await
        .expect("the file opens");
    let (len, digest) = drain(Box::new(warm)).await;
    eprintln!("live-nas: warm-up read {len} B");
    for round in 1..=rounds {
        for &depth in &depths {
            let started = Instant::now();
            let stream = volume
                .open_read_stream_at_depth(&path, depth)
                .await
                .expect("the file opens");
            let (read, seen) = drain(Box::new(stream)).await;
            let secs = started.elapsed().as_secs_f64();
            assert_eq!((read, seen), (len, digest), "every read sees the same bytes");
            eprintln!(
                "live-nas: round {round} depth {depth:>2}: {:.1} MB/s ({secs:.2} s)",
                mb_per_s(read, secs)
            );
        }
    }
}

/// A `size`-byte stream of a counting pattern, produced on its own task.
fn pattern_stream(size: u64) -> ChannelReadStream {
    let (chunk_tx, chunk_rx) = tokio::sync::mpsc::channel(4);
    let (cancel_tx, _cancel_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let chunk = 1024 * 1024;
        let mut sent = 0u64;
        while sent < size {
            let len = chunk.min((size - sent) as usize);
            let bytes: Vec<u8> = (0..len).map(|i| ((sent as usize + i) % 251) as u8).collect();
            if chunk_tx.send(Ok(bytes)).await.is_err() {
                return;
            }
            sent += len as u64;
        }
    });
    ChannelReadStream::new(chunk_rx, cancel_tx, StreamLength::Known(size))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a real NAS: NFS_LIVE_HOST, NFS_LIVE_EXPORT (DETAILS.md § \"Live NAS pass\")"]
async fn live_nas_writes_renames_and_deletes_in_its_own_scratch_folder() {
    let volume = connect_live().await;
    let name = env("NFS_LIVE_SCRATCH").unwrap_or_else(|| {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        format!("cmdr-nfs-test-{secs}")
    });
    let dir = app_path(&volume, &format!("/{name}"));
    // `create_directory` refuses an existing folder, so this never adopts one
    // that holds anything of the user's.
    volume.create_directory(&dir).await.expect("a fresh scratch folder");

    let size: u64 = env("NFS_LIVE_WRITE_MIB").and_then(|m| m.parse().ok()).unwrap_or(256u64) * 1024 * 1024;
    let file = under(&dir, "written.bin");
    let started = Instant::now();
    let written = volume
        .write_from_stream(
            &file,
            WriteMode::CreateNew,
            StreamLength::Known(size),
            Box::new(pattern_stream(size)),
            &|_| std::ops::ControlFlow::Continue(()),
        )
        .await
        .expect("the write lands");
    let secs = started.elapsed().as_secs_f64();
    assert_eq!(written.bytes, size);
    eprintln!(
        "live-nas: wrote {size} B at {:.1} MB/s ({secs:.2} s)",
        mb_per_s(size, secs)
    );

    let (read, digest) = drain(volume.open_read_stream(&file).await.expect("opens")).await;
    let (want_len, want_digest) = drain(Box::new(pattern_stream(size))).await;
    assert_eq!(
        (read, digest),
        (want_len, want_digest),
        "the NAS holds what was written"
    );

    let renamed = under(&dir, "renamed.bin");
    volume.rename(&file, &renamed, false).await.expect("the rename lands");
    let names: Vec<String> = volume
        .list_directory(&dir, None)
        .await
        .expect("lists")
        .into_iter()
        .map(|entry| entry.name.wire().into_owned())
        .collect();
    assert_eq!(names, vec!["renamed.bin".to_string()]);
    volume.delete(&renamed).await.expect("the delete lands");
    volume.delete(&dir).await.expect("the empty scratch folder goes");
    assert!(
        volume.list_directory(&dir, None).await.is_err(),
        "nothing is left behind"
    );
    // Belt and braces for a run that panicked above on an earlier attempt.
    clean_deep(&volume, &dir).await;
}

/// Lists the export's root every 2 s for `NFS_LIVE_OUTAGE_SECS` (default 120),
/// printing each answer, while someone stops and starts the NAS's NFS service:
/// the direct client's outage and recovery, observed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a real NAS: NFS_LIVE_HOST, NFS_LIVE_EXPORT (DETAILS.md § \"Live NAS pass\")"]
async fn live_nas_rides_out_a_service_restart() {
    let volume = connect_live().await;
    let secs: u64 = env("NFS_LIVE_OUTAGE_SECS").and_then(|s| s.parse().ok()).unwrap_or(120);
    let root = app_path(&volume, "/");
    let started = Instant::now();
    while started.elapsed().as_secs() < secs {
        let call = Instant::now();
        let answer = tokio::time::timeout(std::time::Duration::from_secs(30), volume.list_directory(&root, None)).await;
        let took = call.elapsed().as_millis();
        let at = started.elapsed().as_secs();
        match answer {
            Ok(Ok(entries)) => eprintln!(
                "live-nas: t={at}s listed {} in {took} ms, state {:?}",
                entries.len(),
                volume.connection_state()
            ),
            Ok(Err(err)) => eprintln!(
                "live-nas: t={at}s refused in {took} ms: {err:?}, state {:?}",
                volume.connection_state()
            ),
            Err(_) => eprintln!(
                "live-nas: t={at}s no answer in 30 s, state {:?}",
                volume.connection_state()
            ),
        }
        // allowed-test-sleep: the 2 s cadence IS the probe: it samples a real server's outage over wall time
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
    assert!(
        volume.list_directory(&root, None).await.is_ok(),
        "the volume answers again once the service is back"
    );
}
