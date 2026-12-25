//! The stale-binary check's Mach-O reading, against this test binary and hand-built headers.

use super::macho::{self, HEADER_LEN};
use super::symbolicate::MainImage;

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

/// A 32-bit fat header listing `slices` as `(cputype, offset)`.
fn fat_header(slices: &[(u32, u32)]) -> Vec<u8> {
    let mut head = Vec::new();
    head.extend_from_slice(&0xcafe_babe_u32.to_be_bytes());
    head.extend_from_slice(&(slices.len() as u32).to_be_bytes());
    for &(cputype, offset) in slices {
        for field in [cputype, 0, offset, 0x1000, 14] {
            head.extend_from_slice(&field.to_be_bytes());
        }
    }
    head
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
        let len = HEADER_LEN + macho::header(head).expect("a 64-bit mach header").sizeofcmds as usize;
        std::slice::from_raw_parts(header, len)
    }
}

#[test]
fn the_running_test_binary_matches_its_file_on_disk() {
    let image = running_image();
    let cputype = macho::header(image).expect("header").cputype;
    let running = macho::image_uuid(image).expect("the linker always writes LC_UUID");
    let exe = std::env::current_exe().expect("current exe");
    assert_eq!(macho::uuid_on_disk(&exe, cputype), Some(running));
    // So the panic hook keeps `std::backtrace`'s names.
    assert_eq!(super::stale_image_frames(), None);
}

#[inline(never)]
fn a_function_the_symbol_table_must_name() -> usize {
    std::hint::black_box(42)
}

#[test]
fn the_in_memory_symbol_table_names_our_own_functions() {
    // SAFETY: the main executable's header, which dyld never unloads.
    let table = unsafe { macho::symbol_table_in_memory(running_image()) }.expect("a symbol table");
    let start = a_function_the_symbol_table_must_name as *const () as u64;
    // A return address points just past a call, so anywhere inside the function past its first byte.
    let name = table.name(start + 4).expect("a name");
    assert!(
        name.ends_with("macho_tests::a_function_the_symbol_table_must_name"),
        "got {name}"
    );
}

#[test]
fn a_universal_binary_finds_the_slice_for_its_cpu() {
    let head = fat_header(&[(CPU_TYPE_X86_64, 0x4000), (CPU_TYPE_ARM64, 0x8000)]);
    assert_eq!(macho::slice_offset(&head, CPU_TYPE_ARM64), Some(0x8000));
    assert_eq!(macho::slice_offset(&head, CPU_TYPE_X86_64), Some(0x4000));
    assert_eq!(macho::slice_offset(&head, 0x0100_0099), None);
}

#[test]
fn a_thin_binary_starts_at_zero_and_garbage_is_nothing() {
    assert_eq!(
        macho::slice_offset(&thin_image(CPU_TYPE_ARM64, [7; 16]), CPU_TYPE_ARM64),
        Some(0)
    );
    assert_eq!(macho::slice_offset(b"#!/bin/sh\n", CPU_TYPE_ARM64), None);
    assert_eq!(macho::slice_offset(&[], CPU_TYPE_ARM64), None);
}

#[test]
fn truncated_headers_read_as_nothing_instead_of_panicking() {
    let image = thin_image(CPU_TYPE_ARM64, [9; 16]);
    for len in 0..image.len() {
        assert_eq!(macho::image_uuid(&image[..len]), None, "cut at {len}");
    }
    let fat = fat_header(&[(CPU_TYPE_X86_64, 0x4000), (CPU_TYPE_ARM64, 0x8000)]);
    for len in 0..fat.len() - 4 {
        let _ = macho::slice_offset(&fat[..len], CPU_TYPE_ARM64);
    }
}

#[test]
fn a_replaced_binary_on_disk_reads_a_different_uuid() {
    let dir = crate::test_support::TestDir::new("macho-replaced-binary");
    let path = dir.join("Cmdr");
    std::fs::write(&path, thin_image(CPU_TYPE_ARM64, [1; 16])).expect("write image");
    assert_eq!(macho::uuid_on_disk(&path, CPU_TYPE_ARM64), Some([1; 16]));
    assert_eq!(macho::uuid_on_disk(&path, CPU_TYPE_X86_64), None);

    let mut universal = fat_header(&[(CPU_TYPE_X86_64, 0x100), (CPU_TYPE_ARM64, 0x200)]);
    universal.resize(0x100, 0);
    universal.extend(thin_image(CPU_TYPE_X86_64, [2; 16]));
    universal.resize(0x200, 0);
    universal.extend(thin_image(CPU_TYPE_ARM64, [3; 16]));
    std::fs::write(&path, universal).expect("write universal image");
    assert_eq!(macho::uuid_on_disk(&path, CPU_TYPE_ARM64), Some([3; 16]));
    assert_eq!(macho::uuid_on_disk(&dir.join("gone"), CPU_TYPE_ARM64), None);
}

#[test]
fn frames_without_a_name_render_like_the_signal_path() {
    let image = MainImage {
        name: "Cmdr",
        base: 0x1_0000_0000,
        size: 0x1000,
    };
    let frames = macho::name_frames(&[0x1_0000_0040, 0x7fff_0000_1000], &image, None);
    assert_eq!(frames, ["Cmdr+0x40", "0x00007fff00001000"]);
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
        "crash_reporter::platform::macho_tests::a_binary_replaced_while_running_still_names_its_own_frames";

    let cputype = macho::header(running_image()).expect("header").cputype;
    let dir = crate::test_support::TestDir::new("macho-stale-image");
    let update = dir.join("Cmdr");
    std::fs::write(&update, thin_image(cputype, [5; 16])).expect("write the update");

    let frames = super::imp::stale_image_frames_against(Some(&update))
        .expect("the file on disk is no longer this image")
        .join("\n");
    assert!(
        frames
            .lines()
            .any(|frame| frame == "cmdr_lib::crash_reporter::platform::imp::stale_image_frames_against"),
        "the walk names its own capture from the running image:\n{frames}"
    );
    assert!(
        frames.lines().any(|frame| frame.contains(TEST_PATH)),
        "and the test that called it:\n{frames}"
    );
}
