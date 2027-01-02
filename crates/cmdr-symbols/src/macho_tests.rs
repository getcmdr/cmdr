//! Mach-O reading against hand-built images. What needs a real running image (the in-memory half)
//! is tested in the app, `crash_reporter/platform/macho_tests.rs`.

use super::{functions_of_file, header, image_uuid, slice_offset};

const CPU_TYPE_X86_64: u32 = 0x0100_0007;
const CPU_TYPE_ARM64: u32 = 0x0100_000c;
const BASE: u64 = 0x1_0000_0000;
const TEXT_START: u64 = BASE + 0x1000;
const TEXT_LEN: u64 = 0x1000;

fn put32(out: &mut Vec<u8>, fields: &[u32]) {
    for field in fields {
        out.extend_from_slice(&field.to_le_bytes());
    }
}

fn put64(out: &mut Vec<u8>, fields: &[u64]) {
    for field in fields {
        out.extend_from_slice(&field.to_le_bytes());
    }
}

fn name16(name: &str) -> [u8; 16] {
    let mut out = [0; 16];
    out[..name.len()].copy_from_slice(name.as_bytes());
    out
}

/// A thin arm64 executable with one `__text` section and `symbols` as `(address, type, name)`.
fn executable(symbols: &[(u64, u8, &str)]) -> Vec<u8> {
    let mut strings = vec![0u8];
    let mut nlists = Vec::new();
    for &(address, n_type, name) in symbols {
        put32(&mut nlists, &[strings.len() as u32]);
        nlists.extend_from_slice(&[n_type, 1, 0, 0]);
        put64(&mut nlists, &[address]);
        strings.extend_from_slice(name.as_bytes());
        strings.push(0);
    }

    let mut commands = Vec::new();
    // LC_UUID.
    put32(&mut commands, &[0x1b, 24]);
    commands.extend_from_slice(&[9; 16]);
    // LC_SEGMENT_64 `__TEXT`, holding `__text`.
    put32(&mut commands, &[0x19, 72 + 80]);
    commands.extend_from_slice(&name16("__TEXT"));
    put64(&mut commands, &[BASE, 0x4000, 0, 0x4000]);
    put32(&mut commands, &[5, 5, 1, 0]);
    commands.extend_from_slice(&name16("__text"));
    commands.extend_from_slice(&name16("__TEXT"));
    put64(&mut commands, &[TEXT_START, TEXT_LEN]);
    put32(&mut commands, &[0x1000, 2, 0, 0, 0, 0, 0, 0]);
    // LC_SYMTAB, right behind the load commands.
    let symoff = 32 + commands.len() + 24;
    let stroff = symoff + nlists.len();
    put32(
        &mut commands,
        &[
            0x2,
            24,
            symoff as u32,
            symbols.len() as u32,
            stroff as u32,
            strings.len() as u32,
        ],
    );

    let mut file = Vec::new();
    put32(
        &mut file,
        &[0xfeed_facf, CPU_TYPE_ARM64, 0, 2, 3, commands.len() as u32, 0, 0],
    );
    file.extend(commands);
    file.extend(nlists);
    file.extend(strings);
    file
}

const LOCAL: u8 = 0x0e;
const EXPORTED: u8 = 0x0f;

#[test]
fn a_files_functions_come_out_sorted_and_demangled() {
    let file = executable(&[
        (TEXT_START + 0x200, EXPORTED, "_sqlite3_step"),
        (TEXT_START, LOCAL, "__RNvCs1234_8cmdr_lib3run"),
    ]);
    let read = functions_of_file(&file).expect("an executable");
    assert_eq!(read.uuid, [9; 16]);
    assert_eq!(read.text_end, 0x2000);
    assert_eq!(
        read.functions,
        [
            (0x1000, "cmdr_lib::run".to_string()),
            (0x1200, "sqlite3_step".to_string())
        ]
    );
}

#[test]
fn what_isnt_a_function_stays_out() {
    let file = executable(&[
        (BASE, EXPORTED, "__mh_execute_header"),
        (TEXT_START, LOCAL, "_main"),
        // A debugger's own entry, an undefined import, and data past `__text`.
        (TEXT_START + 0x10, 0x24, "_stab"),
        (0, 0x01, "_open"),
        (TEXT_START + TEXT_LEN, LOCAL, "GCC_except_table0"),
    ]);
    let read = functions_of_file(&file).expect("an executable");
    assert_eq!(read.functions, [(0x1000, "main".to_string())]);
}

#[test]
fn at_one_address_the_rust_name_wins_whatever_the_order() {
    let (marker, rust) = (
        (TEXT_START, LOCAL, "ltmp0"),
        (TEXT_START, LOCAL, "__RNvCs1234_8cmdr_lib3run"),
    );
    for symbols in [[marker, rust], [rust, marker]] {
        let read = functions_of_file(&executable(&symbols)).expect("an executable");
        assert_eq!(read.functions, [(0x1000, "cmdr_lib::run".to_string())]);
    }
}

#[test]
fn a_cut_file_reads_as_nothing_instead_of_panicking() {
    let file = executable(&[(TEXT_START, LOCAL, "_main")]);
    for len in 0..file.len() {
        assert_eq!(functions_of_file(&file[..len]), None, "cut at {len}");
    }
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

#[test]
fn a_universal_binary_finds_the_slice_for_its_cpu() {
    let head = fat_header(&[(CPU_TYPE_X86_64, 0x4000), (CPU_TYPE_ARM64, 0x8000)]);
    assert_eq!(slice_offset(&head, CPU_TYPE_ARM64), Some(0x8000));
    assert_eq!(slice_offset(&head, CPU_TYPE_X86_64), Some(0x4000));
    assert_eq!(slice_offset(&head, 0x0100_0099), None);
}

#[test]
fn a_thin_binary_starts_at_zero_and_garbage_is_nothing() {
    let thin = executable(&[]);
    assert_eq!(header(&thin).map(|header| header.cputype), Some(CPU_TYPE_ARM64));
    assert_eq!(slice_offset(&thin, CPU_TYPE_ARM64), Some(0));
    assert_eq!(slice_offset(b"#!/bin/sh\n", CPU_TYPE_ARM64), None);
    assert_eq!(slice_offset(&[], CPU_TYPE_ARM64), None);
}

#[test]
fn truncated_headers_read_as_nothing_instead_of_panicking() {
    let image = executable(&[]);
    // The UUID command is the first, 24 bytes behind the header.
    for len in 0..32 + 24 {
        assert_eq!(image_uuid(&image[..len]), None, "cut at {len}");
    }
    let fat = fat_header(&[(CPU_TYPE_X86_64, 0x4000), (CPU_TYPE_ARM64, 0x8000)]);
    for len in 0..fat.len() - 4 {
        let _ = slice_offset(&fat[..len], CPU_TYPE_ARM64);
    }
}
