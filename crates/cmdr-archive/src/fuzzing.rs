//! Entry points for the fuzz targets in `fuzz/` (repo root), thin wrappers over
//! the reading core's crate-private parsers. Compiled only with the `fuzzing`
//! feature, which no shipped build turns on.

/// The RAR 5 header and RAR 4 block parsers and the header walk over `data`,
/// which may start with either signature (RAR 4 blocks follow its signature) or
/// straight at a RAR 5 header.
pub fn rar_headers(data: &[u8]) {
    crate::read::fuzz_rar_headers(data);
}

/// A disk image over `data`, which may also be a bare volume with no image around it:
/// its container, its check, its tree, and every item in it.
pub fn disk_image(data: &[u8]) {
    crate::read::fuzz_disk_image(data);
}

/// An installer package out of `data`: the text of its contents list, a zero byte, then the
/// bytes its files are in. In a whole one the list is packed under a checksum, so a changed
/// byte would hardly ever reach the parsers behind it.
pub fn package(data: &[u8]) -> Vec<u8> {
    crate::read::fuzz_package(data)
}

/// Makes RAR key derivation cheap for the rest of the process, so a target that
/// passes a password fuzzes header decryption at a useful rate: real keys,
/// memoized across operations, and a RAR 5 cost past 2^15 refused `TooLarge`.
/// What a derivation answers doesn't change. `read/rar/fuzz_kdf.rs`.
pub fn cheap_rar_kdf() {
    crate::read::enable_fuzz_rar_kdf();
}
