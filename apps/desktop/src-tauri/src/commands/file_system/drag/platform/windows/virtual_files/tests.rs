//! The virtual drag's data object, driven through its COM interfaces as a drop target drives it,
//! against an in-memory phone. Runs on the Windows CI lane. The real Explorer drop is the ignored
//! `explorers_folder_takes_the_virtual_drop` (run it on a Windows desktop) and the manual
//! checklist in `apps/desktop/src/lib/file-explorer/drag/DETAILS.md` § Windows.

use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use windows::Win32::Foundation::{DV_E_LINDEX, HGLOBAL, S_OK};
use windows::Win32::System::Com::{
    DVASPECT_CONTENT, FORMATETC, IDataObject, IStream, STATFLAG_NONAME, STATSTG, TYMED_HGLOBAL, TYMED_ISTREAM,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::ReleaseStgMedium;
use windows::Win32::UI::Shell::{FILEDESCRIPTORW, FILEGROUPDESCRIPTORW, IDataObjectAsyncCapability};
use windows::core::Interface;

use super::super::super::virtual_offer::Resolve;
use super::super::data_object::{dropped_files, is_cmdr_drag, mark_as_cmdr_drag};
use super::object::{VirtualDataObject, contents_format, descriptor_format};
use super::{Report, Session, marshaled_object};
use crate::file_system::volume::{InMemoryVolume, Volume};
use crate::system_events::SessionCompleteEvent;
use cmdr_os_shell::platform::windows::apartment::in_apartment;

fn app(path: &str) -> AppPathBuf {
    AppPath::from_normalized(path).expect("a canonical app path").to_owned()
}

/// A phone with `/DCIM/Trip/{notes.txt, Day 1/sunset.jpg}` and `/DCIM/cover.jpg`.
fn phone() -> Arc<Resolve> {
    let volume = tauri::async_runtime::block_on(async {
        let volume = InMemoryVolume::new("Phone");
        for dir in ["/DCIM", "/DCIM/Trip", "/DCIM/Trip/Day 1"] {
            volume.create_directory(&app(dir)).await.expect("makes a folder");
        }
        for (file, bytes) in [
            ("/DCIM/cover.jpg", b"cover".as_slice()),
            ("/DCIM/Trip/notes.txt", b"notes"),
            ("/DCIM/Trip/Day 1/sunset.jpg", b"sunset bytes"),
        ] {
            volume.create_file(&app(file), bytes).await.expect("makes a file");
        }
        Arc::new(volume)
    });
    Arc::new(move |_: &AppPath| Some(Arc::clone(&volume) as Arc<dyn Volume>))
}

/// A report that keeps what it's sent.
fn recording() -> (Report, Arc<Mutex<Vec<SessionCompleteEvent>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&seen);
    let report: Report = Box::new(move |event| kept.lock().expect("not poisoned in a test").push(event));
    (report, seen)
}

fn object(items: &[&str], resolve: Arc<Resolve>, report: Report) -> IDataObject {
    let items = items.iter().map(|item| app(item)).collect();
    VirtualDataObject::new(Arc::new(Session::new(items, resolve, report))).into()
}

fn request(format: u16, tymed: i32, lindex: i32) -> FORMATETC {
    FORMATETC {
        cfFormat: format,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex,
        tymed: tymed.cast_unsigned(),
    }
}

/// The descriptors as Explorer reads them: through the SDK's packed structs.
fn descriptors(data: &IDataObject) -> Vec<(String, u32, u64)> {
    // SAFETY: `GetData` hands us an HGLOBAL medium we own; it's read while locked through the
    // SDK's own `FILEGROUPDESCRIPTORW` layout (count, then `cItems` packed descriptors), and
    // released once.
    unsafe {
        let mut medium = data
            .GetData(&request(descriptor_format(), TYMED_HGLOBAL.0, -1))
            .expect("offers descriptors");
        let block: HGLOBAL = medium.u.hGlobal;
        let group = GlobalLock(block).cast::<FILEGROUPDESCRIPTORW>();
        let count = std::ptr::addr_of!((*group).cItems).read_unaligned() as usize;
        let first = std::ptr::addr_of!((*group).fgd).cast::<FILEDESCRIPTORW>();
        let listed = (0..count)
            .map(|index| {
                let descriptor = first.add(index).read_unaligned();
                let name = descriptor.cFileName;
                let length = name.iter().position(|&unit| unit == 0).unwrap_or(name.len());
                let size = (u64::from(descriptor.nFileSizeHigh) << 32) | u64::from(descriptor.nFileSizeLow);
                (
                    String::from_utf16_lossy(&name[..length]),
                    descriptor.dwFileAttributes,
                    size,
                )
            })
            .collect();
        let _unlocked = GlobalUnlock(block);
        ReleaseStgMedium(&mut medium);
        listed
    }
}

/// Every byte of the contents stream at `index`.
fn contents(data: &IDataObject, index: i32) -> Vec<u8> {
    // SAFETY: an ISTREAM medium we own: its stream is taken (cloned) before the medium is
    // released once; `Read` writes at most `buf.len()` bytes into `buf`.
    unsafe {
        let mut medium = data
            .GetData(&request(contents_format(), TYMED_ISTREAM.0, index))
            .expect("offers the file's contents");
        let stream: IStream = (*medium.u.pstm).clone().expect("a stream");
        ReleaseStgMedium(&mut medium);
        let mut read = Vec::new();
        let mut buf = [0u8; 4];
        loop {
            let mut count = 0u32;
            let _answer = stream.Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut count));
            read.extend_from_slice(&buf[..count as usize]);
            if (count as usize) < buf.len() {
                break;
            }
        }
        read
    }
}

#[test]
fn a_folder_drag_offers_explorer_its_tree_as_relative_descriptors() {
    in_apartment(|| {
        let (report, _) = recording();
        let data = object(&["/DCIM/Trip", "/DCIM/cover.jpg"], phone(), report);
        let mut listed = descriptors(&data);
        listed.sort();
        assert_eq!(
            listed,
            vec![
                ("Trip".to_string(), 0x10, 0),
                (r"Trip\Day 1".to_string(), 0x10, 0),
                (r"Trip\Day 1\sunset.jpg".to_string(), 0x80, 12),
                (r"Trip\notes.txt".to_string(), 0x80, 5),
                ("cover.jpg".to_string(), 0x80, 5),
            ]
        );
    })
    .expect("enters an apartment");
}

#[test]
fn each_file_streams_its_own_bytes_and_a_folder_has_no_stream() {
    in_apartment(|| {
        let (report, seen) = recording();
        let data = object(&["/DCIM/Trip"], phone(), report);
        let listed = descriptors(&data);
        for (index, (name, attributes, _)) in listed.iter().enumerate() {
            let index = i32::try_from(index).expect("a small index");
            if *attributes == 0x10 {
                // SAFETY: a plain request; a refused one hands back no medium.
                let refused = unsafe { data.GetData(&request(contents_format(), TYMED_ISTREAM.0, index)) };
                assert_eq!(refused.err().map(|e| e.code()), Some(DV_E_LINDEX), "{name}");
            } else if name.ends_with("sunset.jpg") {
                assert_eq!(contents(&data, index), b"sunset bytes");
            } else {
                assert_eq!(contents(&data, index), b"notes");
            }
        }
        drop(data);
        assert!(
            seen.lock().expect("not poisoned").is_empty(),
            "a clean drop says nothing"
        );
    })
    .expect("enters an apartment");
}

#[test]
fn the_stream_reports_its_size_to_explorer() {
    in_apartment(|| {
        let (report, _) = recording();
        let data = object(&["/DCIM/cover.jpg"], phone(), report);
        // SAFETY: an ISTREAM medium we own, released once; `Stat` fills the live local.
        unsafe {
            let mut medium = data
                .GetData(&request(contents_format(), TYMED_ISTREAM.0, 0))
                .expect("offers the contents");
            let stream: IStream = (*medium.u.pstm).clone().expect("a stream");
            ReleaseStgMedium(&mut medium);
            let mut stat = STATSTG::default();
            stream.Stat(&mut stat, STATFLAG_NONAME).expect("answers Stat");
            assert_eq!(stat.cbSize, 5);
        }
    })
    .expect("enters an apartment");
}

/// Cmdr's own drop target knows it by the mark, and finds no `CF_HDROP` in it.
#[test]
fn a_virtual_drag_is_known_as_cmdrs_and_carries_no_hdrop() {
    in_apartment(|| {
        let (report, _) = recording();
        let data = object(&["/DCIM/cover.jpg"], phone(), report);
        assert!(!is_cmdr_drag(&data));
        mark_as_cmdr_drag(&data).expect("stores the mark");
        assert!(is_cmdr_drag(&data));
        assert_eq!(dropped_files(&data), None);
        // SAFETY: plain queries with well-formed requests.
        unsafe {
            assert_eq!(
                data.QueryGetData(&request(descriptor_format(), TYMED_HGLOBAL.0, -1)),
                S_OK
            );
            assert_eq!(data.QueryGetData(&request(contents_format(), TYMED_ISTREAM.0, 0)), S_OK);
        }
    })
    .expect("enters an apartment");
}

/// Explorer copies on its own thread when the source says it can, so the drag returns at the
/// drop.
#[test]
fn the_object_offers_an_asynchronous_drop() {
    in_apartment(|| {
        let (report, _) = recording();
        let data = object(&["/DCIM/cover.jpg"], phone(), report);
        let capability: IDataObjectAsyncCapability = data.cast().expect("offers async");
        // SAFETY: plain getters and setters on a live object.
        unsafe {
            assert!(capability.GetAsyncMode().expect("answers").as_bool());
            capability.StartOperation(None).expect("starts");
            assert!(capability.InOperation().expect("answers").as_bool());
            capability.EndOperation(S_OK, None, 1).expect("ends");
            assert!(!capability.InOperation().expect("answers").as_bool());
        }
    })
    .expect("enters an apartment");
}

/// An item the drop can't carry is named in Cmdr's toast once the target lets go.
#[test]
fn an_item_left_out_is_named_in_the_toast_when_the_target_lets_go() {
    in_apartment(|| {
        let (report, seen) = recording();
        let data = object(&["/DCIM/never.jpg", "/DCIM/cover.jpg"], phone(), report);
        assert_eq!(descriptors(&data).len(), 1);
        assert_eq!(contents(&data, 0), b"cover");
        drop(data);
        let seen = seen.lock().expect("not poisoned");
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].failures, vec!["never.jpg".to_string()]);
        assert_eq!(seen[0].files_succeeded, 1);
    })
    .expect("enters an apartment");
}

/// The UI thread gets a proxy, so its calls (and Explorer's) run in the MTA, not on it.
#[test]
fn the_marshaled_object_answers_through_its_proxy() {
    let (report, _) = recording();
    let session = Session::new(vec![app("/DCIM/cover.jpg")], phone(), report);
    let marshaled = std::thread::spawn(move || marshaled_object(session).expect("marshals"))
        .join()
        .expect("the MTA thread ends");
    in_apartment(|| {
        let data = marshaled.into_object().expect("unmarshals a proxy");
        mark_as_cmdr_drag(&data).expect("stores the mark through the proxy");
        assert!(is_cmdr_drag(&data));
        assert_eq!(contents(&data, 0), b"cover");
    })
    .expect("enters an apartment");
}

/// Explorer's own folder drop target takes the drop and writes the tree. Ignored: it runs the
/// Shell's copy engine, which may show UI; run it on a Windows desktop with
/// `cargo nextest run --run-ignored only explorers_folder_takes_the_virtual_drop`.
#[test]
#[ignore = "drives Explorer's copy engine, which may show UI: run on a Windows desktop"]
fn explorers_folder_takes_the_virtual_drop() {
    use windows::Win32::Foundation::POINTL;
    use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, IDropTarget};
    use windows::Win32::System::SystemServices::MK_LBUTTON;
    use windows::Win32::UI::Shell::{BHID_SFUIObject, IShellItem, SHCreateItemFromParsingName};
    use windows::core::HSTRING;

    let dir = crate::test_support::TestDir::new("virtual_drop_into_explorer");
    in_apartment(|| {
        let (report, _) = recording();
        let data = object(&["/DCIM/Trip", "/DCIM/cover.jpg"], phone(), report);
        // SAFETY: the Shell's documented way to a folder's drop target; every pointer is a live
        // local for its call.
        unsafe {
            let folder: IShellItem =
                SHCreateItemFromParsingName(&HSTRING::from(dir.as_os_str()), None).expect("names the folder");
            let target: IDropTarget = folder.BindToHandler(None, &BHID_SFUIObject).expect("a drop target");
            let mut effect = DROPEFFECT_COPY;
            target
                .DragEnter(&data, MK_LBUTTON, POINTL::default(), &mut effect)
                .expect("enters");
            assert_ne!(effect, DROPEFFECT(0), "Explorer takes the drag");
            let mut effect = DROPEFFECT_COPY;
            target
                .Drop(&data, MK_LBUTTON, POINTL::default(), &mut effect)
                .expect("drops");
        }
        let sunset = dir.join(r"Trip\Day 1\sunset.jpg");
        crate::test_support::wait_until(std::time::Duration::from_secs(30), "the tree lands", || {
            std::fs::read(&sunset).is_ok_and(|bytes| bytes == b"sunset bytes")
        });
        assert_eq!(std::fs::read(dir.join("cover.jpg")).expect("lands"), b"cover");
        assert_eq!(std::fs::read(dir.join(r"Trip\notes.txt")).expect("lands"), b"notes");
    })
    .expect("enters an apartment");
}
