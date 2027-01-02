//! What the pin lets onto the disk, and what it recognizes there.

use super::testing::{Entry, archive, file, pin_for, runtime};
use super::*;
use crate::test_support::TestDir;

const FILES: [(&str, &[u8]); 2] = [(LLAMA_SERVER_BINARY, b"server"), (REQUIRED_DYLIB, b"library")];

fn is_empty(dir: &Path) -> bool {
    cmdr_fs::dir_read::read_dir(dir)
        .expect("list the folder")
        .next()
        .is_none()
}

#[test]
fn an_intact_archive_unpacks_to_exactly_the_pinned_files() {
    let (pin, bytes) = runtime("b2");
    let dir = TestDir::new("ai_pin");
    pin.unpack(&bytes, &dir).expect("unpack");
    assert!(pin.matches(&dir));
}

/// Changed, cut short, or longer: refused before anything is read from it.
#[test]
fn any_other_bytes_are_refused_before_unpacking() {
    let (pin, bytes) = runtime("b2");
    let mut changed = bytes.clone();
    let middle = changed.len() / 2;
    changed[middle] ^= 1;
    let mut longer = bytes.clone();
    longer.push(0);
    for other in [
        changed,
        bytes[..bytes.len() - 1].to_vec(),
        longer,
        Vec::new(),
        b"<html>Sign in</html>".to_vec(),
    ] {
        let dir = TestDir::new("ai_pin");
        assert!(matches!(pin.unpack(&other, &dir), Err(UnpackError::WrongArchive)));
        assert!(is_empty(&dir));
    }
}

/// The second line of defense: even an archive whose hash was pinned can't write anything but the
/// pinned files, in its own folder.
#[test]
fn a_pinned_archive_still_cant_write_past_its_own_files() {
    let good = || [file(LLAMA_SERVER_BINARY, b"server"), file(REQUIRED_DYLIB, b"library")];
    let link = |kind| Entry {
        name: LLAMA_SERVER_BINARY,
        kind,
        content: b"",
    };
    let cases: [(&str, Vec<Entry<'_>>); 9] = [
        (
            "a path out",
            good().into_iter().chain([file("../evil.dylib", b"x")]).collect(),
        ),
        (
            "an absolute path",
            good().into_iter().chain([file("/tmp/evil.dylib", b"x")]).collect(),
        ),
        (
            "a subfolder",
            good().into_iter().chain([file("sub/evil.dylib", b"x")]).collect(),
        ),
        (
            "an extra library",
            good().into_iter().chain([file("libevil.dylib", b"x")]).collect(),
        ),
        (
            "a file twice",
            good().into_iter().chain([file(REQUIRED_DYLIB, b"library")]).collect(),
        ),
        (
            "a symlink",
            vec![link(tar::EntryType::Symlink), file(REQUIRED_DYLIB, b"library")],
        ),
        (
            "a hard link",
            vec![link(tar::EntryType::Link), file(REQUIRED_DYLIB, b"library")],
        ),
        (
            "other bytes",
            vec![file(LLAMA_SERVER_BINARY, b"s3rver"), file(REQUIRED_DYLIB, b"library")],
        ),
        ("a missing file", vec![file(LLAMA_SERVER_BINARY, b"server")]),
    ];
    for (case, entries) in cases {
        let outer = TestDir::new("ai_pin");
        let dir = outer.join("into");
        fs::create_dir(&dir).expect("create the folder");
        let bytes = archive(&entries);
        let result = pin_for(&bytes, &FILES).unpack(&bytes, &dir);
        assert!(matches!(result, Err(UnpackError::WrongContents)), "{case}: {result:?}");
        assert!(!outer.join("evil.dylib").exists(), "{case}");
    }
}

#[test]
fn an_installed_file_that_changed_or_became_a_link_no_longer_matches() {
    let (pin, bytes) = runtime("b2");
    let dir = TestDir::new("ai_pin");
    pin.unpack(&bytes, &dir).expect("unpack");
    fs::write(dir.join(REQUIRED_DYLIB), "b3").expect("swap in bytes of the same size");
    assert!(!pin.matches(&dir));

    #[cfg(unix)]
    {
        fs::write(dir.join("elsewhere"), "b2").expect("write the right bytes elsewhere");
        fs::remove_file(dir.join(REQUIRED_DYLIB)).expect("remove the library");
        std::os::unix::fs::symlink(dir.join("elsewhere"), dir.join(REQUIRED_DYLIB)).expect("link to them");
        assert!(!pin.matches(&dir));
    }
}

#[test]
fn a_pin_that_could_reach_elsewhere_is_refused() {
    let json = |url: &str, name: &str, hash: &str| {
        serde_json::json!({
            "release": "b2", "url": url, "sizeBytes": 1, "sha256": hash,
            "files": [
                { "name": LLAMA_SERVER_BINARY, "sizeBytes": 1, "sha256": hash },
                { "name": name, "sizeBytes": 1, "sha256": hash },
            ],
        })
        .to_string()
    };
    let (url, hash) = ("https://download.getcmdr.com/v1/r.tar.gz", "a".repeat(64));
    assert!(parse(&json(url, REQUIRED_DYLIB, &hash)).is_ok_and(|pin| pin.is_some()));
    for bad in [
        json("http://download.getcmdr.com/v1/r.tar.gz", REQUIRED_DYLIB, &hash),
        json(
            "https://download.getcmdr.com.example.com/r.tar.gz",
            REQUIRED_DYLIB,
            &hash,
        ),
        json(url, "../libllama.0.dylib", &hash),
        json(url, "ai-state.json", &hash),
        json(url, LLAMA_SERVER_BINARY, &hash),
        json(url, "libother.0.dylib", &hash),
        json(url, REQUIRED_DYLIB, "abc"),
    ] {
        assert!(parse(&bad).is_err(), "{bad}");
    }
    assert_eq!(parse("null"), Ok(None));
}

/// The switch: an app that neither carries a runtime nor can download one has no local AI, and one
/// that does both ships it for nothing.
#[test]
fn the_app_either_carries_a_runtime_or_pins_one_to_download() {
    let pinned = parse(include_str!("../../llama-runtime.json")).expect("the compiled-in pin parses");
    let config: serde_json::Value =
        serde_json::from_str(include_str!("../../tauri.conf.json")).expect("tauri.conf.json parses");
    let carried = config["bundle"]["resources"]
        .as_object()
        .expect("resources are a map")
        .keys()
        .any(|source| source.starts_with("resources/ai"));
    assert_ne!(
        carried,
        pinned.is_some(),
        "docs/guides/releasing.md § The local AI runtime"
    );
}

/// Opt-in, against an archive `download-llama-server.go package` made from signed files:
/// `CMDR_RUNTIME_ARCHIVE=<path>`. The whole way from the download to the process.
#[cfg(target_os = "macos")] // The runtime is a macOS program.
#[test]
#[ignore = "needs a signed runtime archive; set CMDR_RUNTIME_ARCHIVE to run"]
fn a_signed_archive_installs_and_runs() {
    use super::super::extract::{PinnedState, commit_pinned, ensure_pinned_runtime, stage_pinned};
    let path = std::env::var("CMDR_RUNTIME_ARCHIVE").expect("set CMDR_RUNTIME_ARCHIVE");
    let archive = fs::read(path).expect("read the archive");
    let mut contents: Vec<(String, Vec<u8>)> = Vec::new();
    for entry in tar::Archive::new(flate2::read::GzDecoder::new(&archive[..]))
        .entries()
        .expect("read the tar")
    {
        let mut entry = entry.expect("read an entry");
        let name = entry.path().expect("a name").to_string_lossy().into_owned();
        let mut content = Vec::new();
        entry.read_to_end(&mut content).expect("read a file");
        contents.push((name, content));
    }
    let files: Vec<(&str, &[u8])> = contents
        .iter()
        .map(|(name, content)| (name.as_str(), &content[..]))
        .collect();
    let pin = pin_for(&archive, &files);

    let ai_dir = TestDir::new("ai_signed");
    stage_pinned(&pin, &archive, &ai_dir).expect("stage");
    commit_pinned(&ai_dir, false).expect("commit");
    let started = std::time::Instant::now();
    let state = ensure_pinned_runtime(&pin, &ai_dir, |_| false).expect("check");
    assert_eq!(state, PinnedState::Current);
    log::info!("checking the pinned bytes took {:?}", started.elapsed());

    for file in &pin.files {
        assert!(
            super::super::platform::is_signed_by_cmdr(&ai_dir.join(&file.name)),
            "{}",
            file.name
        );
    }
    let ran = std::process::Command::new(ai_dir.join(LLAMA_SERVER_BINARY))
        .arg("--version")
        .output()
        .expect("run it");
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
}

/// Opt-in, against upstream's own b7815 files, which Cmdr 0.5.0 installed unsigned:
/// `CMDR_UPSTREAM_B7815=<the unpacked release's folder>`.
#[test]
#[ignore = "needs llama.cpp b7815 unpacked; set CMDR_UPSTREAM_B7815 to run"]
fn the_runtime_from_before_signing_is_recognized() {
    let dir = std::env::var("CMDR_UPSTREAM_B7815").expect("set CMDR_UPSTREAM_B7815");
    let mut recognized = 0;
    let dir = Path::new(&dir); // allowed-native-text: a native path from the environment
    for entry in cmdr_fs::dir_read::read_dir(dir).expect("list the folder").flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_runtime_file(&name) {
            assert!(is_from_an_earlier_cmdr(&entry.path()), "{name}");
            recognized += 1;
        }
    }
    assert_eq!(recognized, 25, "the server, and eight libraries under three names");
}

#[test]
fn a_file_nobody_knows_isnt_from_an_earlier_cmdr() {
    let dir = TestDir::new("ai_pin");
    let file = dir.join(LLAMA_SERVER_BINARY);
    fs::write(&file, "#!/bin/sh").expect("write a file");
    assert!(!is_from_an_earlier_cmdr(&file));
    assert!(!is_from_an_earlier_cmdr(&dir.join("missing")));
}
