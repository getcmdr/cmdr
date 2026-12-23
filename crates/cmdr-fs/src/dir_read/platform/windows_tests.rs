//! The bulk listing against the real filesystem: held to the ordinary walk's per-file reads,
//! past one buffer, over a locked file and folder, and through a loopback share.
//!
//! The volume is `TEMP`'s, so a run with `TEMP` on a ReFS drive holds ReFS' 128-bit ids to the
//! same rules (`docs/notes/windows-port/size-walk-bulk-listing-2026-12.md`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::super::super::{Kind, WalkEntry, walk, walk_sizes};
use super::*;
use crate::file_identity::{NodeStat, SeenNodes};
use crate::testing::{SKIP_MARKER, TestDir};

/// `folder`'s bulk listing, sorted by name: it must answer, since a silent fallback would pass
/// every total below.
fn listed(folder: &Path) -> Vec<SizedEntry> {
    let mut entries = match list_with_sizes(folder) {
        SizedListing::Listed(entries) => entries,
        SizedListing::Failed => panic!("the folder didn't list in bulk"),
        SizedListing::NotOffered => panic!("this volume offers no bulk listing"),
    };
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries
}

/// Files, bytes, and bytes counting each node once.
fn totals(root: &Path) -> (usize, u64, u64) {
    let mut seen = SeenNodes::default();
    let (mut files, mut all, mut once) = (0, 0, 0);
    for entry in walk_sizes(root) {
        let entry: WalkEntry = entry.expect("readable");
        if entry.file_type().is_file() {
            let sized = entry.sized().expect("sized");
            files += 1;
            all += sized.len();
            if entry.is_first_sighting(&sized, &mut seen) {
                once += sized.len();
            }
        }
    }
    (files, all, once)
}

fn run(program: &str, args: &[&std::ffi::OsStr]) {
    let status = Command::new(program)
        .args(args)
        .stdout(Stdio::null())
        .status()
        .unwrap_or_else(|e| panic!("run {program}: {e}"));
    assert!(status.success(), "{program} {args:?}");
}

/// Turns off this process's right to open anything for backup or restore, which reads past every
/// ACL. An administrator's token holds both rights turned off, but a shell that turned them on
/// (Git Bash, which CI's steps run in) hands them down that way. Nextest gives each test its own
/// process.
fn obey_acls() {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LUID};
    use windows_sys::Win32::Security::{
        AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_BACKUP_NAME, SE_RESTORE_NAME,
        TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo handle needs no closing, and `token` receives a handle closed below.
    let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &raw mut token) };
    assert!(ok != 0, "open the token: {}", io::Error::last_os_error());
    for name in [SE_BACKUP_NAME, SE_RESTORE_NAME] {
        let mut luid = LUID::default();
        // SAFETY: `name` is a NUL-terminated constant, and `luid` receives the answer.
        let ok = unsafe { LookupPrivilegeValueW(std::ptr::null(), name, &raw mut luid) };
        assert!(ok != 0, "look the right up: {}", io::Error::last_os_error());
        let off = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: 0,
            }],
        };
        // SAFETY: `token` is open for adjusting, `off` holds the one entry it counts, and no
        // previous state is asked for. A token without the right succeeds too.
        let ok =
            unsafe { AdjustTokenPrivileges(token, 0, &raw const off, 0, std::ptr::null_mut(), std::ptr::null_mut()) };
        assert!(ok != 0, "turn the right off: {}", io::Error::last_os_error());
    }
    // SAFETY: `token` is the handle opened above, closed once.
    unsafe { CloseHandle(token) };
}

/// Denies everyone `right` on `path` while held, an administrator too.
struct Denied(PathBuf);

impl Denied {
    fn new(path: &Path, right: &str) -> Self {
        let rule = format!("*S-1-1-0:({right})");
        run("icacls", &[path.as_os_str(), "/deny".as_ref(), rule.as_ref()]);
        Self(path.to_path_buf())
    }
}

impl Drop for Denied {
    fn drop(&mut self) {
        // Best effort: a scratch folder that stays locked fails nothing but its own cleanup.
        let _undone = Command::new("icacls")
            .arg(&self.0)
            .args(["/remove:d", "*S-1-1-0"])
            .stdout(Stdio::null())
            .status();
    }
}

/// Every field a size walk reads, against the entry's own handle: the kind, the size, and an id
/// in the same id space, a hard link's included.
#[test]
fn every_listed_entry_agrees_with_its_own_read() {
    let dir = TestDir::new("bulk_agrees");
    fs::write(dir.join("empty.txt"), b"").expect("write");
    fs::write(dir.join("árvíz 🦀.bin"), vec![7u8; 70_000]).expect("write");
    fs::hard_link(dir.join("árvíz 🦀.bin"), dir.join("linked.bin")).expect("hard link");
    fs::create_dir(dir.join("folder")).expect("mkdir");
    let junction = dir.join("junction");
    run(
        "cmd",
        &[
            "/C".as_ref(),
            "mklink".as_ref(),
            "/J".as_ref(),
            junction.as_os_str(),
            dir.join("folder").as_os_str(),
        ],
    );

    let entries = listed(&dir);

    assert_eq!(entries.len(), 5, "no `.`, no `..`, nothing twice");
    for entry in &entries {
        let stat = NodeStat::lstat(&dir.join(&entry.name)).expect("lstat");
        assert!(stat.id().is_some(), "this volume names its nodes");
        assert_eq!(entry.node.id(), stat.id(), "{:?}", entry.name);
        let kind = super::super::super::FileType::from(stat.metadata().file_type()).0;
        assert_eq!(entry.kind, kind, "{:?}", entry.name);
        if kind == Kind::File {
            assert_eq!(entry.node.len(), stat.metadata().len(), "{:?}", entry.name);
        }
    }
    assert_eq!(totals(&dir), (3, 140_000, 70_000), "one file under two names");
}

/// 1,200 names of 100 characters need several buffers.
#[test]
fn a_folder_past_one_buffer_lists_every_entry_once() {
    let dir = TestDir::new("bulk_long");
    let name = |i: usize| format!("{i:04}{}", "x".repeat(96));
    for i in 0..1_200 {
        fs::write(dir.join(name(i)), b"").expect("write");
    }
    let names: Vec<OsString> = listed(&dir).into_iter().map(|entry| entry.name).collect();
    let want: Vec<OsString> = (0..1_200).map(|i| name(i).into()).collect();
    assert!(names == want, "{} names", names.len());
}

#[test]
fn an_empty_folder_lists_nothing_and_a_missing_one_or_a_file_fails() {
    let dir = TestDir::new("bulk_empty");
    fs::create_dir(dir.join("empty")).expect("mkdir");
    fs::write(dir.join("file"), b"x").expect("write");
    assert!(listed(&dir.join("empty")).is_empty());
    for path in ["missing", "file"] {
        assert!(
            !matches!(list_with_sizes(&dir.join(path)), SizedListing::Listed(_)),
            "{path}"
        );
    }
}

/// A plain path's trailing space is dropped by Win32 unless a separator follows, and the folder
/// without it is another one.
#[test]
fn a_folder_whose_name_ends_in_a_space_lists_itself_and_not_its_sibling() {
    let dir = TestDir::new("bulk_space");
    fs::create_dir(dir.join("new")).expect("mkdir");
    fs::write(dir.join("new").join("sibling.txt"), b"x").expect("write");
    let verbatim = fs::canonicalize(&dir).expect("the verbatim form");
    fs::create_dir(verbatim.join("new ")).expect("mkdir");
    fs::write(verbatim.join("new ").join("own.txt"), b"xy").expect("write");

    let entries = listed(&dir.join("new "));

    assert_eq!(entries.len(), 1);
    assert_eq!((entries[0].name.to_str(), entries[0].node.len()), (Some("own.txt"), 2));
    fs::remove_file(verbatim.join("new ").join("own.txt")).expect("clean up");
    fs::remove_dir(verbatim.join("new ")).expect("clean up");
}

/// A file nobody may open still sizes, off its folder's records; a folder nobody may list is one
/// error at its own depth, as the ordinary walk's, and the rest is counted.
#[test]
fn a_locked_file_still_sizes_and_a_locked_folder_is_one_error() {
    obey_acls();
    let dir = TestDir::new("bulk_locked");
    let (file, folder) = (dir.join("locked.bin"), dir.join("locked"));
    fs::write(&file, vec![0u8; 300]).expect("write");
    fs::create_dir(&folder).expect("mkdir");
    fs::write(folder.join("inside.bin"), vec![0u8; 9_000]).expect("write");
    fs::write(dir.join("open.bin"), vec![0u8; 20]).expect("write");
    let _file = Denied::new(&file, "F");
    let _folder = Denied::new(&folder, "RD");
    let unopened = NodeStat::lstat(&file).expect("the folder's records answer");
    assert_eq!(unopened.link_count(), None, "the file really doesn't open");

    let read = |walk: super::super::super::Walk| {
        let (mut files, mut errors) = (Vec::new(), Vec::new());
        for entry in walk {
            match entry {
                Ok(entry) if entry.file_type().is_file() => {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    files.push((name, entry.sized().expect("sized").len()));
                }
                Ok(_) => {}
                Err(e) => errors.push((e.path().to_path_buf(), e.depth(), e.io_error().raw_os_error())),
            }
        }
        files.sort();
        (files, errors)
    };
    let (files, errors) = read(walk_sizes(&dir));

    assert_eq!(files, [("locked.bin".to_owned(), 300), ("open.bin".to_owned(), 20)]);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!((errors[0].0.as_path(), errors[0].1), (folder.as_path(), 1));
    assert_eq!((files, errors), read(walk(&dir)), "what the ordinary walk answers");
}

/// The walk's root is never off a listing: a selected file another handle is still writing sizes
/// at what it holds now, since the copy's "overwrite smaller" compares that size.
#[test]
fn a_selected_file_still_being_written_sizes_at_what_it_holds() {
    use std::io::Write as _;
    let dir = TestDir::new("bulk_open_root");
    let path = dir.join("growing.log");
    fs::write(&path, b"12345").expect("write");
    let mut writer = OpenOptions::new().append(true).open(&path).expect("open");
    writer.write_all(&[b'x'; 4_000]).expect("append");
    writer.flush().expect("flush");

    let root = walk_sizes(&path).next().expect("the root").expect("readable");

    assert_eq!(root.sized().expect("sized").len(), 4_005);
    drop(writer);
}

/// The same tree through its drive's admin share totals the same, whether or not the share lists
/// in bulk. It prints which, since no Microsoft page says what a server answers.
#[test]
#[expect(
    clippy::print_stderr,
    reason = "a skip says why, and the run's log is where the share's answer shows"
)]
fn a_network_share_totals_what_the_drive_does() {
    let dir = TestDir::new("bulk_share");
    fs::create_dir(dir.join("sub")).expect("mkdir");
    fs::write(dir.join("a.bin"), vec![0u8; 1_000]).expect("write");
    fs::write(dir.join("b.bin"), vec![0u8; 30]).expect("write");
    fs::hard_link(dir.join("a.bin"), dir.join("sub").join("a-again.bin")).expect("hard link");
    let canonical = fs::canonicalize(&dir).expect("canonicalize");
    let text = canonical.to_string_lossy().into_owned();
    let Some((drive, rest)) = text.trim_start_matches(r"\\?\").split_once(r":\") else {
        eprintln!("{SKIP_MARKER}the temp folder isn't on a drive letter ({text})");
        return;
    };
    let share = PathBuf::from(format!(r"\\localhost\{drive}$\{rest}"));
    if fs::metadata(&share).is_err() {
        eprintln!("{SKIP_MARKER}\\\\localhost\\{drive}$ isn't reachable here (no administrator token)");
        return;
    }

    let answer = match list_with_sizes(&share) {
        SizedListing::Listed(entries) => format!("listed {} entries", entries.len()),
        SizedListing::Failed => "failed".to_owned(),
        SizedListing::NotOffered => "not offered".to_owned(),
    };
    eprintln!("the share's bulk listing: {answer}");
    assert_eq!(totals(&share), (3, 2_030, 1_030));
    assert_eq!(totals(&share), totals(&dir));
}
