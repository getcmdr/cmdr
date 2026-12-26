use std::process::{Child, Command, Stdio};
use std::time::Duration;

use windows_sys::Win32::System::RestartManager::{
    RmConsole, RmCritical, RmExplorer, RmMainWindow, RmService, RmUnknownApp,
};

use super::*;
use crate::test_support::AppTestDir;
use crate::volume_lifecycle::eject::deadlines::HOLDER_BUDGET;
use crate::volume_lifecycle::eject::holders::{HolderScan, scan};

/// A second process with a file open, ended on drop so a red assertion leaves none behind.
struct Holder(Child);

impl Holder {
    /// `ping` runs for a minute with `held.txt` as its standard input, so the open file is that
    /// process's alone.
    fn holding_a_file_in(dir: &AppTestDir) -> Self {
        let held = dir.native().join("held.txt");
        std::fs::write(&held, b"held").expect("write the held file");
        let open = std::fs::File::open(&held).expect("open the held file");
        let child = Command::new("ping")
            .args(["-n", "60", "127.0.0.1"])
            .stdin(Stdio::from(open))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start the holder");
        Self(child)
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        // Cleanup: a holder that already ended has nothing left to stop.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The app root of the volume `dir` sits on (`D:/`).
fn volume_root_of(dir: &AppTestDir) -> String {
    crate::volumes::resolve_path_volume_fast(&dir.app_path().wire(), crate::network::smb_share_label::mounted)
        .expect("the scratch folder is on a listed drive")
        .path
}

/// The real USB stick check of 2026-12-09: a file open in another program refused the eject, and
/// nobody was named. The whole scan, through the handle table and the Restart Manager, inside the budget
/// a person waits.
#[tokio::test]
#[expect(
    clippy::print_stdout,
    reason = "the lane's report keeps it: the scan's time on a real machine"
)]
async fn a_file_open_in_another_program_names_that_program() {
    let dir = AppTestDir::new("windows-holder");
    let holder = Holder::holding_a_file_in(&dir);
    let root = volume_root_of(&dir);

    let device = volume_device(&root).expect("the drive has a volume device");
    let started = Instant::now();
    let walk = open_files::holders_of(&device, &[], Duration::from_secs(5));
    println!("the walk of {root} took {:?}: {walk:?}", started.elapsed());

    let started = Instant::now();
    let scanned = scan(vec![root.clone().into()], HOLDER_BUDGET).await;
    println!("the scan of {root} took {:?}: {scanned}", started.elapsed());

    let ours = scanned.named().iter().find(|named| named.pid == holder.0.id());
    let Some(named) = ours else {
        panic!("the program holding the file isn't named: {scanned:?}, walk {walk:?}");
    };
    assert!(!named.name.is_empty(), "got {named:?}");
    assert!(
        !matches!(named.kind, HolderKind::Cmdr | HolderKind::System),
        "it's neither Cmdr nor Windows, so ❌ not 'wait a minute': {named:?}"
    );
}

#[test]
#[expect(
    clippy::print_stdout,
    reason = "the lane's report keeps it: the name and type Windows gives"
)]
fn the_restart_manager_describes_a_process_by_its_pid_alone() {
    let dir = AppTestDir::new("windows-holder-rm");
    let holder = Holder::holding_a_file_in(&dir);

    let described = restart_manager::describe(&[holder.0.id()]).expect("the Restart Manager answers");

    println!("the Restart Manager says {described:?}");
    assert!(
        described.iter().any(|(pid, _)| *pid == holder.0.id()),
        "got {described:?}"
    );
}

#[tokio::test]
async fn a_drive_that_isnt_there_names_nobody_and_never_reads_as_free() {
    let scanned = scan(vec!["B:/cmdr-test-never-mounted/".into()], Duration::from_secs(5)).await;
    assert_eq!(scanned, HolderScan::not_scanned());
}

#[test]
fn a_file_cmdr_itself_left_open_reads_as_cmdrs() {
    let mut kinds = Vec::new();
    name_the_kinds(
        &[std::process::id()],
        &Surroundings::new(None),
        Instant::now(),
        &mut |pid, what| kinds.push((pid, what.kind)),
    );
    assert_eq!(kinds, [(std::process::id(), HolderKind::Cmdr)]);
}

/// A portable app on a stick, which keeps the drive with no file handle of its own.
#[test]
fn a_program_running_from_the_drive_holds_it() {
    let dir = AppTestDir::new("windows-holder-runs");
    let program = dir.native().join("cmdr-test-portable.exe");
    let ping = std::path::PathBuf::from(std::env::var_os("SystemRoot").expect("Windows sets SystemRoot"))
        .join(r"System32\ping.exe");
    std::fs::copy(ping, &program).expect("copy a program onto the drive");
    let holder = Holder(
        Command::new(&program)
            .args(["-n", "60", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start the program"),
    );
    let device = volume_device(&volume_root_of(&dir)).expect("the drive has a volume device");

    let walk = open_files::holders_of(&device, &[holder.0.id()], Duration::from_secs(5)).expect("the walk runs");

    assert!(walk.pids.contains(&holder.0.id()), "got {walk:?}");
}

#[test]
fn the_type_of_a_program_picks_whether_someone_can_close_it() {
    let words = |app_type, name| {
        let what = restart_manager::classify(app_type, name, false);
        (what.kind, what.name)
    };
    let named = |name: &str| Some(name.to_owned());
    assert_eq!(words(RmMainWindow, "Notepad"), (HolderKind::App, named("Notepad")));
    assert_eq!(
        words(RmExplorer, "Windows Explorer"),
        (HolderKind::Unclassified, None),
        "Explorer lets go when Windows asks, so ❌ never above the real holder"
    );
    assert_eq!(
        words(RmConsole, "Windows PowerShell"),
        (HolderKind::Tool, named("Windows PowerShell"))
    );
    assert_eq!(
        words(RmConsole, " "),
        (HolderKind::Tool, None),
        "a blank name keeps the executable's"
    );
    assert_eq!(
        words(RmService, "Windows Search"),
        (HolderKind::Unclassified, None),
        "one process can host several services, and nothing says which has the file open"
    );
    assert_eq!(
        words(RmUnknownApp, "Some helper"),
        (HolderKind::Unclassified, None),
        "the sentence says 'a process called', so it's the process's own name"
    );
}

/// `RmCritical` also covers a program the person's account may not shut down, like an editor run as
/// administrator. Waiting never frees that one, so it's ❌ never worded as Windows.
#[test]
fn only_a_process_windows_calls_critical_reads_as_windows() {
    let critical = restart_manager::classify(RmCritical, "csrss.exe", true);
    assert_eq!((critical.kind, critical.name), (HolderKind::System, None));

    let elevated = restart_manager::classify(RmCritical, "Windows PowerShell", false);
    assert_eq!((elevated.kind, elevated.name), (HolderKind::Unclassified, None));
}
