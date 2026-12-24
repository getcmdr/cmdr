//! The Recycle Bin arm against the real Shell, on NTFS. Each test that recycles
//! something holds an [`InBin`] guard, which deletes exactly that `$R…` item and its
//! `$I…` record on drop, so a run never leaves anything in the user's Recycle Bin.

use std::fs;
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use cmdr_fs::testing::{SKIP_MARKER, TestDir};

use super::shell::refusal_kind_of;
use super::*;

/// One item this test put in the Recycle Bin, taken back out on drop.
struct InBin(PathBuf);

impl Drop for InBin {
    fn drop(&mut self) {
        let item = &self.0;
        if let Ok(meta) = fs::symlink_metadata(item) {
            let mut permissions = meta.permissions();
            #[expect(
                clippy::permissions_set_readonly_false,
                reason = "Windows: clears the read-only attribute so the test's own item can go"
            )]
            permissions.set_readonly(false);
            let _ = fs::set_permissions(item, permissions);
            // A link (a junction too) goes as itself, ❌ never through to its target.
            let _ = if meta.file_type().is_symlink() {
                fs::remove_dir(item).or_else(|_| fs::remove_file(item))
            } else if meta.is_dir() {
                cmdr_fs::dir_read::remove_dir_all(item)
            } else {
                fs::remove_file(item)
            };
        }
        if let Some(record) = recycle_record_of(item) {
            let _ = fs::remove_file(record);
        }
    }
}

fn recycled(source: &Path) -> InBin {
    match move_to_trash_sync(source) {
        Ok(Some(landed)) => InBin(landed),
        other => panic!("expected the item in the Recycle Bin, got {other:?}"),
    }
}

#[test]
fn a_file_lands_in_the_recycle_bin_with_its_bytes() {
    let dir = TestDir::new("recycle_file");
    let file = dir.join("report.txt");
    fs::write(&file, "the bytes").unwrap();

    let landed = recycled(&file);

    assert!(fs::symlink_metadata(&file).is_err(), "the original is gone");
    let name = landed.0.file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        name.starts_with("$R") && name.ends_with(".txt"),
        "a Recycle Bin item: {}",
        landed.0.display()
    );
    assert!(
        landed.0.to_string_lossy().to_ascii_lowercase().contains("$recycle.bin"),
        "under the drive's Recycle Bin: {}",
        landed.0.display()
    );
    assert_eq!(fs::read_to_string(&landed.0).unwrap(), "the bytes");
    assert!(
        recycle_record_of(&landed.0).unwrap().exists(),
        "with its `$I` record beside it"
    );
}

/// Many deletes in parallel, each from its own thread and apartment: every file lands, and none
/// reads as "no Recycle Bin". On a drive whose bin doesn't exist yet (a fresh CI runner), the
/// first of them race to make it, which is what #2161 was.
#[test]
fn many_files_at_once_all_land() {
    const THREADS: usize = 8;
    const EACH: usize = 5;
    let dir = TestDir::new("recycle_stress");
    let barrier = std::sync::Barrier::new(THREADS);

    let refused: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..THREADS)
            .map(|thread| {
                let (dir, barrier) = (&dir, &barrier);
                scope.spawn(move || {
                    let files: Vec<PathBuf> = (0..EACH).map(|i| dir.join(format!("{thread}-{i}.txt"))).collect();
                    for file in &files {
                        fs::write(file, file.to_string_lossy().as_bytes()).unwrap();
                    }
                    barrier.wait();
                    let mut refused = Vec::new();
                    for file in &files {
                        match move_to_trash_sync(file) {
                            Ok(Some(landed)) => {
                                let landed = InBin(landed);
                                assert_eq!(fs::read_to_string(&landed.0).unwrap(), file.to_string_lossy());
                            }
                            other => refused.push(format!("{other:?}")),
                        }
                    }
                    refused
                })
            })
            .collect();
        handles.into_iter().flat_map(|handle| handle.join().unwrap()).collect()
    });

    assert!(refused.is_empty(), "{} refused: {}", refused.len(), refused.join(" | "));
}

/// The sink's veto of an item the Shell offered no recycle for, or of a later announcement.
fn vetoed(trigger: VetoTrigger) -> Stopped {
    Stopped::Shell(Refusal::NoRecycleBin(Veto {
        trigger,
        flags: 0x202,
        first_flags: 0x202,
        first_result: None,
        same_item: true,
    }))
}

/// While a drive's bin is being made, the Shell says it wouldn't recycle (#2161): asked again, it does.
#[test]
fn a_bin_being_made_is_asked_again() {
    let mut answers = vec![
        Ok("landed"),
        Err(vetoed(VetoTrigger::NotRecycling)),
        Err(vetoed(VetoTrigger::NotRecycling)),
    ];
    let mut waited = Vec::new();

    let result = ask_until_settled(|| answers.pop().unwrap(), |pause| waited.push(pause));

    assert_eq!(result, Ok("landed"));
    assert_eq!(waited, WAITS[..2]);
}

/// The bin's folders may not open for that same moment, whether `bin.rs` looks before the Shell is
/// asked or as the Shell announces the recycle: both are asked again.
#[test]
fn a_bin_whose_folders_dont_open_yet_is_asked_again() {
    let Stopped::Shell(seen_by_the_sink) = vetoed(VetoTrigger::NoLongerFits(Bin::Damaged)) else {
        unreachable!("the sink's veto is the Shell's half");
    };
    for stopped in [Stopped::BinDamaged, Stopped::from(seen_by_the_sink)] {
        let mut answers = vec![Ok("landed"), Err(stopped)];
        let mut waited = Vec::new();

        let result = ask_until_settled(|| answers.pop().unwrap(), |pause| waited.push(pause));

        assert_eq!((result, waited.len()), (Ok("landed"), 1), "{stopped:?}");
        // Seen on the disk either way, so no folder has to be added up first.
        assert_eq!(
            reason_for(stopped, || FolderWeight::Unknown),
            TrashRefusalKind::BinRefused
        );
    }
}

/// A Shell that keeps saying so is believed: the refusal stands, and the item stays.
#[test]
fn a_shell_that_never_offers_the_bin_is_refused_in_the_end() {
    let mut tries = 0;

    let result: Result<(), _> = ask_until_settled(
        || {
            tries += 1;
            Err(vetoed(VetoTrigger::NotRecycling))
        },
        |_| {},
    );

    assert_eq!(result, Err(vetoed(VetoTrigger::NotRecycling)));
    assert_eq!(tries, 1 + WAITS.len());
}

/// Only that one answer may pass: a folder that can't move whole, a drive with no bin, an item
/// past the limit, and one held open are settled the first time.
#[test]
fn every_other_refusal_is_final_at_once() {
    use windows::core::HRESULT;

    for stopped in [
        vetoed(VetoTrigger::SecondAnnouncement),
        vetoed(VetoTrigger::NoLongerFits(Bin::PastLimit)),
        Stopped::KeepsNone,
        Stopped::PastLimit,
        Stopped::Unread,
        Stopped::Shell(Refusal::Refused(HRESULT::from_win32(32))),
        Stopped::Shell(Refusal::Setup(HRESULT::from_win32(5))),
    ] {
        let mut tries = 0;

        let result: Result<(), _> = ask_until_settled(
            || {
                tries += 1;
                Err(stopped)
            },
            |_| {},
        );

        assert_eq!((result, tries), (Err(stopped), 1));
    }
}

/// Each wall says its own reason: only a drive without a bin says there's none (#2301).
#[test]
fn every_refusal_has_its_own_reason() {
    use windows::core::HRESULT;

    let folder_answered = |code: u32| {
        Stopped::Shell(Refusal::NoRecycleBin(Veto {
            trigger: VetoTrigger::SecondAnnouncement,
            flags: 0x202,
            first_flags: RECYCLE,
            first_result: Some(HRESULT::from_win32(code)),
            same_item: false,
        }))
    };
    for (stopped, weight, reason) in [
        (
            Stopped::KeepsNone,
            FolderWeight::Fits,
            TrashRefusalKind::NoTrashForVolume,
        ),
        (Stopped::PastLimit, FolderWeight::Fits, TrashRefusalKind::PastBinLimit),
        (Stopped::Unread, FolderWeight::Fits, TrashRefusalKind::Other),
        // Seen on the disk, so no folder has to be added up first.
        (Stopped::BinDamaged, FolderWeight::Unknown, TrashRefusalKind::BinRefused),
        (
            vetoed(VetoTrigger::NotRecycling),
            FolderWeight::Fits,
            TrashRefusalKind::BinRefused,
        ),
        (
            vetoed(VetoTrigger::SecondAnnouncement),
            FolderWeight::Fits,
            TrashRefusalKind::BinRefused,
        ),
        // A folder too big for the bin is refused the same way as anything for a broken one.
        (
            vetoed(VetoTrigger::NotRecycling),
            FolderWeight::PastLimit,
            TrashRefusalKind::PastBinLimit,
        ),
        (
            vetoed(VetoTrigger::SecondAnnouncement),
            FolderWeight::PastLimit,
            TrashRefusalKind::PastBinLimit,
        ),
        // Too much in it to add up in time: nobody may call the bin damaged for that.
        (
            vetoed(VetoTrigger::NotRecycling),
            FolderWeight::Unknown,
            TrashRefusalKind::Other,
        ),
        (
            vetoed(VetoTrigger::NoLongerFits(Bin::PastLimit)),
            FolderWeight::Fits,
            TrashRefusalKind::PastBinLimit,
        ),
        (
            vetoed(VetoTrigger::NoLongerFits(Bin::KeepsNone)),
            FolderWeight::Fits,
            TrashRefusalKind::NoTrashForVolume,
        ),
        (
            vetoed(VetoTrigger::NoLongerFits(Bin::Unread)),
            FolderWeight::Fits,
            TrashRefusalKind::Other,
        ),
        // The Shell said why the folder couldn't go whole.
        (folder_answered(32), FolderWeight::Fits, TrashRefusalKind::InUse),
        (folder_answered(5), FolderWeight::Fits, TrashRefusalKind::NotPermitted),
    ] {
        assert_eq!(reason_for(stopped, || weight), reason, "{stopped:?}, {weight:?}");
    }
}

#[test]
fn a_folder_lands_whole() {
    let dir = TestDir::new("recycle_folder");
    let folder = dir.join("photos");
    fs::create_dir_all(folder.join("2026")).unwrap();
    fs::write(folder.join("2026").join("a.txt"), "a").unwrap();

    let landed = recycled(&folder);

    assert!(fs::symlink_metadata(&folder).is_err(), "the original is gone");
    assert_eq!(fs::read_to_string(landed.0.join("2026").join("a.txt")).unwrap(), "a");
}

/// `IFileOperation` works only in a single-threaded apartment, so a caller whose thread
/// already joined a multithreaded one still gets its recycle, on a thread of its own.
#[test]
fn a_thread_in_a_multithreaded_apartment_still_recycles() {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

    let dir = TestDir::new("recycle_mta");
    let file = dir.join("mta.txt");
    fs::write(&file, "x").unwrap();
    let on_thread = file.clone();
    std::thread::spawn(move || {
        // SAFETY: this fresh thread enters a multithreaded apartment, balanced below.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        assert!(hr.is_ok(), "{hr:?}");
        let landed = recycled(&on_thread);
        drop(landed);
        // SAFETY: balances the `CoInitializeEx` above, on the same thread.
        unsafe { CoUninitialize() };
    })
    .join()
    .unwrap();

    assert!(fs::symlink_metadata(&file).is_err(), "it went to the Recycle Bin");
}

/// Windows moves a read-only file like any other; only a permanent delete refuses one.
#[test]
fn a_read_only_file_recycles() {
    let dir = TestDir::new("recycle_read_only");
    let file = dir.join("frozen.txt");
    fs::write(&file, "x").unwrap();
    let mut permissions = fs::metadata(&file).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&file, permissions).unwrap();

    let _landed = recycled(&file);

    assert!(fs::symlink_metadata(&file).is_err());
}

#[test]
fn a_file_another_program_holds_open_refuses_as_in_use_and_stays() {
    let dir = TestDir::new("recycle_in_use");
    let file = dir.join("open.txt");
    fs::write(&file, "x").unwrap();
    // No sharing at all: the way a program that locks its document opens it.
    let _held = fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();

    let result = move_to_trash_sync(&file);

    assert!(
        matches!(
            result,
            Err(MutationError::TrashRefused {
                reason: TrashRefusalKind::InUse,
                ..
            })
        ),
        "{result:?}"
    );
    assert!(file.exists(), "a refusal leaves the item where it was");
}

/// `file` (on `C:`, so its cells make it with `TestDir::on_system_drive`: CI keeps `TEMP` on
/// `D:`) as the admin share `\\localhost\C$` reaches it, a path with no Recycle Bin, or `None`
/// (saying why) when the share isn't reachable: it needs an administrator's token, and without
/// one the share refuses the path itself.
#[expect(
    clippy::print_stderr,
    reason = "a skip says why, the way `cmdr_fs::testing::skip_without_symlinks` does"
)]
fn through_the_admin_share(file: &Path) -> Option<PathBuf> {
    let local = file.to_string_lossy().replace('/', "\\");
    let Some(rest) = local.strip_prefix("C:\\").or_else(|| local.strip_prefix("c:\\")) else {
        eprintln!("{SKIP_MARKER}the temp folder isn't on C: ({local})");
        return None;
    };
    let through_share = PathBuf::from(format!("\\\\localhost\\C$\\{rest}"));
    if fs::metadata(&through_share).is_err() {
        eprintln!("{SKIP_MARKER}\\\\localhost\\C$ isn't reachable here (no administrator token)");
        return None;
    }
    Some(through_share)
}

fn assert_refused_as(expected: TrashRefusalKind, result: &Result<Option<PathBuf>, MutationError>) {
    assert!(
        matches!(result, Err(MutationError::TrashRefused { reason, .. }) if *reason == expected),
        "{expected:?}: {result:?}"
    );
}

/// A path through a share has no Recycle Bin, so the Shell would delete it for good: it
/// refuses before the Shell is asked (not a fixed disk) and the file stays.
#[test]
fn a_path_with_no_recycle_bin_is_refused_and_kept() {
    let dir = TestDir::on_system_drive("recycle_no_bin");
    let file = dir.join("keep-me.txt");
    fs::write(&file, "keep").unwrap();
    let Some(through_share) = through_the_admin_share(&file) else {
        return;
    };

    assert_refused_as(TrashRefusalKind::NoTrashForVolume, &move_to_trash_sync(&through_share));
    assert_eq!(fs::read_to_string(&file).unwrap(), "keep", "never deleted for good");
}

/// The sink's veto on its own, past the drive-type wall: the Shell, handed a path with no
/// Recycle Bin, announces a delete it won't recycle, and the veto keeps the file.
#[test]
fn the_sink_vetoes_a_delete_the_shell_would_not_recycle() {
    let dir = TestDir::on_system_drive("recycle_sink_veto");
    let file = dir.join("keep-me.txt");
    fs::write(&file, "keep").unwrap();
    let Some(through_share) = through_the_admin_share(&file) else {
        return;
    };

    let result = shell::recycle(&through_share);

    assert!(
        matches!(result, Err(Refusal::NoRecycleBin(_))),
        "{:?}",
        result.as_ref().err()
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "keep", "never deleted for good");
}

/// `TRANSFER_SOURCE_FLAGS` as the Shell announces a recycle, and as it announces a delete for good.
const RECYCLE: u32 = windows::Win32::UI::Shell::TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32;
const FOR_GOOD: u32 = 0x202;

/// One recycle gets through and nothing else ever does, whatever came before it: not a delete for
/// good, not a second announcement, and not a recycle announced after a veto.
#[test]
fn the_sink_lets_one_recycle_through_and_nothing_else() {
    let dir = TestDir::new("recycle_sink_alone");
    let file = dir.join("a.txt");
    fs::write(&file, "x").unwrap();

    for (announced, let_through, trigger) in [
        (vec![RECYCLE], vec![true], None),
        (vec![FOR_GOOD], vec![false], Some(VetoTrigger::NotRecycling)),
        (
            vec![RECYCLE, RECYCLE],
            vec![true, false],
            Some(VetoTrigger::SecondAnnouncement),
        ),
        (
            vec![RECYCLE, FOR_GOOD],
            vec![true, false],
            Some(VetoTrigger::SecondAnnouncement),
        ),
        (
            vec![FOR_GOOD, RECYCLE],
            vec![false, false],
            Some(VetoTrigger::SecondAnnouncement),
        ),
    ] {
        let (answers, veto) = shell::announce(&shell_spelling(&file).unwrap(), &announced);

        assert_eq!(answers, let_through, "{announced:#x?}");
        assert_eq!(veto.map(|v| v.trigger), trigger, "{announced:#x?}");
    }
}

/// An item nobody can read isn't taken for a folder, which would skip its weighing: neither wall
/// lets it by.
#[test]
fn an_item_that_cant_be_read_is_never_handed_to_the_shell() {
    let dir = TestDir::new("recycle_unread");
    let gone = shell_spelling(&dir.join("gone.txt")).unwrap();

    assert_eq!(bin::verdict(&gone), Bin::Unread);
    assert_eq!(weigh_and_recycle(&gone).err(), Some(Stopped::Unread));
    assert_eq!(
        shell::announce(&gone, &[RECYCLE]).1.map(|v| v.trigger),
        Some(VetoTrigger::NoLongerFits(Bin::Unread))
    );
}

/// A file that outgrew the bin after it was weighed is announced as a recycle all the same, and
/// the Shell would delete it for good: the sink weighs it once more. Thirty limits long, so it's
/// past the one another test's first recycle writes too.
#[test]
#[expect(clippy::print_stderr, reason = "a skip says why")]
fn the_sink_stops_a_file_that_outgrew_the_bin_since_it_was_weighed() {
    let dir = TestDir::new("recycle_outgrown");
    let file = dir.join("growing.bin");
    fs::write(&file, "head").unwrap();
    let plain = shell_spelling(&file).unwrap();
    assert_eq!(bin::verdict(&plain), Bin::Takes, "it fits when it's weighed");
    let past_any_limit = bin::limit_of(&plain).unwrap() * 30;
    if !sparse_of_len(&file, past_any_limit) {
        eprintln!("{SKIP_MARKER}this volume can't hold a sparse file");
        return;
    }

    let (let_through, veto) = shell::announce(&plain, &[RECYCLE]);

    assert_eq!(let_through, [false]);
    assert_eq!(veto.map(|v| v.trigger), Some(VetoTrigger::NoLongerFits(Bin::PastLimit)));
}

/// Marks `file` sparse (`fsutil`) and stretches it to `len` bytes, which takes no disk
/// space; `false` when the volume can't (then the caller skips).
fn sparse_of_len(file: &Path, len: u64) -> bool {
    let marked = std::process::Command::new("fsutil")
        .args(["sparse", "setflag"])
        .arg(file)
        .output()
        .is_ok_and(|out| out.status.success());
    marked
        && fs::OpenOptions::new()
            .write(true)
            .open(file)
            .and_then(|f| f.set_len(len))
            .is_ok()
}

const MIB: u64 = 1 << 20;

/// A sparse file of `len` bytes at `dir\name` (no disk space taken), or `None` when the
/// volume can't hold one (then the caller skips).
fn sparse_file(dir: &Path, name: &str, len: u64) -> Option<PathBuf> {
    let file = dir.join(name);
    fs::write(&file, "head").unwrap();
    sparse_of_len(&file, len).then_some(file)
}

/// The Recycle Bin limit of the drive `dir` sits on, as `bin.rs` reads it. Recycles a file first:
/// Windows writes the limit at a drive's first recycle, and it's twice what `bin.rs` takes before
/// that, so another test's first recycle would otherwise move the line under this one.
fn bin_limit(dir: &Path) -> u64 {
    let settles = dir.join("settles-the-limit.txt");
    fs::write(&settles, "x").unwrap();
    drop(recycled(&settles));
    bin::limit_of(&PathBuf::from(dir.to_string_lossy().replace('/', "\\"))).expect("a fixed drive has a bin limit")
}

/// A file past the bin's limit is one the Shell announces as a recycle and then deletes
/// for good with no word under `FOF_NO_UI`, out of the sink's sight: `bin.rs` weighs it
/// first, and it stays. A sparse file stands in for a big one.
#[test]
#[expect(clippy::print_stderr, reason = "a skip says why")]
fn a_file_past_the_recycle_bins_limit_is_refused_and_kept() {
    let dir = TestDir::new("recycle_too_big");
    let len = bin_limit(&dir) + MIB;
    let Some(file) = sparse_file(&dir, "huge.bin", len) else {
        eprintln!("{SKIP_MARKER}this volume can't hold a sparse file");
        return;
    };

    let result = move_to_trash_sync(&file);
    // If the bin took it after all, take it back out before the assertion fails.
    let _landed = match &result {
        Ok(Some(landed)) => Some(InBin(landed.clone())),
        _ => None,
    };

    assert_refused_as(TrashRefusalKind::PastBinLimit, &result);
    assert_eq!(fs::metadata(&file).unwrap().len(), len, "never deleted for good");
}

/// The other side of the line: a file right at the bin's limit still recycles.
#[test]
#[expect(clippy::print_stderr, reason = "a skip says why")]
fn a_file_at_the_recycle_bins_limit_recycles() {
    let dir = TestDir::new("recycle_at_limit");
    let Some(file) = sparse_file(&dir, "big.bin", bin_limit(&dir)) else {
        eprintln!("{SKIP_MARKER}this volume can't hold a sparse file");
        return;
    };

    let _landed = recycled(&file);

    assert!(fs::symlink_metadata(&file).is_err());
}

/// A folder whose files each fit the bin but together don't can't move whole, so the
/// Shell falls back to its children, announcing them for good: the sink vetoes the first,
/// and every file stays.
#[test]
#[expect(clippy::print_stderr, reason = "a skip says why")]
fn a_folder_past_the_recycle_bins_limit_is_refused_whole() {
    let dir = TestDir::new("recycle_too_big_folder");
    let folder = dir.join("archive");
    fs::create_dir(&folder).unwrap();
    let each = bin_limit(&dir) / 5 * 3;
    let (Some(a), Some(b)) = (sparse_file(&folder, "a.bin", each), sparse_file(&folder, "b.bin", each)) else {
        eprintln!("{SKIP_MARKER}this volume can't hold a sparse file");
        return;
    };

    let result = move_to_trash_sync(&folder);
    let _landed = match &result {
        Ok(Some(landed)) => Some(InBin(landed.clone())),
        _ => None,
    };

    assert_refused_as(TrashRefusalKind::PastBinLimit, &result);
    assert_eq!(fs::metadata(&a).unwrap().len(), each);
    assert_eq!(fs::metadata(&b).unwrap().len(), each);
}

/// A folder with one file another program holds open can't move as one: the trash
/// refuses and every file inside stays, the free ones too.
#[test]
fn a_folder_with_a_file_held_open_inside_is_refused_whole() {
    let dir = TestDir::new("recycle_folder_in_use");
    let folder = dir.join("project");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("free.txt"), "free").unwrap();
    let held_path = folder.join("held.txt");
    fs::write(&held_path, "held").unwrap();
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&held_path)
        .unwrap();

    let result = move_to_trash_sync(&folder);
    let _landed = match &result {
        Ok(Some(landed)) => Some(InBin(landed.clone())),
        _ => None,
    };
    drop(held);

    assert!(matches!(result, Err(MutationError::TrashRefused { .. })), "{result:?}");
    assert_eq!(fs::read_to_string(folder.join("free.txt")).unwrap(), "free");
    assert_eq!(fs::read_to_string(&held_path).unwrap(), "held");
}

/// A junction recycles as the link: its target's files stay where they are.
#[test]
#[expect(clippy::print_stderr, reason = "a skip says why")]
fn a_junction_recycles_as_the_link_and_keeps_its_target() {
    let dir = TestDir::new("recycle_junction");
    let target = dir.join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("keep.txt"), "keep").unwrap();
    let link = dir.join("link");
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(&target)
        .output()
        .is_ok_and(|out| out.status.success());
    if !made {
        eprintln!("{SKIP_MARKER}couldn't make a junction here");
        return;
    }

    let landed = recycled(&link);

    assert!(fs::symlink_metadata(&link).is_err(), "the link is gone");
    assert_eq!(
        fs::read_to_string(target.join("keep.txt")).unwrap(),
        "keep",
        "its target stays"
    );
    drop(landed);
    assert_eq!(
        fs::read_to_string(target.join("keep.txt")).unwrap(),
        "keep",
        "and the guard's cleanup took only the link"
    );
}

#[test]
fn a_restore_renames_the_item_back_and_forgets_its_record() {
    let dir = TestDir::new("recycle_restore");
    let file = dir.join("back.txt");
    fs::write(&file, "back").unwrap();
    let landed = recycled(&file);
    let record = recycle_record_of(&landed.0).unwrap();

    fs::rename(&landed.0, &file).unwrap();
    forget_restored(&landed.0);

    assert_eq!(fs::read_to_string(&file).unwrap(), "back");
    assert!(!record.exists(), "the Recycle Bin no longer lists it");
}

#[test]
fn only_a_recycle_bin_item_has_a_record() {
    assert_eq!(
        recycle_record_of(Path::new(r"C:\$Recycle.Bin\S-1-5-21-1\$RAB12CD.txt")),
        Some(PathBuf::from(r"C:\$Recycle.Bin\S-1-5-21-1\$IAB12CD.txt"))
    );
    assert_eq!(
        recycle_record_of(Path::new("D:/$RECYCLE.BIN/S-1-5-21-1/$RXY")),
        Some(PathBuf::from("D:/$RECYCLE.BIN/S-1-5-21-1").join("$IXY")),
        "either spelling, any case"
    );
    assert_eq!(
        recycle_record_of(Path::new(r"C:\Users\test_user_1\$Rnot-a-bin.txt")),
        None
    );
    assert_eq!(
        recycle_record_of(Path::new(r"C:\$Recycle.Bin\S-1-5-21-1\$IAB12CD.txt")),
        None
    );
}

#[test]
fn the_shells_codes_read_as_reasons() {
    use windows::Win32::Foundation::{E_ACCESSDENIED, E_FAIL};
    use windows::core::HRESULT;

    assert_eq!(refusal_kind_of(HRESULT::from_win32(32)), TrashRefusalKind::InUse);
    assert_eq!(refusal_kind_of(HRESULT::from_win32(33)), TrashRefusalKind::InUse);
    assert_eq!(refusal_kind_of(E_ACCESSDENIED), TrashRefusalKind::NotPermitted);
    assert_eq!(refusal_kind_of(E_FAIL), TrashRefusalKind::Other);
}

/// On a drive whose bin is damaged, a file and a folder stay, and the Shell isn't asked: it would
/// open a dialog of its own, with "Yes" to emptying the whole bin as the default, and wait.
#[test]
fn a_damaged_bin_is_refused_before_the_shell_can_ask_about_it() {
    use cmdr_fs::testing::detachable_disk::DetachableDisk;

    let Some(disk) = DetachableDisk::attach_or_skip() else {
        return;
    };
    let root = disk.root();
    fs::write(root.join("$RECYCLE.BIN"), "not a folder").unwrap();
    let file = root.join("note.txt");
    fs::write(&file, "keep me").unwrap();
    let folder = root.join("trip");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("photo.jpg"), "keep me too").unwrap();

    for item in [&file, &folder] {
        assert_eq!(bin::verdict(item), Bin::Damaged, "{}", item.display());
        assert_refused_as(TrashRefusalKind::BinRefused, &move_to_trash_sync(item));
    }

    assert_eq!(fs::read_to_string(&file).unwrap(), "keep me");
    assert_eq!(fs::read_to_string(folder.join("photo.jpg")).unwrap(), "keep me too");
}
