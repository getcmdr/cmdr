//! Update archives: extracting one the way the installer does, and vetting one the way the release
//! gate does.

use std::fs;
use std::io::{self, BufRead as _, BufReader, Read};
use std::path::Path;

use lzma_rust2::XzReader;

use crate::code_signature::{CodeSignatureRefusal, verify_release_bundle};

/// Why an update archive isn't a Cmdr release the updater would install.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ArchiveRefusal {
    /// The archive couldn't be opened or unpacked.
    #[error("the archive doesn't unpack: {detail}")]
    Unreadable {
        /// What went wrong, for logs.
        detail: String,
    },
    /// The bytes aren't the compression the name promises. The installer doesn't mind, but a version
    /// that reads only gzip picks its archive by the name's promise.
    #[error("the archive isn't the {expected} its name says, so versions that only read {expected} couldn't open it")]
    WrongCompression {
        /// What the name says: `gzip` or `xz`.
        expected: &'static str,
    },
    /// The archive unpacked, but holds no `Cmdr.app/` at its top.
    #[error("the archive holds no Cmdr.app at its top")]
    NoBundle,
    /// The bundle's Apple code signature isn't Cmdr's Developer ID (the check the app runs).
    #[error("{0}, so every install would refuse it")]
    CodeSignature(CodeSignatureRefusal),
    /// The bundle's `Info.plist` names no readable version.
    #[error("the bundle's version can't be read: {detail}")]
    VersionUnreadable {
        /// What went wrong, for logs.
        detail: String,
    },
    /// The bundle names another version than the release it ships in.
    #[error("the bundle is version {found}, but this is the {expected} release")]
    WrongVersion {
        /// The version the bundle's `Info.plist` names.
        found: String,
        /// The release's version.
        expected: String,
    },
}

/// What an xz file and a gzip one start with.
const XZ_MAGIC: &[u8] = b"\xfd7zXZ\0";
const GZIP_MAGIC: &[u8] = b"\x1f\x8b";

/// The most an update may unpack to. The app is about 270 MB, so this is room to grow, and it stops
/// an archive made to fill the disk. The release gate extracts under the same limit, so an app that
/// outgrew it fails its release, never an install.
const MAX_UNPACKED_BYTES: u64 = 2 << 30;

/// The most memory decoding xz may take. The archive names its own dictionary size, up to 4 GiB; the
/// pipeline's level 9 (`scripts/macos-repack.sh`) uses 64 MiB, the most a preset does, and the
/// decoder adds about 100 KiB. ❗ Raising the pipeline's dictionary past this strands every
/// installed version: they refuse the archive.
const MAX_XZ_MEMORY_KIB: u32 = 80 << 10;

/// Extracts a `.tar.gz` or `.tar.xz` tarball into `dest_dir` with the `tar` crate, the one
/// extraction the installer uses. It drops xattrs and sets its own modes, which is why the release
/// gate extracts with it too: a bundle that verifies after the system `tar` might not after this.
///
/// The bytes say which compression it is, not a name: the caller has already verified who signed them.
pub fn extract_tarball(tarball_path: &Path, dest_dir: &Path) -> Result<(), String> {
    extract_within(tarball_path, dest_dir, MAX_UNPACKED_BYTES)
}

/// [`extract_tarball`] with the limit injected, so a test needn't unpack gigabytes.
fn extract_within(tarball_path: &Path, dest_dir: &Path, max_unpacked: u64) -> Result<(), String> {
    let file = fs::File::open(tarball_path).map_err(|e| format!("Couldn't open tarball: {e}"))?;
    let mut file = BufReader::with_capacity(1 << 16, file);
    let is_xz = file
        .fill_buf()
        .map_err(|e| format!("Couldn't read tarball: {e}"))?
        .starts_with(XZ_MAGIC);
    let unpacked: Box<dyn Read> = if is_xz {
        Box::new(XzReader::new_mem_limit(file, false, MAX_XZ_MEMORY_KIB))
    } else {
        Box::new(flate2::read::GzDecoder::new(file))
    };
    unpack(
        Bounded {
            inner: unpacked,
            left: max_unpacked,
        },
        dest_dir,
    )
    .map_err(|e| format!("Couldn't extract tarball: {e}"))
}

/// `tar::Archive::unpack` (folders last, so their modes can't get in the way of their contents),
/// with two additions: a sparse entry is refused, since its holes become bytes on disk that
/// [`Bounded`] never counts, and the stream is read to its end, since a tar says it's over before the
/// compressed stream's own checksum has been compared.
fn unpack(stream: impl Read, dest_dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dest_dir)?;
    let dest_dir = dest_dir.canonicalize()?;
    let mut archive = tar::Archive::new(stream);
    let mut folders = Vec::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        match entry.header().entry_type() {
            tar::EntryType::Directory => folders.push(entry),
            tar::EntryType::GNUSparse => {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "it holds a sparse file"));
            }
            _ => {
                entry.unpack_in(&dest_dir)?;
            }
        }
    }
    folders.sort_by(|a, b| b.path_bytes().cmp(&a.path_bytes()));
    for mut folder in folders {
        folder.unpack_in(&dest_dir)?;
    }
    io::copy(&mut archive.into_inner(), &mut io::sink())?;
    Ok(())
}

/// A reader that fails once it has handed out more than `left` bytes.
struct Bounded<R> {
    inner: R,
    left: u64,
}

impl<R: Read> Read for Bounded<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.left = self.left.checked_sub(n as u64).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::FileTooLarge,
                "it unpacks to more than an update ever holds",
            )
        })?;
        Ok(n)
    }
}

/// The version a bundle's `Info.plist` names (`CFBundleShortVersionString`). The updater's
/// rollback check and the release gate both read it here.
pub fn bundle_version(app: &Path) -> Result<String, String> {
    let info_path = app.join("Contents/Info.plist");
    let info = plist::Value::from_file(&info_path).map_err(|e| format!("Couldn't read the Info.plist: {e}"))?;
    info.as_dictionary()
        .and_then(|d| d.get("CFBundleShortVersionString"))
        .and_then(plist::Value::as_string)
        .map(str::to_owned)
        .ok_or_else(|| "The Info.plist names no version".to_string())
}

/// Refuses an archive whose bytes aren't what its name says. ❗ Xz bytes in a `.tar.gz` would pass
/// every other check, since [`extract_tarball`] reads both, and strand every version up to 0.66.
fn check_compression(tarball: &Path) -> Result<(), ArchiveRefusal> {
    let unreadable = |detail: String| ArchiveRefusal::Unreadable { detail };
    let (expected, magic) = match tarball.extension().and_then(|e| e.to_str()) {
        Some("gz") => ("gzip", GZIP_MAGIC),
        Some("xz") => ("xz", XZ_MAGIC),
        _ => return Err(unreadable("its name is neither .tar.gz nor .tar.xz".to_string())),
    };
    let mut start = Vec::new();
    fs::File::open(tarball)
        .and_then(|file| file.take(magic.len() as u64).read_to_end(&mut start))
        .map_err(|e| unreadable(format!("Couldn't read it: {e}")))?;
    if start == magic {
        Ok(())
    } else {
        Err(ArchiveRefusal::WrongCompression { expected })
    }
}

/// Refuses `tarball` unless it's the compression its name says and unpacks, with the installer's own extraction, to a `Cmdr.app`
/// code-signed by Cmdr's Developer ID that names `expected_version`.
pub fn vet_update_archive(tarball: &Path, expected_version: &str) -> Result<(), ArchiveRefusal> {
    vet_with(tarball, expected_version, &verify_release_bundle)
}

/// [`vet_update_archive`] with the code-signature check injected, so tests can reach the version
/// check with a fixture nothing can sign as Cmdr.
fn vet_with(
    tarball: &Path,
    expected_version: &str,
    code_signature: &dyn Fn(&Path) -> Result<(), CodeSignatureRefusal>,
) -> Result<(), ArchiveRefusal> {
    check_compression(tarball)?;
    let unpacked = tempfile::tempdir().map_err(|e| ArchiveRefusal::Unreadable {
        detail: format!("Couldn't make a dir to unpack into: {e}"),
    })?;
    extract_tarball(tarball, unpacked.path()).map_err(|detail| ArchiveRefusal::Unreadable { detail })?;
    let app = unpacked.path().join("Cmdr.app");
    if !app.is_dir() {
        return Err(ArchiveRefusal::NoBundle);
    }
    // First, as in the installer: until it holds, the `Info.plist` is only what the signer wrote.
    code_signature(&app).map_err(ArchiveRefusal::CodeSignature)?;
    let found = bundle_version(&app).map_err(|detail| ArchiveRefusal::VersionUnreadable { detail })?;
    if found != expected_version {
        return Err(ArchiveRefusal::WrongVersion {
            found,
            expected: expected_version.to_owned(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{ad_hoc_signed_bundle_at, tar_gz, tar_of, tar_xz, unsigned_bundle_at, xz};
    use lzma_rust2::XzOptions;
    use lzma_rust2::filter::FilterType;
    use std::path::PathBuf;

    /// An archive of a `Cmdr.app` built by `build`, the way the bundler packs one.
    fn archive_of(dir: &Path, build: impl Fn(&Path) -> PathBuf) -> PathBuf {
        let root = dir.join("root");
        build(&root.join("Cmdr.app"));
        let archive = dir.join("Cmdr.app.tar.gz");
        tar_gz(&root, &archive);
        archive
    }

    fn trusted(_: &Path) -> Result<(), CodeSignatureRefusal> {
        Ok(())
    }

    /// ❗ The gate's reason to exist: an archive the updater key could sign, but whose bundle isn't
    /// Cmdr's Developer ID build, never gets signed, since every install would refuse it.
    #[test]
    fn an_ad_hoc_signed_bundle_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let archive = archive_of(dir.path(), |app| ad_hoc_signed_bundle_at(app, "1.0.0"));
        assert_eq!(
            vet_update_archive(&archive, "1.0.0"),
            Err(ArchiveRefusal::CodeSignature(CodeSignatureRefusal::NotOurs))
        );
    }

    #[test]
    fn an_unsigned_bundle_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let archive = archive_of(dir.path(), |app| unsigned_bundle_at(app, "1.0.0"));
        assert_eq!(
            vet_update_archive(&archive, "1.0.0"),
            Err(ArchiveRefusal::CodeSignature(CodeSignatureRefusal::Unsigned))
        );
    }

    #[test]
    fn a_bundle_naming_another_version_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let archive = archive_of(dir.path(), |app| unsigned_bundle_at(app, "1.0.0"));
        assert_eq!(
            vet_with(&archive, "1.0.1", &trusted),
            Err(ArchiveRefusal::WrongVersion {
                found: "1.0.0".into(),
                expected: "1.0.1".into()
            })
        );
    }

    #[test]
    fn a_signed_bundle_naming_the_release_version_passes() {
        let dir = tempfile::tempdir().unwrap();
        let archive = archive_of(dir.path(), |app| unsigned_bundle_at(app, "1.0.0"));
        assert_eq!(vet_with(&archive, "1.0.0", &trusted), Ok(()));
    }

    /// The code signature goes first: until it holds, the `Info.plist` is only what the signer wrote.
    #[test]
    fn the_code_signature_is_checked_before_the_version() {
        let dir = tempfile::tempdir().unwrap();
        let archive = archive_of(dir.path(), |app| ad_hoc_signed_bundle_at(app, "9.9.9"));
        assert_eq!(
            vet_update_archive(&archive, "1.0.0"),
            Err(ArchiveRefusal::CodeSignature(CodeSignatureRefusal::NotOurs))
        );
    }

    #[test]
    fn an_archive_without_cmdr_app_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        unsigned_bundle_at(&root.join("Other.app"), "1.0.0");
        let archive = dir.path().join("Other.app.tar.gz");
        tar_gz(&root, &archive);
        assert_eq!(vet_with(&archive, "1.0.0", &trusted), Err(ArchiveRefusal::NoBundle));
    }

    #[test]
    fn a_file_that_isnt_an_archive_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("Cmdr.app.tar.gz");
        fs::write(&archive, "not a tarball").unwrap();
        assert_eq!(
            vet_with(&archive, "1.0.0", &trusted),
            Err(ArchiveRefusal::WrongCompression { expected: "gzip" })
        );
        fs::write(&archive, [GZIP_MAGIC, b"not a tarball"].concat()).unwrap();
        assert!(matches!(
            vet_with(&archive, "1.0.0", &trusted),
            Err(ArchiveRefusal::Unreadable { .. })
        ));
    }

    // ---- xz ----

    /// A `Cmdr.app` in both formats the release pipeline makes: (gzip, xz, the bare tar).
    fn both_formats(dir: &Path) -> (PathBuf, PathBuf, Vec<u8>) {
        let root = dir.join("root");
        unsigned_bundle_at(&root.join("Cmdr.app"), "1.0.0");
        let (gz, xz) = (dir.join("Cmdr.app.tar.gz"), dir.join("Cmdr.app.tar.xz"));
        tar_gz(&root, &gz);
        tar_xz(&root, &xz);
        (gz, xz, tar_of(&root))
    }

    /// Extracts `bytes` into a folder of its own, answering the result and the folder.
    fn extract_bytes(bytes: &[u8], max_unpacked: u64) -> (Result<(), String>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("archive");
        fs::write(&archive, bytes).unwrap();
        (extract_within(&archive, &dir.path().join("out"), max_unpacked), dir)
    }

    #[test]
    fn both_formats_unpack_to_the_same_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let (gz, xz, _) = both_formats(dir.path());
        for archive in [&gz, &xz] {
            assert_eq!(vet_with(archive, "1.0.0", &trusted), Ok(()), "{}", archive.display());
        }
        let (from_gz, from_xz) = (dir.path().join("gz"), dir.path().join("xz"));
        extract_tarball(&gz, &from_gz).unwrap();
        extract_tarball(&xz, &from_xz).unwrap();
        let diff = std::process::Command::new("diff")
            .arg("-r")
            .args([&from_gz, &from_xz])
            .output()
            .unwrap();
        assert!(diff.status.success(), "{}", String::from_utf8_lossy(&diff.stdout));
    }

    /// ❗ Xz bytes under the gzip name unpack fine here and nowhere older, so the gate refuses them.
    #[test]
    fn the_gate_refuses_an_archive_named_for_the_other_compression() {
        let dir = tempfile::tempdir().unwrap();
        let (gz, xz, _) = both_formats(dir.path());
        let swapped = dir.path().join("swapped");
        fs::rename(&gz, &swapped).unwrap();
        fs::rename(&xz, &gz).unwrap();
        fs::rename(&swapped, &xz).unwrap();
        for (archive, expected) in [(&gz, "gzip"), (&xz, "xz")] {
            assert!(extract_tarball(archive, &dir.path().join(expected)).is_ok());
            assert_eq!(
                vet_with(archive, "1.0.0", &trusted),
                Err(ArchiveRefusal::WrongCompression { expected })
            );
        }
    }

    /// Why an older version must never be offered xz: up to 0.66 it read every archive as gzip
    /// (`extract_tarball` at v0.66.0), and that read refuses this.
    #[test]
    fn a_version_that_reads_only_gzip_refuses_xz() {
        let dir = tempfile::tempdir().unwrap();
        let (gz, xz, _) = both_formats(dir.path());
        let as_0_66 = |archive: &Path, to: &str| {
            tar::Archive::new(flate2::read::GzDecoder::new(fs::File::open(archive).unwrap()))
                .unpack(dir.path().join(to))
        };
        assert!(as_0_66(&gz, "gz").is_ok());
        assert!(as_0_66(&xz, "xz").is_err());
    }

    /// Every cut, and a flipped byte anywhere, is refused: also past the tar's own end, where only
    /// the stream's checksums are left.
    #[test]
    fn a_truncated_or_corrupt_xz_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (_, archive, _) = both_formats(dir.path());
        let whole = fs::read(&archive).unwrap();
        let end = whole.len();
        for cut in [0, 5, 12, 13, end / 2, end - 40, end - 12, end - 1] {
            let (result, _) = extract_bytes(&whole[..cut], MAX_UNPACKED_BYTES);
            assert!(result.is_err(), "cut at byte {cut} of {end}");
        }
        for at in [6, 8, 14, end / 4, end / 2, end - 30, end - 10, end - 1] {
            let mut damaged = whole.clone();
            damaged[at] ^= 0x55;
            let (result, _) = extract_bytes(&damaged, MAX_UNPACKED_BYTES);
            assert!(result.is_err(), "byte {at} of {end} flipped");
        }
    }

    /// A gzip archive cut inside its checksum passed before the stream was read to its end.
    #[test]
    fn a_gzip_cut_in_its_checksum_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (gz, _, _) = both_formats(dir.path());
        let whole = fs::read(&gz).unwrap();
        assert!(extract_bytes(&whole[..whole.len() - 4], MAX_UNPACKED_BYTES).0.is_err());
    }

    /// A few KB that unpack to far more stop at the limit, whichever way the bytes hide: inside a
    /// file, after the tar's end, or in a sparse file's holes.
    #[test]
    fn a_decompression_bomb_stops_at_the_limit() {
        const LIMIT: u64 = 1 << 20;
        let file_in_tar = |kind: tar::EntryType, size: u64, data: &[u8]| {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(kind);
            header.set_size(size);
            header.set_mode(0o644);
            if kind == tar::EntryType::GNUSparse {
                // One hole of 1 GiB and no data.
                let gnu = header.as_gnu_mut().unwrap();
                gnu.sparse[0].offset.copy_from_slice(b"10000000000\0");
                gnu.sparse[0].numbytes.copy_from_slice(b"00000000000\0");
                gnu.realsize.copy_from_slice(b"10000000000\0");
            }
            let mut builder = tar::Builder::new(Vec::new());
            builder.append_data(&mut header, "Cmdr.app/zeros", data).unwrap();
            builder.into_inner().unwrap()
        };
        let zeros = vec![0u8; 3 << 20];
        let inside = file_in_tar(tar::EntryType::Regular, zeros.len() as u64, &zeros);
        let mut after = file_in_tar(tar::EntryType::Regular, 1, b"x");
        after.extend(&zeros);
        for (name, tar) in [("inside a file", inside), ("after the tar's end", after)] {
            let bomb = xz(&tar, XzOptions::with_preset(1));
            assert!(
                bomb.len() < 64 << 10,
                "{name}: {} bytes isn't much of a bomb",
                bomb.len()
            );
            let (result, out) = extract_bytes(&bomb, LIMIT);
            assert!(result.is_err(), "{name}");
            let written = fs::metadata(out.path().join("out/Cmdr.app/zeros")).map_or(0, |m| m.len());
            assert!(written <= LIMIT, "{name}: wrote {written} to the disk");
        }
        let sparse = xz(
            &file_in_tar(tar::EntryType::GNUSparse, 0, b""),
            XzOptions::with_preset(6),
        );
        let (result, out) = extract_bytes(&sparse, LIMIT);
        assert!(result.is_err(), "a sparse file");
        assert!(!out.path().join("out/Cmdr.app/zeros").exists());
    }

    /// The archive chooses its dictionary, and the decoder would allocate it: past the limit it's
    /// refused before that. Level 9, which the pipeline uses, fits, and so does an ARM64 filter in
    /// front (about 11% smaller again), so a later release can turn that on without another wait.
    #[test]
    fn xz_decoding_memory_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let (_, _, tar) = both_formats(dir.path());
        let mut with_filter = XzOptions::with_preset(9);
        with_filter.prepend_pre_filter(FilterType::BcjArm64, 0);
        for (name, options) in [("level 9", XzOptions::with_preset(9)), ("level 9, ARM64", with_filter)] {
            let (result, _) = extract_bytes(&xz(&tar, options), MAX_UNPACKED_BYTES);
            assert_eq!(result, Ok(()), "{name}");
        }
        let mut greedy = XzOptions::with_preset(0);
        greedy.lzma_options.dict_size = 256 << 20;
        let (result, out) = extract_bytes(&xz(&tar, greedy), MAX_UNPACKED_BYTES);
        assert!(result.is_err(), "a 256 MiB dictionary was decoded");
        assert!(!out.path().join("out/Cmdr.app").exists());
    }

    /// The check against a real published release, through the same extraction the installer
    /// uses: the genuine archive passes, an ad-hoc re-signed bundle and one with a changed byte
    /// don't. Needs the release archive, so it's opt-in; recipe in `DETAILS.md`.
    #[test]
    #[ignore = "needs a downloaded release archive in CMDR_UPDATER_RELEASE_TARBALL"]
    fn a_published_release_passes_and_its_doctored_copies_dont() {
        use std::process::Command;
        let tarball =
            PathBuf::from(std::env::var_os("CMDR_UPDATER_RELEASE_TARBALL").expect("set CMDR_UPDATER_RELEASE_TARBALL"));
        let extract = || {
            let dir = tempfile::tempdir().unwrap();
            extract_tarball(&tarball, dir.path()).unwrap();
            let app = dir.path().join("Cmdr.app");
            (dir, app)
        };

        let (_genuine_dir, genuine) = extract();
        assert_eq!(verify_release_bundle(&genuine), Ok(()));
        let version = bundle_version(&genuine).unwrap();
        assert_eq!(vet_update_archive(&tarball, &version), Ok(()));

        let (_ad_hoc_dir, ad_hoc) = extract();
        let output = Command::new("codesign")
            .args(["--force", "--deep", "--sign", "-"])
            .arg(&ad_hoc)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "codesign: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(verify_release_bundle(&ad_hoc), Err(CodeSignatureRefusal::NotOurs));

        let (_tampered_dir, tampered) = extract();
        let mut info = fs::read(tampered.join("Contents/Info.plist")).unwrap();
        info.extend_from_slice(b"\n");
        fs::write(tampered.join("Contents/Info.plist"), info).unwrap();
        assert!(matches!(
            verify_release_bundle(&tampered),
            Err(CodeSignatureRefusal::Invalid { .. })
        ));
    }
}
