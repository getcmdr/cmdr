use super::signal_handler;
use std::io::Write as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Set by a child about to fault for real: the handler then restores [`exit_action`] where the app
/// restores the default action.
static EXIT_ON_CRASH: AtomicBool = AtomicBool::new(false);

/// The child's exit code is this plus the signal, clear of libtest's own 101 for SIGSEGV.
const EXIT_CODE_BASE: libc::c_int = 100;

/// What stands in for the default action in a child that asked for it, else `None`. The signal still
/// arrives, and the process ends with an exit code, so macOS's crash reporter never hears of it.
/// Called from the signal handler: an atomic load and plain writes.
pub(super) fn exit_action() -> Option<libc::sigaction> {
    extern "C" fn exit_with(sig: libc::c_int) {
        // SAFETY: `_exit` is async-signal-safe and never returns.
        unsafe { libc::_exit(EXIT_CODE_BASE + sig) }
    }
    EXIT_ON_CRASH.load(Ordering::SeqCst).then(|| {
        // SAFETY: an all-zero `sigaction` is valid: no flags, an empty mask.
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = exit_with as *const () as usize;
        action
    })
}

/// Runs `test_path` alone in a new process of this test binary, with `dir_env` naming `dir`.
fn run_child(test_path: &str, dir_env: &str, dir: &Path) -> std::process::Output {
    std::process::Command::new(std::env::current_exe().expect("current test binary"))
        .args(["--exact", test_path, "--nocapture", "--test-threads=1"])
        .env(dir_env, dir)
        .output()
        .expect("re-launch the test binary")
}

/// A v2 file, the format before the fault record: still read, so a crash just before an
/// update isn't lost to the updated build.
#[test]
fn raw_crash_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("crash-report.raw");

    // Manually write a raw crash file in the expected format
    let mut f = std::fs::File::create(&path).unwrap();
    f.write_all(b"CMCR").unwrap(); // magic
    f.write_all(&2u32.to_le_bytes()).unwrap(); // version
    f.write_all(&11i32.to_le_bytes()).unwrap(); // signal (SIGSEGV)
    let addresses: Vec<u64> = vec![0x1000, 0x2000, 0x3000];
    f.write_all(&(addresses.len() as u32).to_le_bytes()).unwrap(); // frame count
    f.write_all(&0x1_0000_0000u64.to_le_bytes()).unwrap(); // main-image load address
    for addr in &addresses {
        f.write_all(&addr.to_le_bytes()).unwrap();
    }
    // App version (32 bytes, zero-padded)
    let mut version_buf = [0u8; 32];
    let version = b"0.8.2";
    version_buf[..version.len()].copy_from_slice(version);
    f.write_all(&version_buf).unwrap();
    drop(f);

    let crash = signal_handler::read_raw_crash(&path).unwrap();
    assert_eq!(crash.signal, 11);
    assert_eq!(crash.frames, vec![0x1000, 0x2000, 0x3000]);
    // Without this the absolute addresses are meaningless off-machine (ASLR).
    assert_eq!(crash.image_base, 0x1_0000_0000);
    assert_eq!(crash.image_size, 0);
    assert_eq!(crash.fault, None, "a v2 file has no fault record");
    assert_eq!(crash.app_version, "0.8.2");
}

#[test]
fn raw_crash_v3_carries_the_fault_record() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("crash-report.raw");
    std::fs::write(&path, super::platform::sample_raw_crash()).unwrap();

    let crash = signal_handler::read_raw_crash(&path).unwrap();
    assert_eq!(crash.signal, libc::SIGSEGV);
    assert_eq!(crash.image_base, 0x1_0000_0000);
    assert_eq!(crash.image_size, 0x10_0000);
    assert_eq!(
        crash.fault,
        Some(signal_handler::FaultRecord {
            address: 0x10,
            pc: 0x1_0000_0f00,
            si_code: 1,
            on_main_thread: Some(true),
        })
    );
    assert_eq!(crash.frames.len(), 4);
    assert_eq!(crash.app_version, "0.1.0");
}

/// The end-to-end proof that the handler records where a real fault happened: a child process
/// installs the real handler and reads address 0x10 on a background thread.
///
/// The child exits where the app would die of the signal ([`exit_action`]); the test below covers
/// that last step. DETAILS.md § "A test that faults on purpose exits instead of dying".
#[test]
fn a_real_segfault_records_its_address_instruction_and_thread() {
    const TEST_PATH: &str =
        "crash_reporter::signal_handler_tests::a_real_segfault_records_its_address_instruction_and_thread";
    const CHILD_DIR_ENV: &str = "CMDR_TEST_SEGFAULT_CHILD_DIR";

    if let Some(dir) = crate::native_text::env_path(CHILD_DIR_ENV) {
        EXIT_ON_CRASH.store(true, Ordering::SeqCst);
        signal_handler::install(&dir.join("crash-report.raw"));
        std::thread::spawn(|| {
            // SAFETY: none: reading an unmapped address is the crash under test.
            let byte = unsafe { std::ptr::read_volatile(std::ptr::without_provenance::<u8>(0x10)) };
            std::hint::black_box(byte);
        })
        .join()
        .ok();
        unreachable!("the child crashed above");
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let output = run_child(TEST_PATH, CHILD_DIR_ENV, dir.path());
    assert_eq!(
        output.status.code(),
        Some(EXIT_CODE_BASE + libc::SIGSEGV),
        "the handler hands the SIGSEGV on, to the child's exit ({}).\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );

    let crash =
        signal_handler::read_raw_crash(&dir.path().join("crash-report.raw")).expect("the child left its record");
    assert_eq!(crash.signal, libc::SIGSEGV);
    let fault = crash.fault.expect("a v3 record");
    assert_eq!(fault.address, 0x10, "si_addr is the address the read touched");
    assert_eq!(fault.on_main_thread, Some(false), "the fault was on a spawned thread");
    assert_ne!(fault.pc, 0, "the interrupted instruction is recorded");
    #[cfg(target_os = "macos")]
    {
        assert_ne!(crash.image_base, 0);
        assert!(crash.image_size > 0, "the main image's extent is known");
        assert!(
            fault.pc >= crash.image_base && fault.pc - crash.image_base < crash.image_size,
            "the faulting read is in our own code, inside the recorded extent"
        );
    }
}

/// The handler's last step as the app runs it, with no [`exit_action`]: the process dies of the
/// signal, which is what makes macOS file its own report for a real crash.
///
/// SIGTERM, because its default action ends the process without a crash report. The handler treats
/// every signal alike once `recover` has passed on it.
#[test]
fn the_handler_hands_the_signal_on_and_the_process_dies_of_it() {
    const TEST_PATH: &str =
        "crash_reporter::signal_handler_tests::the_handler_hands_the_signal_on_and_the_process_dies_of_it";
    const CHILD_DIR_ENV: &str = "CMDR_TEST_HAND_ON_CHILD_DIR";

    if let Some(dir) = crate::native_text::env_path(CHILD_DIR_ENV) {
        signal_handler::install(&dir.join("crash-report.raw"));
        signal_handler::register(libc::SIGTERM);
        // SAFETY: `raise` takes a valid signal number; ending this process is the point.
        unsafe { libc::raise(libc::SIGTERM) };
        unreachable!("the child died of the signal above");
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let output = run_child(TEST_PATH, CHILD_DIR_ENV, dir.path());
    assert_eq!(
        output.status.signal(),
        Some(libc::SIGTERM),
        "the child dies of the signal itself ({}).\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let crash =
        signal_handler::read_raw_crash(&dir.path().join("crash-report.raw")).expect("the child left its record");
    assert_eq!(crash.signal, libc::SIGTERM, "the handler ran before the process died");
}

#[test]
fn raw_crash_bad_magic_returns_none() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("crash-report.raw");

    let mut f = std::fs::File::create(&path).unwrap();
    f.write_all(b"BAAD").unwrap();
    f.write_all(&[0u8; 52]).unwrap(); // fill to minimum size
    drop(f);

    assert!(signal_handler::read_raw_crash(&path).is_none());
    assert!(!path.exists(), "bad magic file should be deleted");
}

#[test]
fn raw_crash_too_small_returns_none() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("crash-report.raw");

    std::fs::write(&path, b"tiny").unwrap();
    assert!(signal_handler::read_raw_crash(&path).is_none());
    assert!(!path.exists());
}

#[test]
fn raw_crash_truncated_frames_returns_none() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("crash-report.raw");

    let mut f = std::fs::File::create(&path).unwrap();
    f.write_all(b"CMCR").unwrap();
    f.write_all(&2u32.to_le_bytes()).unwrap();
    f.write_all(&11i32.to_le_bytes()).unwrap();
    f.write_all(&100u32.to_le_bytes()).unwrap(); // claims 100 frames
    f.write_all(&0u64.to_le_bytes()).unwrap(); // image base
    f.write_all(&[0u8; 32]).unwrap(); // but only has version field, no frame data
    drop(f);

    assert!(signal_handler::read_raw_crash(&path).is_none());
    assert!(!path.exists());
}
