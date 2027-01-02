//! Naming a panic's frames without `std::backtrace`: a stripped app's symbol file, and a binary an
//! update replaced. Against this test binary, whose image is the running one.

use std::fs::File;

use cmdr_symbols::HEADER_LEN;

use super::MainImage;
use super::imp::{frames_std_cannot_name_from, name_frames};

const CPU_TYPE_X86_64: u32 = 0x0100_0007;
const CPU_TYPE_ARM64: u32 = 0x0100_000c;

/// A thin 64-bit image: a header, then one `LC_UUID` command carrying `uuid`.
fn thin_image(cputype: u32, uuid: [u8; 16]) -> Vec<u8> {
    let mut image = Vec::new();
    for field in [0xfeed_facf_u32, cputype, 0, 2, 1, 24, 0, 0] {
        image.extend_from_slice(&field.to_le_bytes());
    }
    image.extend_from_slice(&0x1b_u32.to_le_bytes());
    image.extend_from_slice(&24_u32.to_le_bytes());
    image.extend_from_slice(&uuid);
    image
}

fn running_image() -> &'static [u8] {
    unsafe extern "C" {
        fn _dyld_get_image_header(image_index: u32) -> *const libc::c_void;
    }
    // SAFETY: index 0 is the always-loaded main executable (this test binary), whose header and
    // load commands dyld maps contiguously for the process's life.
    unsafe {
        let header = _dyld_get_image_header(0).cast::<u8>();
        let head = std::slice::from_raw_parts(header, HEADER_LEN);
        let len = HEADER_LEN + cmdr_symbols::header(head).expect("a 64-bit mach header").sizeofcmds as usize;
        std::slice::from_raw_parts(header, len)
    }
}

#[test]
fn the_running_test_binary_matches_its_file_on_disk() {
    let image = running_image();
    let cputype = cmdr_symbols::header(image).expect("header").cputype;
    let running = cmdr_symbols::image_uuid(image).expect("the linker always writes LC_UUID");
    let exe = std::env::current_exe().expect("current exe");
    assert_eq!(cmdr_symbols::uuid_on_disk(&exe, cputype), Some(running));
    // So the panic hook keeps `std::backtrace`'s names.
    assert_eq!(super::frames_std_cannot_name(), None);
}

#[inline(never)]
fn a_function_the_symbol_table_must_name() -> usize {
    std::hint::black_box(42)
}

#[test]
fn the_in_memory_symbol_table_names_our_own_functions() {
    // SAFETY: the main executable's header, which dyld never unloads.
    let table = unsafe { cmdr_symbols::symbol_table_in_memory(running_image()) }.expect("a symbol table");
    let start = a_function_the_symbol_table_must_name as *const () as u64;
    // A return address points just past a call, so anywhere inside the function past its first byte.
    let name = table.name(start + 4).expect("a name");
    assert!(
        name.ends_with("macos_test::a_function_the_symbol_table_must_name"),
        "got {name}"
    );
}

#[test]
fn a_replaced_binary_on_disk_reads_a_different_uuid() {
    let dir = crate::test_support::TestDir::new("macho-replaced-binary");
    let path = dir.join("Cmdr");
    std::fs::write(&path, thin_image(CPU_TYPE_ARM64, [1; 16])).expect("write image");
    assert_eq!(cmdr_symbols::uuid_on_disk(&path, CPU_TYPE_ARM64), Some([1; 16]));
    assert_eq!(cmdr_symbols::uuid_on_disk(&path, CPU_TYPE_X86_64), None);

    // A 32-bit fat header, big-endian, listing each slice's CPU and offset.
    let mut universal = Vec::new();
    for field in [0xcafe_babe_u32, 2] {
        universal.extend_from_slice(&field.to_be_bytes());
    }
    for (cputype, offset) in [(CPU_TYPE_X86_64, 0x100), (CPU_TYPE_ARM64, 0x200)] {
        for field in [cputype, 0, offset, 0x1000, 14] {
            universal.extend_from_slice(&field.to_be_bytes());
        }
    }
    universal.resize(0x100, 0);
    universal.extend(thin_image(CPU_TYPE_X86_64, [2; 16]));
    universal.resize(0x200, 0);
    universal.extend(thin_image(CPU_TYPE_ARM64, [3; 16]));
    std::fs::write(&path, universal).expect("write universal image");
    assert_eq!(cmdr_symbols::uuid_on_disk(&path, CPU_TYPE_ARM64), Some([3; 16]));
    assert_eq!(cmdr_symbols::uuid_on_disk(&dir.join("gone"), CPU_TYPE_ARM64), None);
}

#[test]
fn a_frame_without_a_name_keeps_its_offset_and_a_system_one_gets_the_librarys_name() {
    let image = MainImage {
        name: "Cmdr",
        base: 0x1_0000_0000,
        size: 0x1000,
    };
    let frames = name_frames(
        &[0x1_0000_0040, 0x1_0000_0080, 0x7fff_0000_1000, 0x7fff_0000_2000],
        &image,
        vec![Some("cmdr_lib::run".to_string()), None, None, None],
        |address| (address == 0x7fff_0000_1000).then(|| "abort".to_string()),
    );
    assert_eq!(frames, ["cmdr_lib::run", "Cmdr+0x80", "abort", "0x00007fff00002000"]);
}

fn running_uuid() -> [u8; 16] {
    cmdr_symbols::image_uuid(running_image()).expect("the linker always writes LC_UUID")
}

/// A symbol file for the running test binary that calls every one of our functions `name`: writing
/// the real one takes a debug build's encoder far past the test cap. What a real file says is
/// `cmdr-write-symbols`' own check, on every function.
fn symbol_file(dir: &crate::test_support::TestDir, uuid: [u8; 16], name: &str) -> File {
    let bytes = cmdr_symbols::encode(uuid, u32::MAX, &[(0, name.to_string())]).expect("encodes");
    let path = dir.join("test.cmdrsym");
    std::fs::write(&path, bytes).expect("write the symbol file");
    File::open(path).expect("open the symbol file")
}

/// A shipped app: the executable on disk is this image, and the names come from the symbol file.
#[test]
fn a_builds_own_symbol_file_names_its_frames() {
    let dir = crate::test_support::TestDir::new("symbol-file");
    let symbols = symbol_file(&dir, running_uuid(), "cmdr_lib::from_the_symbol_file");
    let exe = std::env::current_exe().expect("current exe");

    let frames = frames_std_cannot_name_from(Some(&exe), Some(&symbols)).expect("the symbol file matches");
    assert_eq!(
        frames.first().map(String::as_str),
        Some("cmdr_lib::from_the_symbol_file")
    );
    // The thread's entry is the system's, which no symbol file of ours names.
    assert!(
        frames.iter().any(|frame| frame != "cmdr_lib::from_the_symbol_file"),
        "{frames:?}"
    );
}

/// The updater puts a new bundle, symbol file included, where the running app's was. The handle
/// opened at launch still reads the old one.
#[test]
fn a_symbol_file_opened_at_launch_survives_an_update() {
    let dir = crate::test_support::TestDir::new("symbol-file-update");
    let symbols = symbol_file(&dir, running_uuid(), "cmdr_lib::before_the_update");
    std::fs::remove_file(dir.join("test.cmdrsym")).expect("remove the old one");
    let _new = symbol_file(&dir, [1; 16], "cmdr_lib::after_the_update");

    let frames = frames_std_cannot_name_from(None, Some(&symbols)).expect("the file on disk is unknown");
    assert_eq!(frames.first().map(String::as_str), Some("cmdr_lib::before_the_update"));
}

#[test]
fn another_builds_symbol_file_is_ignored() {
    let dir = crate::test_support::TestDir::new("symbol-file-other");
    let symbols = symbol_file(&dir, [1; 16], "cmdr_lib::wrong");
    let exe = std::env::current_exe().expect("current exe");
    assert_eq!(
        frames_std_cannot_name_from(Some(&exe), Some(&symbols)),
        None,
        "`std` names this one"
    );
}

/// The way CRASH-6AUVK happened: the file on disk holds another build (an update replaced it), and
/// the running image still names its own frames. `std::backtrace` would read the new file.
///
/// In-process, through the path seam: launching a copy of this test binary to replace its own file
/// cost 3–5 s of macOS first-launch assessment of a never-seen 0.5 GB executable, which crossed
/// nextest's 8 s cap under load. `the_running_test_binary_matches_its_file_on_disk` covers the
/// `current_exe` wiring.
#[test]
fn a_binary_replaced_while_running_still_names_its_own_frames() {
    const TEST_PATH: &str =
        "own_frames::platform::macos_test::a_binary_replaced_while_running_still_names_its_own_frames";

    let cputype = cmdr_symbols::header(running_image()).expect("header").cputype;
    let dir = crate::test_support::TestDir::new("macho-stale-image");
    let update = dir.join("Cmdr");
    std::fs::write(&update, thin_image(cputype, [5; 16])).expect("write the update");

    let frames = frames_std_cannot_name_from(Some(&update), None)
        .expect("the file on disk is no longer this image")
        .join("\n");
    // First, with nothing of the walk itself above it: the server groups a panic by its first
    // `cmdr_lib::` frame, so a leading `own_frames` frame put every stripped panic in one group.
    assert!(
        frames.lines().next().is_some_and(|frame| frame.contains(TEST_PATH)),
        "the stack starts at whoever asked:\n{frames}"
    );
}
