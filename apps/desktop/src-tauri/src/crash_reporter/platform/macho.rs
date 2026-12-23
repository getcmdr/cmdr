//! The running main image read as Mach-O: its `LC_UUID`, the same UUID from the executable on
//! disk, and names for its addresses from its own symbol table, which dyld keeps mapped in
//! `__LINKEDIT`. All for one case: an update replaced the binary on disk while this process ran,
//! so `std::backtrace` (which reads symbols from the FILE) names every frame from the wrong build.
//! `crash_reporter/DETAILS.md` § Stale binary on disk.
//!
//! ❌ Nothing here may panic: it runs inside the panic hook. Every read is bounds-checked.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use super::symbolicate::MainImage;

const MH_MAGIC_64: u32 = 0xfeed_facf;
const FAT_MAGIC: u32 = 0xcafe_babe;
const FAT_MAGIC_64: u32 = 0xcafe_babf;
const LC_SYMTAB: u32 = 0x2;
const LC_SEGMENT_64: u32 = 0x19;
const LC_UUID: u32 = 0x1b;
pub(crate) const HEADER_LEN: usize = 32;
const NLIST_LEN: usize = 16;
const N_STAB: u8 = 0xe0;
const N_TYPE: u8 = 0x0e;
const N_SECT: u8 = 0x0e;
/// What a fat header may list before we stop believing it; real ones carry two or three.
const MAX_FAT_ARCHS: u32 = 16;
/// Load commands past this are a corrupt header, not a real binary (ours are ~10 KB).
const MAX_LOAD_COMMANDS_LEN: usize = 1 << 20;

fn bytes<const N: usize>(b: &[u8], at: usize) -> Option<[u8; N]> {
    b.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn u32_le(b: &[u8], at: usize) -> Option<u32> {
    bytes(b, at).map(u32::from_le_bytes)
}

fn u64_le(b: &[u8], at: usize) -> Option<u64> {
    bytes(b, at).map(u64::from_le_bytes)
}

fn u32_be(b: &[u8], at: usize) -> Option<u32> {
    bytes(b, at).map(u32::from_be_bytes)
}

fn u64_be(b: &[u8], at: usize) -> Option<u64> {
    bytes(b, at).map(u64::from_be_bytes)
}

/// The fields of a 64-bit mach header we need. Little-endian: every Mac we run on is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Header {
    pub cputype: u32,
    /// Byte length of the load commands that follow the header.
    pub sizeofcmds: u32,
}

pub(crate) fn header(b: &[u8]) -> Option<Header> {
    (u32_le(b, 0)? == MH_MAGIC_64).then_some(())?;
    Some(Header {
        cputype: u32_le(b, 4)?,
        sizeofcmds: u32_le(b, 20)?,
    })
}

/// The load commands of the image whose header starts `image`, as `(cmd, whole command)`.
fn load_commands(image: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    let ncmds = u32_le(image, 16).unwrap_or(0);
    let mut at = HEADER_LEN;
    (0..ncmds).map_while(move |_| {
        let cmd = u32_le(image, at)?;
        let size = usize::try_from(u32_le(image, at.checked_add(4)?)?).ok()?;
        if size < 8 {
            return None;
        }
        let end = at.checked_add(size)?;
        let body = image.get(at..end)?;
        at = end;
        Some((cmd, body))
    })
}

pub(crate) fn image_uuid(image: &[u8]) -> Option<[u8; 16]> {
    let (_, uuid) = load_commands(image).find(|(cmd, _)| *cmd == LC_UUID)?;
    bytes(uuid, 8)
}

/// Where the `cputype` image starts in a file that begins with `head`: 0 for a thin binary, the
/// slice's offset for a universal one.
pub(crate) fn slice_offset(head: &[u8], cputype: u32) -> Option<u64> {
    // `fat_arch` is 20 bytes with a 32-bit offset, `fat_arch_64` 32 bytes with a 64-bit one; both
    // start with the cputype, and the offset sits at +8.
    let wide = match u32_be(head, 0)? {
        FAT_MAGIC => false,
        FAT_MAGIC_64 => true,
        _ => return (u32_le(head, 0)? == MH_MAGIC_64).then_some(0),
    };
    let entry_len: usize = if wide { 32 } else { 20 };
    let count = u32_be(head, 4)?.min(MAX_FAT_ARCHS);
    (0..count as usize).find_map(|i| {
        let at = 8usize.checked_add(i.checked_mul(entry_len)?)?;
        (u32_be(head, at)? == cputype).then_some(())?;
        let offset_at = at.checked_add(8)?;
        if wide {
            u64_be(head, offset_at)
        } else {
            u32_be(head, offset_at).map(u64::from)
        }
    })
}

/// The `LC_UUID` of the `cputype` image in the executable at `path`, or `None` when it can't be
/// read as one (gone, unreadable, no such slice).
pub(crate) fn uuid_on_disk(path: &Path, cputype: u32) -> Option<[u8; 16]> {
    let mut file = File::open(path).ok()?;
    let mut head = Vec::new();
    (&mut file).take(4096).read_to_end(&mut head).ok()?;
    let offset = slice_offset(&head, cputype)?;
    let mut header_bytes = [0u8; HEADER_LEN];
    file.seek(SeekFrom::Start(offset)).ok()?;
    file.read_exact(&mut header_bytes).ok()?;
    let found = header(&header_bytes)?;
    if found.cputype != cputype {
        return None;
    }
    let len = HEADER_LEN.checked_add(usize::try_from(found.sizeofcmds).ok()?)?;
    if len > MAX_LOAD_COMMANDS_LEN {
        return None;
    }
    let mut image = vec![0u8; len];
    file.seek(SeekFrom::Start(offset)).ok()?;
    file.read_exact(&mut image).ok()?;
    image_uuid(&image)
}

/// A segment's name, address, and file extent.
struct Segment {
    vmaddr: u64,
    fileoff: u64,
    filesize: u64,
}

fn segment(image: &[u8], name: &[u8]) -> Option<Segment> {
    load_commands(image)
        .filter(|(cmd, _)| *cmd == LC_SEGMENT_64)
        .find_map(|(_, seg)| {
            let segname = seg.get(8..24)?;
            let len = segname.iter().position(|&c| c == 0).unwrap_or(segname.len());
            (segname.get(..len)? == name).then_some(())?;
            Some(Segment {
                vmaddr: u64_le(seg, 24)?,
                fileoff: u64_le(seg, 40)?,
                filesize: u64_le(seg, 48)?,
            })
        })
}

/// The image's defined symbols, sorted by address, with the string table to name them.
pub(crate) struct SymbolTable<'a> {
    /// Added to a symbol's address to get where it is in this process.
    slide: u64,
    /// `(address before slide, string-table offset)`.
    symbols: Vec<(u64, u32)>,
    strings: &'a [u8],
}

/// Reads the symbol table of the image whose load commands are `image`, from `__LINKEDIT` as dyld
/// mapped it. `None` when anything doesn't add up, so a caller falls back to bare offsets.
///
/// # Safety
///
/// `image` must start at a mach header that dyld loaded into this process and keeps loaded for
/// the process's life (the main executable), so its `__LINKEDIT` is mapped wherever the header's
/// own load commands and the slide put it.
pub(crate) unsafe fn symbol_table_in_memory(image: &[u8]) -> Option<SymbolTable<'static>> {
    let text = segment(image, b"__TEXT")?;
    let linkedit = segment(image, b"__LINKEDIT")?;
    let (_, symtab) = load_commands(image).find(|(cmd, _)| *cmd == LC_SYMTAB)?;
    let symoff = u64::from(u32_le(symtab, 8)?);
    let nsyms = u64::from(u32_le(symtab, 12)?);
    let stroff = u64::from(u32_le(symtab, 16)?);
    let strsize = u64::from(u32_le(symtab, 20)?);

    // `__TEXT` starts at the header, so the header's address minus its stated address is the slide.
    let slide = (image.as_ptr() as u64).wrapping_sub(text.vmaddr);
    let linkedit_end = linkedit.fileoff.checked_add(linkedit.filesize)?;
    let inside = |off: u64, len: u64| -> Option<()> {
        (off >= linkedit.fileoff && off.checked_add(len)? <= linkedit_end).then_some(())
    };
    let syms_len = nsyms.checked_mul(NLIST_LEN as u64)?;
    inside(symoff, syms_len)?;
    inside(stroff, strsize)?;
    let at = |off: u64| slide.wrapping_add(linkedit.vmaddr).wrapping_add(off - linkedit.fileoff) as *const u8;

    // SAFETY: both ranges were checked to lie inside `__LINKEDIT`'s file extent, which dyld maps
    // whole at `vmaddr + slide` for an image it keeps loaded (the caller's promise); the bytes are
    // read-only and live for the process.
    let (nlists, strings) = unsafe {
        (
            std::slice::from_raw_parts(at(symoff), usize::try_from(syms_len).ok()?),
            std::slice::from_raw_parts(at(stroff), usize::try_from(strsize).ok()?),
        )
    };

    let mut symbols: Vec<(u64, u32)> = nlists
        .as_chunks::<NLIST_LEN>()
        .0
        .iter()
        .filter_map(|nlist| {
            let n_type = *nlist.get(4)?;
            let defined = n_type & N_STAB == 0 && n_type & N_TYPE == N_SECT;
            let address = u64_le(nlist, 8)?;
            (defined && address != 0).then_some((address, u32_le(nlist, 0)?))
        })
        .collect();
    symbols.sort_unstable_by_key(|&(address, _)| address);
    Some(SymbolTable {
        slide,
        symbols,
        strings,
    })
}

impl SymbolTable<'_> {
    /// The demangled name of the function holding return address `address` (a live address in
    /// this process). Looks up `address - 1` so a call that's a function's last instruction
    /// doesn't name the next function.
    pub(crate) fn name(&self, address: u64) -> Option<String> {
        let stated = address.wrapping_sub(self.slide).checked_sub(1)?;
        let index = self
            .symbols
            .partition_point(|&(start, _)| start <= stated)
            .checked_sub(1)?;
        let &(_, strx) = self.symbols.get(index)?;
        let rest = self.strings.get(usize::try_from(strx).ok()?..)?;
        let raw = rest.get(..rest.iter().position(|&c| c == 0)?)?;
        let raw = std::str::from_utf8(raw).ok()?;
        // Mach-O prefixes every C-level name with `_`.
        let raw = raw.strip_prefix('_').unwrap_or(raw);
        Some(match rustc_demangle::try_demangle(raw) {
            Ok(demangled) => format!("{demangled:#}"),
            Err(_) => raw.to_string(),
        })
    }
}

/// One line per return address: a frame in our image by its symbol name when `table` has one,
/// else as `Cmdr+0x…`; anything else bare, as the signal path renders them.
pub(crate) fn name_frames(addresses: &[u64], image: &MainImage<'_>, table: Option<&SymbolTable<'_>>) -> Vec<String> {
    addresses
        .iter()
        .map(|&address| {
            table
                .filter(|_| image.holds(address))
                .and_then(|table| table.name(address))
                .unwrap_or_else(|| image.render(address))
        })
        .collect()
}
