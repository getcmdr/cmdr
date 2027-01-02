//! The runtime in the AI data directory following the app's, through crashes and failures.

use super::*;
use crate::test_support::TestDir;

const MODEL: &str = "model.gguf";

/// An app's runtime folder: the binary and libraries, each holding `content`.
fn bundle(version: &str, content: &str, libraries: &[&str]) -> (TestDir, BundledRuntime) {
    let dir = TestDir::new("ai_bundle");
    write_bundle(&dir, version, content, libraries);
    let bundled = BundledRuntime::at(dir.to_path_buf()).expect("the bundle names its version");
    (dir, bundled)
}

fn write_bundle(dir: &Path, version: &str, content: &str, libraries: &[&str]) {
    fs::write(dir.join(BUNDLED_VERSION_FILE), version).expect("write the version");
    for name in [LLAMA_SERVER_BINARY].iter().chain(libraries) {
        fs::write(dir.join(name), content).expect("write a bundled file");
    }
}

/// An install from before the record existed: each library under three names, and a model.
fn unrecorded_install() -> TestDir {
    let dir = TestDir::new("ai_install");
    for name in [
        LLAMA_SERVER_BINARY,
        "libllama.0.0.7815.dylib",
        REQUIRED_DYLIB,
        "libllama.dylib",
        MODEL,
    ] {
        fs::write(dir.join(name), "before").expect("write an installed file");
    }
    dir
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = cmdr_fs::dir_read::read_dir(dir)
        .expect("list the folder")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn read(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name)).expect("read a file")
}

/// Whole and of one release: these files and nothing else, all holding `content`, model untouched.
fn assert_holds(ai_dir: &Path, content: &str, libraries: &[&str]) {
    let mut expected = vec![RECORD_FILE, LLAMA_SERVER_BINARY, MODEL];
    expected.extend(libraries);
    expected.sort_unstable();
    assert_eq!(names(ai_dir), expected);
    for name in [LLAMA_SERVER_BINARY].iter().chain(libraries) {
        assert_eq!(read(ai_dir, name), content, "{name}");
    }
    assert_eq!(read(ai_dir, MODEL), "before", "the model stays as it was");
}

#[test]
fn an_install_with_no_record_is_replaced_once_and_loses_its_extra_library_copies() {
    let (_dir, app) = bundle("b2", "b2", &[REQUIRED_DYLIB]);
    let ai_dir = unrecorded_install();

    assert_eq!(
        ensure_runtime(Some(&app), &ai_dir).expect("replace"),
        RuntimeState::Replaced
    );
    assert_holds(&ai_dir, "b2", &[REQUIRED_DYLIB]);
    assert_eq!(
        ensure_runtime(Some(&app), &ai_dir).expect("check"),
        RuntimeState::Current
    );
}

#[test]
fn a_current_runtime_is_left_alone() {
    let (_dir, app) = bundle("b2", "b2", &[REQUIRED_DYLIB]);
    let ai_dir = unrecorded_install();
    ensure_runtime(Some(&app), &ai_dir).expect("replace");
    // Same size, so only a rewrite would undo it.
    fs::write(ai_dir.join(LLAMA_SERVER_BINARY), "me").expect("mark the binary");

    assert_eq!(
        ensure_runtime(Some(&app), &ai_dir).expect("check"),
        RuntimeState::Current
    );
    assert_eq!(read(&ai_dir, LLAMA_SERVER_BINARY), "me");
}

/// Both ways: an older app puts its own release back, since its flags fit that one.
#[test]
fn an_update_and_a_downgrade_both_bring_the_apps_own_release() {
    let (_old_dir, old) = bundle("b1", "b1", &[REQUIRED_DYLIB, "libold.0.dylib"]);
    let (_new_dir, new) = bundle("b2", "b2", &[REQUIRED_DYLIB, "libnew.0.dylib"]);
    let ai_dir = unrecorded_install();

    for _ in 0..2 {
        assert_eq!(
            ensure_runtime(Some(&old), &ai_dir).expect("replace"),
            RuntimeState::Replaced
        );
        assert_holds(&ai_dir, "b1", &[REQUIRED_DYLIB, "libold.0.dylib"]);
        assert_eq!(
            ensure_runtime(Some(&new), &ai_dir).expect("replace"),
            RuntimeState::Replaced
        );
        assert_holds(&ai_dir, "b2", &[REQUIRED_DYLIB, "libnew.0.dylib"]);
    }
}

/// A Cmdr from before the record existed leaves it in place when it copies its own runtime over,
/// and an uninstall leaves it too.
#[test]
fn files_that_dont_match_the_record_are_replaced() {
    let (_dir, app) = bundle("b2", "b2", &[REQUIRED_DYLIB]);
    let ai_dir = unrecorded_install();
    ensure_runtime(Some(&app), &ai_dir).expect("replace");

    fs::write(ai_dir.join(REQUIRED_DYLIB), "another release").expect("overwrite a library");
    assert_eq!(
        ensure_runtime(Some(&app), &ai_dir).expect("replace"),
        RuntimeState::Replaced
    );
    fs::remove_file(ai_dir.join(LLAMA_SERVER_BINARY)).expect("remove the binary");
    assert_eq!(
        ensure_runtime(Some(&app), &ai_dir).expect("replace"),
        RuntimeState::Replaced
    );
    assert_holds(&ai_dir, "b2", &[REQUIRED_DYLIB]);
}

#[test]
fn a_record_that_doesnt_parse_reads_as_outdated() {
    let (_dir, app) = bundle("b2", "b2", &[REQUIRED_DYLIB]);
    let ai_dir = unrecorded_install();
    fs::write(ai_dir.join(RECORD_FILE), "{ not json").expect("write a broken record");

    assert_eq!(
        ensure_runtime(Some(&app), &ai_dir).expect("replace"),
        RuntimeState::Replaced
    );
    assert_holds(&ai_dir, "b2", &[REQUIRED_DYLIB]);
}

#[test]
fn a_crash_while_copying_is_redone() {
    let (_dir, app) = bundle("b2", "b2", &[REQUIRED_DYLIB]);
    let ai_dir = unrecorded_install();
    let staging = ai_dir.join(STAGING_DIR);
    fs::create_dir(&staging).expect("create the staging folder");
    fs::write(staging.join("libhalf.dylib"), "ha").expect("write half a copy");

    assert_eq!(
        ensure_runtime(Some(&app), &ai_dir).expect("replace"),
        RuntimeState::Replaced
    );
    assert_holds(&ai_dir, "b2", &[REQUIRED_DYLIB]);
}

/// At every point between the commit and the end, the next start finishes the replacement, without
/// the app's files: a start that can't copy (a full disk) must not find two releases mixed.
#[test]
fn a_crash_while_moving_files_into_place_is_finished_on_the_next_start() {
    let libraries = [REQUIRED_DYLIB, "libnew.0.dylib"];
    for moved in 0..=4 {
        let (_dir, app) = bundle("b2", "b2", &libraries);
        let ai_dir = unrecorded_install();
        stage(&app.dir, &app.version, &ai_dir).expect("stage");
        let ready = ai_dir.join(READY_DIR);
        let record = read_record(&ready)
            .expect("read")
            .expect("the committed copy has a record");
        let mut steps: Vec<&str> = record.files.iter().map(|file| file.name.as_str()).collect();
        steps.push(RECORD_FILE);
        if moved == steps.len() {
            remove_dylibs_except(&ai_dir, |name| steps.contains(&name));
        }
        for name in &steps[..moved] {
            fs::rename(ready.join(name), ai_dir.join(name)).expect("move a file before the crash");
        }

        let state = ensure_runtime(None, &ai_dir).expect("finish");
        assert_eq!(state, RuntimeState::KeptExisting, "step {moved}");
        assert_holds(&ai_dir, "b2", &libraries);
        assert_eq!(
            ensure_runtime(Some(&app), &ai_dir).expect("check"),
            RuntimeState::Current
        );
    }
}

/// A file that can't be copied stands in for a full disk: both stop the copy partway.
#[cfg(unix)]
#[test]
fn a_copy_that_stops_partway_keeps_the_runtime_from_before() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: (test) `geteuid` takes no arguments, shares no memory, and can't fail.
    if unsafe { libc::geteuid() } == 0 {
        return; // root reads it anyway
    }
    let (dir, app) = bundle("b2", "b2", &[REQUIRED_DYLIB]);
    let unreadable = dir.join(REQUIRED_DYLIB);
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).expect("make it unreadable");
    let ai_dir = unrecorded_install();
    let before = names(&ai_dir);

    assert_eq!(
        ensure_runtime(Some(&app), &ai_dir).expect("keep"),
        RuntimeState::KeptExisting
    );
    assert_eq!(names(&ai_dir), before, "nothing half-copied stays");
    assert_eq!(read(&ai_dir, LLAMA_SERVER_BINARY), "before");

    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o644)).expect("make it readable");
    assert_eq!(
        ensure_runtime(Some(&app), &ai_dir).expect("retry"),
        RuntimeState::Replaced
    );
}

#[test]
fn an_app_missing_part_of_its_runtime_keeps_the_one_from_before() {
    let (dir, app) = bundle("b2", "b2", &[REQUIRED_DYLIB]);
    fs::remove_file(dir.join(REQUIRED_DYLIB)).expect("lose a bundled file");
    let ai_dir = unrecorded_install();

    assert_eq!(
        ensure_runtime(Some(&app), &ai_dir).expect("keep"),
        RuntimeState::KeptExisting
    );
    assert_eq!(read(&ai_dir, LLAMA_SERVER_BINARY), "before");
}

#[test]
fn with_no_runtime_anywhere_there_is_nothing_to_start() {
    let (dir, app) = bundle("b2", "b2", &[REQUIRED_DYLIB]);
    fs::remove_file(dir.join(REQUIRED_DYLIB)).expect("lose a bundled file");
    let ai_dir = TestDir::new("ai_install");

    assert!(matches!(
        ensure_runtime(Some(&app), &ai_dir),
        Err(RuntimeError::NotInApp)
    ));
    assert!(matches!(ensure_runtime(None, &ai_dir), Err(RuntimeError::NotInApp)));
    assert!(!is_runtime_extracted(&ai_dir));
}

/// An update writes the next app over the running one, and the relaunch picks its runtime up.
#[test]
fn an_app_updated_while_running_doesnt_replace_a_working_runtime() {
    let (dir, app) = bundle("b2", "b2", &[REQUIRED_DYLIB]);
    write_bundle(&dir, "b3", "b3", &[REQUIRED_DYLIB]);
    let ai_dir = unrecorded_install();

    assert_eq!(
        ensure_runtime(Some(&app), &ai_dir).expect("keep"),
        RuntimeState::KeptExisting
    );
    assert_eq!(read(&ai_dir, LLAMA_SERVER_BINARY), "before");

    let relaunched = BundledRuntime::at(dir.to_path_buf()).expect("the bundle names its version");
    assert_eq!(
        ensure_runtime(Some(&relaunched), &ai_dir).expect("replace"),
        RuntimeState::Replaced
    );
    assert_holds(&ai_dir, "b3", &[REQUIRED_DYLIB]);
}

/// An update that's under way, or stopped partway, leaves the bundle without a version.
#[test]
fn a_half_updated_app_replaces_nothing() {
    let (dir, app) = bundle("b2", "b2", &[REQUIRED_DYLIB]);
    fs::remove_file(dir.join(BUNDLED_VERSION_FILE)).expect("start the update");
    let ai_dir = unrecorded_install();

    assert_eq!(
        ensure_runtime(Some(&app), &ai_dir).expect("keep"),
        RuntimeState::KeptExisting
    );
    assert_eq!(read(&ai_dir, LLAMA_SERVER_BINARY), "before");
    assert!(BundledRuntime::at(dir.to_path_buf()).is_none(), "nor after a relaunch");

    let empty = TestDir::new("ai_install");
    assert!(matches!(
        ensure_runtime(Some(&app), &empty),
        Err(RuntimeError::AppChanged)
    ));
}

#[test]
fn a_copy_an_update_ran_into_is_never_committed() {
    let (dir, _app) = bundle("b3", "b3", &[REQUIRED_DYLIB]);
    let ai_dir = unrecorded_install();

    // The copy began when the app still held b2.
    assert!(matches!(stage(&dir, "b2", &ai_dir), Err(RuntimeError::AppChanged)));
    assert!(!ai_dir.join(READY_DIR).exists());
}

/// Setting up local AI between an update and the relaunch.
#[test]
fn with_no_runtime_to_keep_the_updated_apps_one_is_used() {
    let (dir, app) = bundle("b2", "b2", &[REQUIRED_DYLIB]);
    write_bundle(&dir, "b3", "b3", &[REQUIRED_DYLIB]);
    let ai_dir = TestDir::new("ai_install");

    assert_eq!(
        ensure_runtime(Some(&app), &ai_dir).expect("copy"),
        RuntimeState::Replaced
    );
    let relaunched = BundledRuntime::at(dir.to_path_buf()).expect("the bundle names its version");
    assert_eq!(
        ensure_runtime(Some(&relaunched), &ai_dir).expect("check"),
        RuntimeState::Current
    );
}

/// `is_fully_installed` asks for `REQUIRED_DYLIB`, so a llama.cpp bump that renames the library
/// would make every finished install look incomplete, and without a version nothing is ever updated.
#[cfg(target_os = "macos")] // Only a macOS build fetches the real files; elsewhere `resources/ai` holds a placeholder.
#[test]
fn the_bundle_holds_a_version_and_the_required_library_as_a_real_file() {
    let bundled = Path::new(env!("CARGO_MANIFEST_DIR")).join(BUNDLED_AI_DIR);
    for name in [LLAMA_SERVER_BINARY, REQUIRED_DYLIB] {
        let metadata = fs::symlink_metadata(bundled.join(name)).expect("the build fetches it");
        assert!(metadata.is_file(), "{name} is a real file");
    }
    assert!(BundledRuntime::at(bundled).is_some_and(|runtime| runtime.is_complete()));
}
