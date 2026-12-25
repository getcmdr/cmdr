//! The rule over a stand-in, since only a cloud provider can make a stub, and the system's own
//! answers over ordinary files.

use std::cell::RefCell;
use std::io::Cursor;
use std::sync::Mutex;

use super::*;

impl DeviceFile for Cursor<Vec<u8>> {
    fn size(&self) -> io::Result<u64> {
        Ok(self.get_ref().len() as u64)
    }
}

/// Answers `places` one ask at a time (the last one again after that), and counts the opens.
struct Fake {
    places: Mutex<Vec<BytesPlace>>,
    opens: Mutex<u32>,
}

impl Fake {
    fn answering(places: &[BytesPlace]) -> Self {
        Self {
            places: Mutex::new(places.iter().rev().copied().collect()),
            opens: Mutex::new(0),
        }
    }

    fn opens(&self) -> u32 {
        *self.opens.lock().expect("the count")
    }
}

impl DeviceFiles for Fake {
    fn place_of(&self, _path: &Path) -> BytesPlace {
        let mut places = self.places.lock().expect("the answers");
        if places.len() > 1 {
            places.pop().expect("more than one")
        } else {
            places[0]
        }
    }

    fn open(&self, _path: &Path) -> io::Result<Box<dyn DeviceFile>> {
        *self.opens.lock().expect("the count") += 1;
        Ok(Box::new(Cursor::new(b"picture".to_vec())))
    }
}

fn all_of(files: &dyn DeviceFiles, path: &Path) -> Result<Vec<u8>, NotRead> {
    read_on_device(files, path, |file| {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    })
}

#[test]
fn a_file_whose_bytes_are_here_is_read() {
    let files = Fake::answering(&[BytesPlace::OnDevice]);
    assert_eq!(all_of(&files, Path::new("a.png")).expect("read"), b"picture");
    assert_eq!(files.opens(), 1);
}

#[test]
fn an_online_only_file_and_one_nothing_can_tell_about_are_never_opened() {
    let online_only = Fake::answering(&[BytesPlace::OnlineOnly]);
    assert!(matches!(
        all_of(&online_only, Path::new("a.png")),
        Err(NotRead::OnlineOnly)
    ));
    assert_eq!(online_only.opens(), 0);

    let unknown = Fake::answering(&[BytesPlace::Unknown]);
    assert!(matches!(all_of(&unknown, Path::new("a.png")), Err(NotRead::Unknown)));
    assert_eq!(unknown.opens(), 0);
}

/// The race: the provider frees the file after the first ask. The second ask, with the file open,
/// catches it, so nothing is read, and a read is what downloads.
#[test]
fn a_file_freed_between_the_ask_and_the_open_is_not_read() {
    for (then, online_only) in [(BytesPlace::OnlineOnly, true), (BytesPlace::Unknown, false)] {
        let files = Fake::answering(&[BytesPlace::OnDevice, then]);
        let read = RefCell::new(false);
        let answer = read_on_device(&files, Path::new("a.png"), |_| {
            *read.borrow_mut() = true;
            Ok(())
        });
        assert!(!*read.borrow(), "the bytes left before the read");
        assert_eq!(matches!(answer, Err(NotRead::OnlineOnly)), online_only, "{answer:?}");
    }
}

/// macOS refuses the read itself (`EDEADLK`) when the file is freed under it: that's an
/// online-only file, not a damaged one.
#[test]
fn a_read_refused_because_the_bytes_left_says_online_only() {
    let freed = Fake::answering(&[BytesPlace::OnDevice, BytesPlace::OnDevice, BytesPlace::OnlineOnly]);
    let refuse = |_: &mut dyn DeviceFile| Err::<(), _>(io::Error::from(io::ErrorKind::Deadlock));
    assert!(matches!(
        read_on_device(&freed, Path::new("a.png"), refuse),
        Err(NotRead::OnlineOnly)
    ));

    let damaged = Fake::answering(&[BytesPlace::OnDevice]);
    assert!(matches!(
        read_on_device(&damaged, Path::new("a.png"), refuse),
        Err(NotRead::Failed(_))
    ));
}

#[test]
fn the_system_reads_an_ordinary_file_and_cant_place_a_missing_one() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let file = dir.path().join("photo.png");
    std::fs::write(&file, b"\x89PNG").expect("a plain file");

    assert_eq!(SystemFiles.place_of(&file), BytesPlace::OnDevice);
    assert_eq!(all_of(&SystemFiles, &file).expect("read"), b"\x89PNG");
    assert_eq!(
        read_on_device(&SystemFiles, &file, |open| open.size()).expect("sized"),
        4
    );
    let gone = dir.path().join("gone.png");
    assert_eq!(SystemFiles.place_of(&gone), BytesPlace::Unknown);
    assert!(matches!(all_of(&SystemFiles, &gone), Err(NotRead::Unknown)));
}

/// A read follows a link, so the answer is about the file it leads to.
#[cfg(unix)] // Making a symlink needs a privilege on Windows.
#[test]
fn a_link_is_asked_about_where_it_leads() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let file = dir.path().join("photo.png");
    std::fs::write(&file, b"x").expect("a plain file");
    let link = dir.path().join("link.png");
    std::os::unix::fs::symlink(&file, &link).expect("a link");
    assert_eq!(SystemFiles.place_of(&link), BytesPlace::OnDevice);

    let dangling = dir.path().join("dangling.png");
    std::os::unix::fs::symlink(dir.path().join("gone.png"), &dangling).expect("a link");
    assert_eq!(SystemFiles.place_of(&dangling), BytesPlace::Unknown);
}

/// The policy belongs to the thread, and other work runs there next, so it ends with the file.
#[cfg(target_os = "macos")]
#[test]
fn downloads_are_off_only_while_a_file_is_open() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let file = dir.path().join("photo.png");
    std::fs::write(&file, b"x").expect("a plain file");

    let before = platform::downloads_policy();
    let open = SystemFiles.open(&file).expect("opens");
    assert_eq!(platform::downloads_policy(), platform::DOWNLOADS_OFF);
    drop(open);
    assert_eq!(platform::downloads_policy(), before);
}

/// However the read ends, the thread runs somebody else's work next, and a neighbour's reads were
/// never touched.
#[cfg(target_os = "macos")]
#[test]
fn downloads_come_back_after_a_failure_and_a_panic_and_never_go_off_elsewhere() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let file = dir.path().join("photo.png");
    std::fs::write(&file, b"x").expect("a plain file");
    let before = platform::downloads_policy();
    assert_ne!(before, platform::DOWNLOADS_OFF, "or this proves nothing");

    assert!(SystemFiles.open(&dir.path().join("gone.png")).is_err());
    assert_eq!(platform::downloads_policy(), before, "after an open that failed");

    let failed = read_on_device(&SystemFiles, &file, |_| Err::<(), _>(io::Error::other("a bad read")));
    assert!(matches!(failed, Err(NotRead::Failed(_))));
    assert_eq!(platform::downloads_policy(), before, "after a read that failed");

    let panicked = std::panic::catch_unwind(|| read_on_device(&SystemFiles, &file, |_| -> io::Result<()> { panic!() }));
    assert!(panicked.is_err());
    assert_eq!(platform::downloads_policy(), before, "after a panic");

    let elsewhere = read_on_device(&SystemFiles, &file, |_| {
        // Asking about a second file while the first is open must leave them off.
        assert_eq!(SystemFiles.place_of(&file), BytesPlace::OnDevice);
        assert_eq!(platform::downloads_policy(), platform::DOWNLOADS_OFF);
        Ok(std::thread::spawn(platform::downloads_policy)
            .join()
            .expect("the neighbour"))
    });
    assert_eq!(elsewhere.expect("read"), before, "a neighbour's own policy");
}

/// A tile's read holds the file open for a moment, and the person can rename or delete it in that
/// moment (Windows refuses both over a handle that doesn't share them).
#[test]
fn a_file_being_read_can_still_be_renamed_and_deleted() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let (file, renamed) = (dir.path().join("photo.png"), dir.path().join("renamed.png"));
    std::fs::write(&file, b"picture").expect("a plain file");
    let bytes = read_on_device(&SystemFiles, &file, |open| {
        std::fs::rename(&file, &renamed)?;
        std::fs::remove_file(&renamed)?;
        let mut bytes = Vec::new();
        open.read_to_end(&mut bytes)?;
        Ok(bytes)
    });
    assert_eq!(bytes.expect("the read goes on"), b"picture");
    assert!(!renamed.exists());
}
