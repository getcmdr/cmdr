//! Cmdr's SMB client against macOS's, on the same share, for the jobs people do
//! on a NAS: list a huge folder, walk many small folders, copy one big file and
//! many small ones both ways, copy within the share, and delete a folder tree.
//! The numbers it produced, and how to read them: `docs/notes/smb-vs-macos-bench-2026-12-03.md`.
//!
//! **Cmdr's side is the real path**: a `connect_smb_volume` volume (what the app
//! mounts when it talks to a share itself) driven through the engine's own
//! drivers (`BenchEngine::copy_volumes`, the cross-volume copy every F5 runs, and
//! `BenchEngine::delete_volume`, the walker every non-local delete runs), the
//! pane's `list_directory_for_pane`, and the copy preview's
//! `scan_for_copy_batch`. Its host answers the app's default SMB concurrency (10).
//!
//! **macOS's side is the `smbfs` mount, cold**: a fresh `mount_smbfs` before
//! every measured run and an unmount after it, so no page, attribute, or
//! directory cache survives from one run to the next. Listings use
//! `getattrlistbulk`, what Finder lists with (`readdir` plus an `lstat` per entry,
//! what `ls -l` does, pays a round trip per entry when `/etc/nsmb.conf` turns the
//! directory cache off); copies use `/bin/cp` (`copyfile`,
//! what Finder's copies sit on); the delete uses `rm -rf`.
//!
//! Each scenario runs one discarded warm-up pair, then `CMDR_BENCH_REPS` pairs
//! (default 5), the two sides alternating which goes first. Setup and cleanup
//! (fixtures, destination folders, the copies a run made) happen on the server's
//! own shell, outside the timer.
//!
//! ```text
//! # Docker (the guest fixture from apps/desktop/test/smb-servers/start.sh), all defaults:
//! cargo run --release -p cmdr-operations --example smb_vs_macos_bench
//! # A NAS, signed in, its shell over SSH:
//! CMDR_BENCH_HOST=nas.local CMDR_BENCH_SHARE=share CMDR_BENCH_USER=test_user_1 \
//!   CMDR_BENCH_PASSWORD_COMMAND='security find-internet-password -s nas.local -w' \
//!   CMDR_BENCH_SERVER_SHELL='ssh nas' CMDR_BENCH_SERVER_SHARE_PATH=/share/share \
//!   cargo run --release -p cmdr-operations --example smb_vs_macos_bench
//! ```
//!
//! Other knobs: `CMDR_BENCH_PORT` (445 unless Docker), `CMDR_BENCH_SCENARIOS`
//! (comma-separated names, default all), `CMDR_BENCH_LOCAL_DIR` (the local
//! scratch folder, default under `/private/tmp`). The macOS mount signs in with
//! `mount_smbfs -N`, so a signed-in share needs its password in the Keychain.
//!
//! Everything it writes on the share lives in `_tmp-cmdr-bench-1088/` at the
//! share's root, which it removes at the end (`CMDR_BENCH_KEEP_FIXTURES=1` keeps it
//! for another run).

#![allow(
    clippy::disallowed_methods,
    reason = "a macOS-only native harness timing wall-clock runs; it never builds for the browser, where `std`'s clock panics"
)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::host::settings::{BackendName, BackendSettings};
use cmdr_fs::volume::{Volume, smb_volume_id};
use cmdr_operations::testing::app_paths_of;
use cmdr_operations::testing::bench::BenchEngine;
use cmdr_smb::volume::{MountAnchor, SmbConnectionParams, connect_smb_volume};

const ROOT: &str = "_tmp-cmdr-bench-1088";
const HUGE_FILES: usize = 10_000;
const SMALL_FILES: usize = 1_000;
const SMALL_BYTES: usize = 32 * 1024;
const BIG_BYTES: usize = 1024 * 1024 * 1024;
/// The walked tree: 10 folders of 50 folders of 10 files.
const TREE: (usize, usize, usize) = (10, 50, 10);
/// The deleted tree: 10 folders of 10 folders of 10 files.
const DEL_TREE: (usize, usize, usize) = (10, 10, 10);

const SCENARIOS: &[&str] = &[
    "list-huge-folder",
    "walk-small-folders",
    "download-big",
    "upload-big",
    "download-small",
    "upload-small",
    "server-copy-big",
    "server-copy-small",
    "delete-tree",
];

/// The app's default `network.smbConcurrency`, which the detached host's
/// cautious 4 would understate.
struct AppDefaults;

impl BackendSettings for AppDefaults {
    fn max_concurrent_operations(&self, _backend: BackendName) -> usize {
        10
    }
}

struct Target {
    host: String,
    port: u16,
    share: String,
    user: Option<String>,
    password: Option<String>,
    /// The command a server-side shell line is appended to, as one argument.
    server_shell: Vec<String>,
    /// Where the share's root is on the server's own filesystem.
    server_share_path: String,
    mount_point: PathBuf,
    local: PathBuf,
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn say(line: &str) {
    std::io::Write::write_all(&mut std::io::stdout(), format!("{line}\n").as_bytes()).expect("stdout");
}

fn run(command: &mut Command) -> String {
    let output = command.output().expect("a command that runs");
    assert!(
        output.status.success(),
        "{command:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

impl Target {
    fn from_env() -> Self {
        let host = env("CMDR_BENCH_HOST").unwrap_or_else(|| "127.0.0.1".into());
        let docker = host == "127.0.0.1";
        let password = env("CMDR_BENCH_PASSWORD_COMMAND").map(|cmd| {
            run(Command::new("sh").arg("-c").arg(cmd))
                .trim_end_matches('\n')
                .to_owned()
        });
        let shell = env("CMDR_BENCH_SERVER_SHELL")
            .unwrap_or_else(|| "docker exec smb-consumer-smb-consumer-guest-1 sh -c".into());
        let local = PathBuf::from(env("CMDR_BENCH_LOCAL_DIR").unwrap_or_else(|| "/private/tmp/cmdr-bench-1088".into()));
        Self {
            port: env("CMDR_BENCH_PORT")
                .map(|p| p.parse().expect("a port"))
                .unwrap_or(if docker { 11480 } else { 445 }),
            share: env("CMDR_BENCH_SHARE").unwrap_or_else(|| "public".into()),
            user: env("CMDR_BENCH_USER"),
            password,
            server_shell: shell.split_whitespace().map(str::to_owned).collect(),
            server_share_path: env("CMDR_BENCH_SERVER_SHARE_PATH").unwrap_or_else(|| "/shares/public".into()),
            mount_point: local.join("mnt"),
            local,
            host,
        }
    }

    /// Runs `line` in the scratch root on the server's own filesystem.
    fn server(&self, line: &str) -> String {
        let full = format!("cd {}/{ROOT} && {line}", self.server_share_path);
        run(Command::new(&self.server_shell[0])
            .args(&self.server_shell[1..])
            .arg(full))
    }

    async fn connect(&self) -> Arc<dyn Volume> {
        let params = SmbConnectionParams::new(
            &self.host,
            &self.share,
            self.port,
            self.user.as_deref(),
            self.password.as_deref(),
        );
        let id = smb_volume_id(&self.host, self.port, &self.share).into_unswept();
        let host = VolumeHost::builder().settings(Arc::new(AppDefaults)).build();
        let volume = connect_smb_volume(
            &self.share,
            MountAnchor::at_share_root("/Volumes/cmdr-bench-1088"),
            &id,
            params,
            host,
        )
        .await
        .expect("connect");
        Arc::new(volume)
    }

    fn volume_id(&self) -> String {
        smb_volume_id(&self.host, self.port, &self.share).into_unswept()
    }

    fn mount(&self) {
        std::fs::create_dir_all(&self.mount_point).expect("mount point");
        let who = match &self.user {
            Some(user) => user.clone(),
            None => "guest:".into(),
        };
        let url = format!("//{who}@{}:{}/{}", self.host, self.port, self.share);
        run(Command::new("mount_smbfs")
            .args(["-N", "-o", "nobrowse"])
            .arg(url)
            .arg(&self.mount_point));
        // The folder a person would have navigated to, untimed.
        std::fs::metadata(self.mount_point.join(ROOT)).expect("the scratch root through the mount");
    }

    fn unmount(&self) {
        let ok = Command::new("umount")
            .arg(&self.mount_point)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            run(Command::new("diskutil")
                .args(["unmount", "force"])
                .arg(&self.mount_point));
        }
    }

    fn on_mount(&self, rel: &str) -> PathBuf {
        self.mount_point.join(ROOT).join(rel)
    }
}

fn tree_script(dir: &str, (a, b, c): (usize, usize, usize)) -> String {
    format!(
        "mkdir -p {dir} && cd {dir} && for i in $(seq 1 {a}); do for j in $(seq 1 {b}); do \
         mkdir -p d$i/e$j; for k in $(seq 1 {c}); do printf x > d$i/e$j/f$k.txt; done; done; done"
    )
}

fn make_fixtures(target: &Target) {
    let ready = Command::new(&target.server_shell[0])
        .args(&target.server_shell[1..])
        .arg(format!("test -f {}/{ROOT}/fx/.ready", target.server_share_path))
        .status()
        .is_ok_and(|s| s.success());
    if !ready {
        say("making the server fixtures");
        run(Command::new(&target.server_shell[0])
            .args(&target.server_shell[1..])
            .arg(format!("mkdir -p {}/{ROOT}", target.server_share_path)));
        target.server(&format!(
            "rm -rf fx work && mkdir -p fx/huge fx/small work && \
             (cd fx/huge && i=0; while [ $i -lt {HUGE_FILES} ]; do : > f$i.txt; i=$((i+1)); done) && \
             (cd fx/small && i=0; while [ $i -lt {SMALL_FILES} ]; do head -c {SMALL_BYTES} /dev/urandom > s$i.bin; i=$((i+1)); done) && \
             head -c {BIG_BYTES} /dev/urandom > fx/big.bin && \
             ({}) && ({}) && touch fx/.ready",
            tree_script("fx/tree", TREE),
            tree_script("fx/deltree", DEL_TREE),
        ));
    }
    target.server("rm -rf work && mkdir work");

    let src = target.local.join("src");
    if !src.join(".ready").exists() {
        say("making the local fixtures");
        let _ = cmdr_fs::dir_read::remove_dir_all(&src);
        std::fs::create_dir_all(src.join("small")).expect("local small");
        let random = |bytes: usize| -> Vec<u8> {
            let mut buf = vec![0u8; bytes];
            let mut file = std::fs::File::open("/dev/urandom").expect("urandom");
            std::io::Read::read_exact(&mut file, &mut buf).expect("random bytes");
            buf
        };
        std::fs::write(src.join("big.bin"), random(BIG_BYTES)).expect("local big");
        for i in 0..SMALL_FILES {
            std::fs::write(src.join("small").join(format!("s{i}.bin")), random(SMALL_BYTES)).expect("local small");
        }
        std::fs::write(src.join(".ready"), b"").expect("marker");
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Cmdr,
    MacOs,
}

impl Side {
    fn name(self) -> &'static str {
        match self {
            Side::Cmdr => "cmdr",
            Side::MacOs => "macos",
        }
    }
}

/// `(files, dirs)` under `dir`, through the mount: `readdir` plus `lstat`.
fn walk(dir: &Path) -> (usize, usize) {
    let mut counts = (0, 0);
    for entry in cmdr_fs::dir_read::read_dir(dir).expect("readdir") {
        let entry = entry.expect("entry");
        let meta = std::fs::symlink_metadata(entry.path()).expect("lstat");
        if meta.is_dir() {
            let (files, dirs) = walk(&entry.path());
            counts.0 += files;
            counts.1 += dirs + 1;
        } else {
            counts.0 += 1;
        }
    }
    counts
}

/// What Finder lists a folder with: `getattrlistbulk`, which `smbfs` answers from
/// the folder's enumeration (name, type, date, and size per record) with no
/// per-entry round trip. `(files, dirs)` under `dir`, recursing into folders.
fn walk_bulk(dir: &Path) -> (usize, usize) {
    use cmdr_fs::attr_buf::{self, Attr, Request, VDIR};
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    const ASK: Request = Request::new(&[
        Attr::Error,
        Attr::Name,
        Attr::ObjType,
        Attr::ModTime,
        Attr::FileDataLength,
    ]);
    let folder = std::fs::File::open(dir).expect("open folder");
    let mut buf = vec![0u64; 32 * 1024];
    let mut counts = (0, 0);
    let mut subdirs = Vec::new();
    loop {
        let mut attrlist = ASK.attrlist();
        // SAFETY: `folder` is an open directory fd for the call; `attrlist` is ours;
        // `buf` is writable for exactly the byte length passed.
        let count = unsafe {
            libc::getattrlistbulk(
                folder.as_raw_fd(),
                (&raw mut attrlist).cast(),
                buf.as_mut_ptr().cast(),
                buf.len() * 8,
                u64::from(libc::FSOPT_PACK_INVAL_ATTRS),
            )
        };
        let count = usize::try_from(count).expect("getattrlistbulk");
        if count == 0 {
            break;
        }
        for record in attr_buf::records(attr_buf::words_as_bytes(&buf), count, &ASK) {
            let record = record.expect("a record");
            if record.obj_type == Some(VDIR) {
                counts.1 += 1;
                subdirs.push(dir.join(std::ffi::OsStr::from_bytes(record.name.expect("a name"))));
            } else {
                counts.0 += 1;
            }
        }
    }
    for sub in subdirs {
        let (files, dirs) = walk_bulk(&sub);
        counts.0 += files;
        counts.1 += dirs;
    }
    counts
}

fn files_under(dir: &Path) -> usize {
    walk(dir).0
}

fn rel(path: &str) -> PathBuf {
    Path::new(ROOT).join(path)
}

/// One timed run of `scenario` on `side`; setup and checks stay outside the timer.
/// Returns Cmdr's volume too, for the caller to unmount outside the runtime
/// (`on_unmount` is sync and blocks).
async fn measure(
    target: &Target,
    engine: &BenchEngine,
    scenario: &str,
    side: Side,
    tag: &str,
) -> (Duration, Option<Arc<dyn Volume>>) {
    let local_dest = target.local.join(format!("dl-{tag}"));
    let work = format!("work/{tag}");
    // Untimed setup on the server.
    match scenario {
        "upload-big" | "upload-small" | "server-copy-big" | "server-copy-small" => {
            target.server(&format!("mkdir -p {work}"));
        }
        "delete-tree" => {
            target.server(&format!("mkdir -p work && cp -r fx/deltree {work}"));
        }
        _ => {}
    }
    if scenario.starts_with("download") {
        std::fs::create_dir_all(&local_dest).expect("local destination");
    }
    let src = target.local.join("src");

    let (took, volume) = match side {
        Side::Cmdr => {
            let smb = target.connect().await;
            let local = engine.local_volume(&target.local);
            let start = Instant::now();
            match scenario {
                "list-huge-folder" => {
                    let entries = smb
                        .list_directory_for_pane(
                            &AppPathBuf::from_native_row(&rel("fx/huge")).expect("a share-relative path"),
                            None,
                            None,
                        )
                        .await
                        .expect("list");
                    assert_eq!(entries.len(), HUGE_FILES);
                }
                "walk-small-folders" => {
                    let scan = smb
                        .scan_for_copy_batch(&app_paths_of([rel("fx/tree")]))
                        .await
                        .expect("scan");
                    assert_eq!(scan.aggregate.file_count, TREE.0 * TREE.1 * TREE.2);
                }
                "download-big" => engine
                    .copy_volumes(smb.clone(), &[rel("fx/big.bin")], local, &local_dest)
                    .await
                    .expect("download"),
                "download-small" => engine
                    .copy_volumes(smb.clone(), &[rel("fx/small")], local, &local_dest)
                    .await
                    .expect("download"),
                "upload-big" => engine
                    .copy_volumes(local, &[src.join("big.bin")], smb.clone(), &rel(&work))
                    .await
                    .expect("upload"),
                "upload-small" => engine
                    .copy_volumes(local, &[src.join("small")], smb.clone(), &rel(&work))
                    .await
                    .expect("upload"),
                "server-copy-big" => engine
                    .copy_volumes(smb.clone(), &[rel("fx/big.bin")], smb.clone(), &rel(&work))
                    .await
                    .expect("server copy"),
                "server-copy-small" => engine
                    .copy_volumes(smb.clone(), &[rel("fx/small")], smb.clone(), &rel(&work))
                    .await
                    .expect("server copy"),
                "delete-tree" => engine
                    .delete_volume(smb.clone(), &target.volume_id(), &app_paths_of([rel(&work)]))
                    .await
                    .expect("delete"),
                other => panic!("no scenario {other}"),
            }
            (start.elapsed(), Some(smb))
        }
        Side::MacOs => {
            target.mount();
            let cp = |args: &[&Path]| {
                run(Command::new("/bin/cp").args(args));
            };
            let start = Instant::now();
            match scenario {
                "list-huge-folder" => assert_eq!(walk_bulk(&target.on_mount("fx/huge")).0, HUGE_FILES),
                "walk-small-folders" => assert_eq!(walk_bulk(&target.on_mount("fx/tree")).0, TREE.0 * TREE.1 * TREE.2),
                "download-big" => cp(&[&target.on_mount("fx/big.bin"), &local_dest]),
                "download-small" => cp(&[Path::new("-R"), &target.on_mount("fx/small"), &local_dest]),
                "upload-big" => cp(&[&src.join("big.bin"), &target.on_mount(&work)]),
                "upload-small" => cp(&[Path::new("-R"), &src.join("small"), &target.on_mount(&work)]),
                "server-copy-big" => cp(&[&target.on_mount("fx/big.bin"), &target.on_mount(&work)]),
                "server-copy-small" => cp(&[Path::new("-R"), &target.on_mount("fx/small"), &target.on_mount(&work)]),
                "delete-tree" => {
                    run(Command::new("/bin/rm").arg("-rf").arg(target.on_mount(&work)));
                }
                other => panic!("no scenario {other}"),
            }
            let took = start.elapsed();
            target.unmount();
            (took, None)
        }
    };

    // Untimed checks, then cleanup.
    match scenario {
        "download-big" => {
            let len = std::fs::metadata(local_dest.join("big.bin")).expect("downloaded").len();
            assert_eq!(len, BIG_BYTES as u64);
        }
        "download-small" => assert_eq!(files_under(&local_dest.join("small")), SMALL_FILES),
        "upload-big" | "server-copy-big" => {
            let len: u64 = target
                .server(&format!("wc -c < {work}/big.bin"))
                .trim()
                .parse()
                .expect("a size");
            assert_eq!(len, BIG_BYTES as u64, "{scenario} on {}", side.name());
        }
        "upload-small" | "server-copy-small" => {
            let count: usize = target
                .server(&format!("find {work}/small -type f ! -name '._*' | wc -l"))
                .trim()
                .parse()
                .expect("a count");
            assert_eq!(count, SMALL_FILES, "{scenario} on {}", side.name());
        }
        "delete-tree" => {
            let gone = target.server(&format!("test -e {work} && echo there || echo gone"));
            assert_eq!(gone.trim(), "gone", "delete on {}", side.name());
        }
        _ => {}
    }
    if scenario.starts_with("download") {
        cmdr_fs::dir_read::remove_dir_all(&local_dest).expect("local cleanup");
    }
    target.server("rm -rf work && mkdir work");
    (took, volume)
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn stats(mut runs: Vec<Duration>) -> (Duration, Duration, Duration) {
    runs.sort();
    (runs[runs.len() / 2], runs[0], runs[runs.len() - 1])
}

pub(crate) fn main() {
    let target = Target::from_env();
    let reps: usize = env("CMDR_BENCH_REPS").map(|r| r.parse().expect("a count")).unwrap_or(5);
    let wanted: Vec<String> = env("CMDR_BENCH_SCENARIOS")
        .map(|s| s.split(',').map(str::to_owned).collect())
        .unwrap_or_else(|| SCENARIOS.iter().map(|s| (*s).to_owned()).collect());
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let engine = BenchEngine::new();
    make_fixtures(&target);
    say(&format!(
        "target {}:{} /{} as {}, {reps} reps + 1 warm-up",
        target.host,
        target.port,
        target.share,
        target.user.as_deref().unwrap_or("guest")
    ));

    let mut summary = Vec::new();
    for scenario in &wanted {
        let mut runs = (Vec::new(), Vec::new());
        for rep in 0..=reps {
            let order = if rep % 2 == 0 {
                [Side::Cmdr, Side::MacOs]
            } else {
                [Side::MacOs, Side::Cmdr]
            };
            for side in order {
                let (took, volume) = runtime.block_on(measure(
                    &target,
                    &engine,
                    scenario,
                    side,
                    &format!("{}-{rep}", side.name()),
                ));
                if let Some(volume) = volume {
                    volume.on_unmount();
                }
                say(&format!(
                    "raw,{scenario},{},{},{:.0}",
                    side.name(),
                    if rep == 0 { "warmup".to_owned() } else { rep.to_string() },
                    ms(took)
                ));
                if rep > 0 {
                    match side {
                        Side::Cmdr => runs.0.push(took),
                        Side::MacOs => runs.1.push(took),
                    }
                }
            }
        }
        let (cmdr, macos) = (stats(runs.0), stats(runs.1));
        summary.push(format!(
            "{scenario}: cmdr {:.0} ms ({:.0}–{:.0}), macos {:.0} ms ({:.0}–{:.0}), macos/cmdr {:.2}x",
            ms(cmdr.0),
            ms(cmdr.1),
            ms(cmdr.2),
            ms(macos.0),
            ms(macos.1),
            ms(macos.2),
            macos.0.as_secs_f64() / cmdr.0.as_secs_f64()
        ));
        say(summary.last().expect("just pushed"));
    }
    say("summary (median, min–max):");
    for line in &summary {
        say(line);
    }
    if env("CMDR_BENCH_KEEP_FIXTURES").is_none() {
        run(Command::new(&target.server_shell[0])
            .args(&target.server_shell[1..])
            .arg(format!("rm -rf {}/{ROOT}", target.server_share_path)));
        let _ = cmdr_fs::dir_read::remove_dir_all(target.local.join("src"));
        say("removed the fixtures");
    }
}
