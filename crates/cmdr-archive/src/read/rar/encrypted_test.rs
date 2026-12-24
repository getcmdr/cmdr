//! Encryption the fixtures don't cover on their own: hostile header-encryption
//! fields in both formats, and that one operation derives a shared salt's key
//! once. Right, wrong, and no password over every encrypted fixture is
//! `golden_test.rs`'s job; the KDFs themselves are `crypto_test.rs`'s.

use std::sync::Arc;

use cmdr_fs::rt::Runtime;
use jiff::tz::TimeZone;

use super::super::error::ArchiveError;
use super::super::format::ArchiveFormat;
use super::super::index::ArchiveIndex;
use super::super::source::{ArchiveByteSource, BytesSource};
use super::crypto::KeyRing;
use super::golden::fixture_bytes;
use super::read::{Plan, plan};
use super::test_builder::{Builder, Builder4, frame};

fn parse(bytes: Vec<u8>, password: Option<&str>) -> Result<super::Parsed, ArchiveError> {
    super::parse_in(&BytesSource::new(bytes), "", &TimeZone::UTC, password)
}

/// A RAR 5 archive encryption header (no password check) with `version` and
/// `lg2_count`, followed by bytes that decrypt to noise.
fn rar5_header_encrypted(version: u8, lg2_count: u8) -> Vec<u8> {
    let mut body = vec![4, 0, version, 0, lg2_count];
    body.extend([0u8; 16]);
    Builder::bare().raw(&frame(&body)).raw(&[0x5a; 64]).build()
}

#[test]
fn a_rar5_header_cipher_we_cant_use_never_asks_for_a_password() {
    let unknown = rar5_header_encrypted(1, 15);
    assert!(matches!(
        parse(unknown.clone(), None),
        Err(ArchiveError::Unsupported(_))
    ));
    assert!(matches!(parse(unknown, Some("pw")), Err(ArchiveError::Unsupported(_))));
    // Over the KDF cap: refused before a prompt, and before deriving.
    let costly = rar5_header_encrypted(0, 25);
    assert!(matches!(parse(costly.clone(), None), Err(ArchiveError::TooLarge(_))));
    assert!(matches!(parse(costly, Some("pw")), Err(ArchiveError::TooLarge(_))));
}

/// Without a password check, the first decrypted header decides: noise is a
/// wrong password, ❌ never "damaged".
#[test]
fn a_header_encrypted_archive_asks_then_blames_the_password() {
    let bytes = rar5_header_encrypted(0, 1);
    assert!(matches!(parse(bytes.clone(), None), Err(ArchiveError::Encrypted)));
    assert!(matches!(parse(bytes, Some("pw")), Err(ArchiveError::WrongPassword)));

    let bytes = Builder4::with_main(0x80).raw(&[0x5a; 64]).build();
    assert!(matches!(parse(bytes.clone(), None), Err(ArchiveError::Encrypted)));
    assert!(matches!(parse(bytes, Some("pw")), Err(ArchiveError::WrongPassword)));
}

/// Once the password check proved the password, a damaged encrypted header is
/// the archive's fault: an encrypted header cut off by the end of the file is
/// `Corrupt`, ❌ never a re-prompt.
#[test]
fn a_cut_off_encrypted_header_after_a_proven_password_is_corrupt() {
    let mut bytes = fixture_bytes("cmdr5_header_encrypted.rar");
    assert!(parse(bytes.clone(), Some("test_password_1")).is_ok());
    // The signature, the encryption header, and the encrypted main header, then
    // part of the first file header.
    bytes.truncate(100);
    assert!(matches!(
        parse(bytes, Some("test_password_1")),
        Err(ArchiveError::Corrupt(_))
    ));
}

/// `rar` writes one salt per session, so reading every entry of an encrypted
/// archive in one operation derives once.
#[test]
fn a_shared_salt_derives_once_across_entries() {
    for fixture in ["cmdr5_encrypted.rar", "cmdr4_encrypted.rar"] {
        let (_, parsed) = parse(fixture_bytes(fixture), None).expect(fixture);
        let entries = &parsed.entries();
        let never = || false;
        let mut ring = KeyRing::new("test_password_1", &never);
        for index in 0..entries.len() {
            let Ok(Plan::Data { run, .. }) = plan(entries, index, true) else {
                panic!("{fixture}: a data plan");
            };
            super::read::crypts_for(entries, &run, Some(&mut ring)).expect(fixture);
        }
        assert_eq!((entries.len(), ring.derivations()), (3, 1), "{fixture}");
    }
}

/// RAR 4 has no password check, so a wrong key's noise reaches the decoder, and its
/// first two bytes may ask for any PPMd model: a wrong password, ❌ never an archive
/// too large to read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn noise_asking_for_too_big_a_ppmd_model_is_a_wrong_password() {
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(fixture_bytes("cmdr4_encrypted.rar")));
    let index = ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::Rar, None).expect("parse");
    // Five of these sixteen keys ask for a model over the limit.
    for attempt in 0..16 {
        let password = format!("wrong_{attempt}");
        let mut reader = index
            .open_read("story.txt", Arc::clone(&source), Some(&password), &Runtime::current())
            .expect("open");
        let read = reader.next_chunk().await;
        assert!(
            matches!(read, Some(Err(ArchiveError::WrongPassword))),
            "{password}: {read:?}"
        );
    }
}

/// An encrypted entry with neither a data checksum nor a password check has
/// nothing that could catch a wrong password: AES decrypts any key to bytes,
/// and a stored entry's noise would land as the file. Such an entry refuses
/// typed, with or without a password (❌ never a prompt for one we couldn't
/// prove). Either check alone is enough, and an unencrypted entry with no
/// checksum still reads: a wrong password isn't a risk there.
#[test]
fn an_encrypted_entry_nothing_could_check_refuses_unsupported() {
    use super::checksum::Expected;
    use super::entry::Encryption;

    let (_, parsed) = parse(fixture_bytes("cmdr5_encrypted.rar"), None).expect("parse");
    let entries = parsed.entries();
    let at = entries
        .iter()
        .position(|e| matches!(e.encryption, Some(Encryption::Rar5(_))) && e.size.is_some_and(|s| s > 0))
        .expect("an encrypted file");
    let with = |checksums: Expected, keep_check: bool| {
        let mut entries = entries.to_vec();
        let entry = &mut entries[at];
        entry.checksums = checksums;
        if let Some(Encryption::Rar5(record)) = entry.encryption.as_mut()
            && !keep_check
        {
            record.check = None;
        }
        entries
    };
    let unchecked = with(Expected::default(), false);
    for has_password in [false, true] {
        assert!(
            matches!(plan(&unchecked, at, has_password), Err(ArchiveError::Unsupported(_))),
            "password given: {has_password}"
        );
    }
    let crc_only = with(entries[at].checksums, false);
    assert!(
        plan(&crc_only, at, true).is_ok(),
        "a checksum alone catches a wrong password"
    );
    let check_only = with(Expected::default(), true);
    assert!(plan(&check_only, at, true).is_ok(), "a password check alone proves it");
    let mut plain = with(Expected::default(), false);
    plain[at].encryption = None;
    plain[at].packed_size = plain[at].size.expect("a size");
    plain[at].method = super::entry::Method::Stored;
    assert!(
        plan(&plain, at, false).is_ok(),
        "unencrypted, no checksum: reads as before"
    );
}
