//! Cabinet fixtures: the real ones other tools wrote, and a writer for the
//! shapes no tool writes on demand (Quantum, reserve areas, continuation flags,
//! hostile records).

use std::io::Write;

/// A cabinet fixture by its short name (`test-fixtures/cab/`):
///
/// - libarchive's test suite (BSD-2, its `COPYING` beside them as
///   `LICENSE-libarchive.txt`), each `test_read_format_cab_<name>.cab.uu` (or
///   `test_fuzz.cab.uu` for `fuzz`) from its main branch, 2026-11-28,
///   uudecoded: `1` (stored), `2` (MSZIP), and `3` (LZX), made by Windows'
///   `makecab` and holding `empty`, `zero` (33,000 zero bytes, two data blocks;
///   not in `1`), `dir1/file1` ([`CAB_FILE1`]), and `dir2/file2`
///   ([`CAB_FILE2`]); `fuzz` (LZX, `file`, `INSTALL`, `random`, `zero`);
///   `filename_cp932` (Shift_JIS names); `lzx_e8` and `lzx_16bit` (LZX's E8
///   translation and a 15-bit window); `skip_across_folders` (two stored
///   folders); `multi.p1` and `multi.p2` (a two-cabinet set); and the
///   regression cases `lzx_invalid_history`, `lzx_literal_control`, `lzx_oob`,
///   and `skip_malformed`.
/// - `gcab-mszip`: `gcab -c -z gcab-mszip.cab docs/readme.txt empty
///   data/lines.txt café.txt` (gcab 1.6, Homebrew, macOS 27.0, 2026-11-28, in
///   Europe/Stockholm), the files as [`CAB_GCAB_README`], empty,
///   [`cab_gcab_lines`], and `café\n`, dated 2024-01-02 03:04:06 UTC (which
///   the cabinet records as is: gcab writes the UTC wall clock, where makecab
///   writes the local one, and `gcab -l` shows it local). `lines.txt` spans four
///   MSZIP blocks; `café.txt` carries `_A_NAME_IS_UTF`.
/// - `gcab-latin1-flagged`: `gcab -c` (gcab 1.6, Linux, 2026-12-23), stored:
///   `bokmål.txt`, `bokmøl.txt`, and `español.txt`, each holding its own name in
///   UTF-8, their names raw Windows-1252 bytes that gcab flags `_A_NAME_IS_UTF`.
/// - `lcab-bokmal`, `lcab-espanol`, `lcab-portugues`, and `lcab-ubersicht`:
///   `lcab -n <name> <fixture>.cab` (lcab 1.0b12, built from Ubuntu's source
///   package, Linux, 2026-12-23), each one stored file whose name is
///   Windows-1252 bytes with no `_A_NAME_IS_UTF`, as a Western European Windows
///   PC records it: `bokmål.txt` (`norsk\n`), `español.txt` (`hispano\n`),
///   `português.txt` (`lusofono\n`), and `Übersicht.pdf` (`deutsch\n`).
/// - `lcab-cp1251` and `lcab-gbk`: the same `lcab`, over a folder and a few files
///   whose names are raw windows-1251 and GBK bytes, as a Russian and a Chinese
///   Windows PC records them, each file holding its own path in UTF-8 (Linux,
///   2026-12-23).
pub fn cab_fixture(name: &str) -> &'static [u8] {
    match name {
        "1" => include_bytes!("../../test-fixtures/cab/1.cab"),
        "2" => include_bytes!("../../test-fixtures/cab/2.cab"),
        "3" => include_bytes!("../../test-fixtures/cab/3.cab"),
        "fuzz" => include_bytes!("../../test-fixtures/cab/fuzz.cab"),
        "filename_cp932" => include_bytes!("../../test-fixtures/cab/filename_cp932.cab"),
        "lzx_e8" => include_bytes!("../../test-fixtures/cab/lzx_e8.cab"),
        "lzx_16bit" => include_bytes!("../../test-fixtures/cab/lzx_16bit.cab"),
        "lzx_invalid_history" => include_bytes!("../../test-fixtures/cab/lzx_invalid_history.cab"),
        "lzx_literal_control" => include_bytes!("../../test-fixtures/cab/lzx_literal_control.cab"),
        "lzx_oob" => include_bytes!("../../test-fixtures/cab/lzx_oob.cab"),
        "multi.p1" => include_bytes!("../../test-fixtures/cab/multi.p1.cab"),
        "multi.p2" => include_bytes!("../../test-fixtures/cab/multi.p2.cab"),
        "skip_across_folders" => include_bytes!("../../test-fixtures/cab/skip_across_folders.cab"),
        "skip_malformed" => include_bytes!("../../test-fixtures/cab/skip_malformed.cab"),
        "gcab-latin1-flagged" => include_bytes!("../../test-fixtures/cab/gcab-latin1-flagged.cab"),
        "gcab-mszip" => include_bytes!("../../test-fixtures/cab/gcab-mszip.cab"),
        "lcab-bokmal" => include_bytes!("../../test-fixtures/cab/lcab-bokmal.cab"),
        "lcab-espanol" => include_bytes!("../../test-fixtures/cab/lcab-espanol.cab"),
        "lcab-portugues" => include_bytes!("../../test-fixtures/cab/lcab-portugues.cab"),
        "lcab-cp1251" => include_bytes!("../../test-fixtures/cab/lcab-cp1251.cab"),
        "lcab-gbk" => include_bytes!("../../test-fixtures/cab/lcab-gbk.cab"),
        "lcab-ubersicht" => include_bytes!("../../test-fixtures/cab/lcab-ubersicht.cab"),
        other => panic!("no cabinet fixture named {other}"),
    }
}

/// `dir1/file1` in libarchive's cabinet fixtures (see [`cab_fixture`]).
pub const CAB_FILE1: &[u8] = b"                          file 1 contents\nhello\nhello\nhello\n";

/// `dir2/file2` in libarchive's cabinet fixtures (see [`cab_fixture`]).
pub const CAB_FILE2: &[u8] = b"                          file 2 contents\nhello\nhello\nhello\nhello\nhello\nhello\n";

/// `docs/readme.txt` in the `gcab-mszip` fixture.
pub const CAB_GCAB_README: &[u8] = b"A small text file inside a cabinet.\n";

/// `data/lines.txt` in the `gcab-mszip` fixture: `line 00001 of the cab
/// fixture\n` to line 4,000, 120,000 bytes.
pub fn cab_gcab_lines() -> Vec<u8> {
    let mut out = Vec::with_capacity(120_000);
    for line in 1..=4000 {
        let _ = writeln!(out, "line {line:05} of the cab fixture");
    }
    out
}

/// A Quantum stream (window 18) of one data block, decoding to
/// [`CAB_QUANTUM_TEXT`]: the `qtm.txt` folder of libmspack's
/// `mszip_lzx_qtm.cab` test file, as `compcol`'s `tests/quantum.rs` (MIT, 0.8.0)
/// carries it, without the `0xFF` a reader appends.
pub const CAB_QUANTUM_BLOCK: &[u8] = &[
    0xD6, 0x06, 0x69, 0x0B, 0xCB, 0x47, 0xF0, 0x2C, 0x2A, 0x3A, 0x8F, 0x2C, 0xAB, 0xBB, 0x3C, 0xB9, 0x33, 0x01, 0x8B,
    0xD8, 0x58, 0x4B, 0x7B, 0x01, 0xBA, 0x6F, 0x6D, 0x51, 0x6E, 0x3A, 0xC3, 0x67, 0x42, 0x4B, 0xEB, 0x02, 0x36, 0x43,
    0xD6, 0x66, 0x56, 0xCA, 0x9E, 0x72, 0xCC, 0x30, 0x00, 0x00,
];

/// What [`CAB_QUANTUM_BLOCK`] decodes to.
pub const CAB_QUANTUM_TEXT: &[u8] = b"If you can read this, the Quantum decompressor is working!\n";

/// A 16-block Quantum stream (window 18) decoding to [`CAB_QUANTUM_ZEROS_LEN`]
/// zero bytes: libmspack's `cve-2010-2801-qtm-flush.cab`, as `compcol`'s
/// `tests/quantum.rs` (MIT, 0.8.0) carries it, split back into its data blocks
/// at the `0xFF` bytes a reader appends (a block's own bytes hold none past its
/// first).
pub fn cab_quantum_zero_blocks() -> Vec<Vec<u8>> {
    const JOINED: &[u8] = &[
        0xFF, 0x6D, 0xDA, 0x34, 0x62, 0x1A, 0x9B, 0xA9, 0x92, 0x04, 0xD2, 0x80, 0x00, 0x20, 0xFF, 0x69, 0x33, 0x90,
        0x00, 0x06, 0x00, 0xFF, 0x62, 0x63, 0x00, 0x00, 0x60, 0xFF, 0x5D, 0x88, 0x00, 0x00, 0xC0, 0xFF, 0x69, 0x54,
        0x00, 0x01, 0x80, 0xFF, 0x63, 0x96, 0x00, 0x00, 0xC0, 0xFF, 0x6A, 0x28, 0x00, 0x01, 0x80, 0xFF, 0x64, 0xF0,
        0x00, 0x01, 0x80, 0xFF, 0x6B, 0x14, 0x00, 0x01, 0x80, 0xFF, 0x94, 0x46, 0x00, 0x00, 0xC0, 0xFF, 0xF9, 0x30,
        0x00, 0x03, 0x00, 0xFF, 0xF9, 0x8B, 0x80, 0x00, 0x30, 0xFF, 0xF3, 0x48, 0x00, 0x01, 0x80, 0xFF, 0xF8, 0xE1,
        0x00, 0x00, 0x30, 0xFF, 0xF2, 0xFA, 0x00, 0x00, 0x60, 0xFF, 0xFA, 0xCE, 0x00, 0x00, 0xC0, 0xFF,
    ];
    // The first block's own first byte is `0xFF`; every other one ends a block.
    let mut blocks = vec![Vec::new()];
    for (at, &byte) in JOINED.iter().enumerate() {
        if byte == 0xff && at > 0 {
            blocks.push(Vec::new());
        } else if let Some(block) = blocks.last_mut() {
            block.push(byte);
        }
    }
    blocks.pop();
    blocks
}

/// What [`cab_quantum_zero_blocks`] decodes to: that many zero bytes.
pub const CAB_QUANTUM_ZEROS_LEN: usize = 524_159;

/// The MS-DOS date every [`cab_archive`] file carries: 2024-01-02.
pub const CAB_FIXTURE_DOS_DATE: u16 = ((2024 - 1980) << 9) | (1 << 5) | 2;
/// The MS-DOS time every [`cab_archive`] file carries: 03:04:06.
pub const CAB_FIXTURE_DOS_TIME: u16 = (3 << 11) | (4 << 5) | (6 / 2);

/// How a [`cab_archive`] folder stores its files.
pub enum CabFixtureMethod {
    /// Stored, in blocks of up to 32 KiB.
    Stored,
    /// MSZIP, each 32 KiB block deflated on its own (no history from the block
    /// before, which a reader must still accept).
    Mszip,
    /// Data blocks as given (stored bytes and what they decode to) under any
    /// `typeCompress`, for a codec this writer can't encode or a hostile block.
    Raw {
        /// The folder's `typeCompress` field.
        type_compress: u16,
        /// Each block's stored bytes and its decoded length.
        blocks: Vec<(Vec<u8>, u16)>,
    },
}

/// One file in a [`cab_archive`] folder.
pub struct CabFixtureFile<'a> {
    /// The name's bytes, `\` (or `/`) between folders.
    pub name: &'a [u8],
    /// The file's bytes. With [`CabFixtureMethod::Raw`] only its length is used.
    pub data: &'a [u8],
    /// The CFFILE attributes (`0x80` marks a UTF-8 name).
    pub attributes: u16,
    /// The `iFolder` to record instead of the folder's own index (a
    /// continuation marker, or a folder that doesn't exist).
    pub folder_field: Option<u16>,
}

impl<'a> CabFixtureFile<'a> {
    /// A file named `name` holding `data`, archive attribute only.
    pub fn new(name: &'a str, data: &'a [u8]) -> Self {
        Self {
            name: name.as_bytes(),
            data,
            attributes: 0x20,
            folder_field: None,
        }
    }
}

/// One folder for [`cab_archive`]: its files' bytes, concatenated in order,
/// are its decoded stream.
pub struct CabFixtureFolder<'a> {
    /// How its data blocks are stored.
    pub method: CabFixtureMethod,
    /// Its files, in stream order.
    pub files: Vec<CabFixtureFile<'a>>,
}

/// The cabinet-wide choices for [`cab_archive`].
#[derive(Default)]
pub struct CabFixtureOptions {
    /// Reserve areas: the per-cabinet reserve length, and the per-folder and
    /// per-data-block ones. Each reserve holds `0xAA` bytes.
    pub reserve: Option<(u16, u8, u8)>,
    /// Write each data block's checksum (else 0, "none computed").
    pub checksums: bool,
    /// Flag a previous cabinet (and record its name and disk).
    pub previous: bool,
    /// Flag a next cabinet (and record its name and disk).
    pub next: bool,
}

/// A cabinet written from scratch: header, folders, files, then each folder's
/// data blocks, every offset computed. Checksums come from
/// [`cab_fixture_checksum`], written independently of the reader's.
pub fn cab_archive(folders: &[CabFixtureFolder<'_>], options: &CabFixtureOptions) -> Vec<u8> {
    let (header_reserve, folder_reserve, data_reserve) = options.reserve.unwrap_or((0, 0, 0));
    let mut flags = 0u16;
    if options.previous {
        flags |= 1;
    }
    if options.next {
        flags |= 2;
    }
    if options.reserve.is_some() {
        flags |= 4;
    }

    // Every folder's data blocks, as written.
    let block_sets: Vec<Vec<(Vec<u8>, u16)>> = folders.iter().map(fixture_blocks).collect();

    let mut header_tail = Vec::new();
    if options.reserve.is_some() {
        header_tail.extend_from_slice(&header_reserve.to_le_bytes());
        header_tail.push(folder_reserve);
        header_tail.push(data_reserve);
        header_tail.extend(std::iter::repeat_n(0xaa, usize::from(header_reserve)));
    }
    if options.previous {
        header_tail.extend_from_slice(b"prev.cab\0disk 1\0");
    }
    if options.next {
        header_tail.extend_from_slice(b"next.cab\0disk 3\0");
    }
    let header_len = 36 + header_tail.len();
    let folders_len = folders.len() * (8 + usize::from(folder_reserve));
    let files_offset = header_len + folders_len;
    let files_len: usize = folders
        .iter()
        .flat_map(|folder| &folder.files)
        .map(|file| 16 + file.name.len() + 1)
        .sum();
    let mut data_offset = files_offset + files_len;

    let mut folder_records = Vec::new();
    for (folder, blocks) in folders.iter().zip(&block_sets) {
        let type_compress = match &folder.method {
            CabFixtureMethod::Stored => 0,
            CabFixtureMethod::Mszip => 1,
            CabFixtureMethod::Raw { type_compress, .. } => *type_compress,
        };
        folder_records.extend_from_slice(&(data_offset as u32).to_le_bytes());
        folder_records.extend_from_slice(&(blocks.len() as u16).to_le_bytes());
        folder_records.extend_from_slice(&type_compress.to_le_bytes());
        folder_records.extend(std::iter::repeat_n(0xaa, usize::from(folder_reserve)));
        data_offset += blocks
            .iter()
            .map(|(data, _)| 8 + usize::from(data_reserve) + data.len())
            .sum::<usize>();
    }

    let mut file_records = Vec::new();
    for (index, folder) in folders.iter().enumerate() {
        let mut offset = 0u32;
        for file in &folder.files {
            file_records.extend_from_slice(&(file.data.len() as u32).to_le_bytes());
            file_records.extend_from_slice(&offset.to_le_bytes());
            file_records.extend_from_slice(&file.folder_field.unwrap_or(index as u16).to_le_bytes());
            file_records.extend_from_slice(&CAB_FIXTURE_DOS_DATE.to_le_bytes());
            file_records.extend_from_slice(&CAB_FIXTURE_DOS_TIME.to_le_bytes());
            file_records.extend_from_slice(&file.attributes.to_le_bytes());
            file_records.extend_from_slice(file.name);
            file_records.push(0);
            offset += file.data.len() as u32;
        }
    }

    let mut data_records = Vec::new();
    for blocks in &block_sets {
        for (data, uncompressed) in blocks {
            let mut header = vec![0u8; 4];
            header.extend_from_slice(&(data.len() as u16).to_le_bytes());
            header.extend_from_slice(&uncompressed.to_le_bytes());
            header.extend(std::iter::repeat_n(0xaa, usize::from(data_reserve)));
            if options.checksums {
                let sum = cab_fixture_checksum(&header[4..], data);
                header[..4].copy_from_slice(&sum.to_le_bytes());
            }
            data_records.extend_from_slice(&header);
            data_records.extend_from_slice(data);
        }
    }

    let total = files_offset + files_len + data_records.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"MSCF");
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(files_offset as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&[3, 1]);
    out.extend_from_slice(&(folders.len() as u16).to_le_bytes());
    let file_count: usize = folders.iter().map(|folder| folder.files.len()).sum();
    out.extend_from_slice(&(file_count as u16).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    // setID and iCabinet.
    out.extend_from_slice(&0x1234u16.to_le_bytes());
    out.extend_from_slice(&u16::from(options.previous).to_le_bytes());
    out.extend_from_slice(&header_tail);
    out.extend_from_slice(&folder_records);
    out.extend_from_slice(&file_records);
    out.extend_from_slice(&data_records);
    out
}

/// A folder's data blocks: its files' bytes cut into 32 KiB blocks and encoded,
/// or the raw blocks as given.
fn fixture_blocks(folder: &CabFixtureFolder<'_>) -> Vec<(Vec<u8>, u16)> {
    let stream: Vec<u8> = folder.files.iter().flat_map(|file| file.data.iter().copied()).collect();
    match &folder.method {
        CabFixtureMethod::Raw { blocks, .. } => blocks.clone(),
        CabFixtureMethod::Stored => stream
            .chunks(32 * 1024)
            .map(|chunk| (chunk.to_vec(), chunk.len() as u16))
            .collect(),
        CabFixtureMethod::Mszip => stream
            .chunks(32 * 1024)
            .map(|chunk| {
                let mut encoder = flate2::write::DeflateEncoder::new(b"CK".to_vec(), flate2::Compression::default());
                encoder.write_all(chunk).expect("deflate into memory");
                (encoder.finish().expect("deflate into memory"), chunk.len() as u16)
            })
            .collect(),
    }
}

/// A CFDATA checksum, from the spec's description: the data's bytes taken four
/// at a time as little-endian words and XORed together, the one to three left
/// over packed first-byte-highest, then the same over the header's lengths and
/// reserve (`header_tail`) seeded with that. Written byte by byte, apart from the
/// reader's word-chunked one.
pub fn cab_fixture_checksum(header_tail: &[u8], data: &[u8]) -> u32 {
    fn sum(bytes: &[u8], seed: u32) -> u32 {
        let whole = bytes.len() / 4 * 4;
        let mut acc = seed;
        for (i, &byte) in bytes[..whole].iter().enumerate() {
            acc ^= u32::from(byte) << (8 * (i % 4));
        }
        let rest = &bytes[whole..];
        for (i, &byte) in rest.iter().enumerate() {
            acc ^= u32::from(byte) << (8 * (rest.len() - 1 - i));
        }
        acc
    }
    sum(header_tail, sum(data, 0))
}
