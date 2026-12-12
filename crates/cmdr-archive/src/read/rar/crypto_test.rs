//! The key derivations' mechanics: RAR 5's chain against PBKDF2's published
//! vector, the password-check verdicts, and the ring's caching, caps, and
//! cancel. That the keys open real archives (both formats, long and truncated
//! passwords, tweaked checksums) is `golden_test.rs`'s job.

use std::cell::Cell;

use super::*;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

const NEVER: &dyn Fn() -> bool = &|| false;

/// The first block of PBKDF2-HMAC-SHA256 is RAR 5's key: RFC 7914 § 11's
/// "password"/"salt" vector at 4,096 iterations (2^12).
#[test]
fn the_rar5_key_is_pbkdf2_hmac_sha256() {
    let keys = rar5_keys("password", b"salt", 12, NEVER).expect("derive");
    assert_eq!(
        hex(&keys.key[..]),
        "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a"
    );
    // The chain runs on past the key, so the other two differ from it.
    assert_ne!(keys.hash_key[..], keys.key[..]);
}

#[test]
fn a_password_check_judges_only_when_it_can() {
    let keys = rar5_keys("test_password_1", &[3; 16], 4, NEVER).expect("derive");
    let mut stored = [0u8; 12];
    assert_eq!(rar5_check_verdict(&stored, &keys), None, "all zeros proves nothing");
    stored[..8].copy_from_slice(&keys.check);
    assert_eq!(
        rar5_check_verdict(&stored, &keys),
        None,
        "a tail that isn't its SHA-256"
    );
    let tail = sha2::Sha256::digest(keys.check);
    stored[8..].copy_from_slice(&tail[..4]);
    assert_eq!(rar5_check_verdict(&stored, &keys), Some(true));
    let other = rar5_keys("not_the_password", &[3; 16], 4, NEVER).expect("derive");
    assert_eq!(rar5_check_verdict(&stored, &other), Some(false));
}

/// Both KDFs hash only what `rar5_password` / `rar4_password` return, so equal
/// inputs prove equal keys; RAR 4 is judged on its input because a 127-character
/// derivation costs a quarter second unoptimized. The `*_password_over_127`
/// fixtures prove a cut password opens a real archive, in both formats.
#[test]
fn passwords_count_their_first_127_characters() {
    let long: String = "é".repeat(140);
    let cut: String = "é".repeat(127);
    let salt = [9; 16];
    assert_eq!(
        rar5_keys(&long, &salt, 2, NEVER).expect("derive").key[..],
        rar5_keys(&cut, &salt, 2, NEVER).expect("derive").key[..]
    );
    assert_eq!(rar5_password(&long), cut);
    assert_eq!(rar4_password(&long)[..], rar4_password(&cut)[..]);
}

#[test]
fn a_shared_salt_derives_once_and_distinct_ones_stop_at_the_cap() {
    let mut ring = KeyRing::new("pw", NEVER);
    for _ in 0..3 {
        ring.rar5(&[1; 16], 2).expect("derive");
    }
    assert_eq!(ring.derivations(), 1, "one salt, one derivation");
    ring.rar5(&[1; 16], 3).expect("another cost is another key");
    assert_eq!(ring.derivations(), 2);
    // One RAR 4 key, then cheap RAR 5 ones (a RAR 4 derivation is 2^18 rounds):
    // both formats count against the one cap.
    ring.rar4(&[0; 8]).expect("under the cap");
    for salt in 0..RAR_KDF_MAX_DERIVATIONS - 3 {
        // Clear of the `[1; 16]` above and the `[2; 16]` refused below.
        ring.rar5(&[salt as u8 + 3; 16], 2).expect("under the cap");
    }
    assert_eq!(ring.derivations(), RAR_KDF_MAX_DERIVATIONS);
    assert!(matches!(ring.rar5(&[2; 16], 2), Err(ArchiveError::TooLarge(_))));
    assert!(matches!(ring.rar4(&[0xff; 8]), Err(ArchiveError::TooLarge(_))));
    ring.rar5(&[1; 16], 2).expect("a known key costs nothing");
}

#[test]
fn a_kdf_exponent_over_the_cap_refuses_before_deriving() {
    let asked = Cell::new(0);
    let counting = || {
        asked.set(asked.get() + 1);
        false
    };
    let mut ring = KeyRing::new("pw", &counting);
    assert!(matches!(
        ring.rar5(&[1; 16], RAR_KDF_MAX_LG2_COUNT + 1),
        Err(ArchiveError::TooLarge(_))
    ));
    assert_eq!((ring.derivations(), asked.get()), (0, 0), "nothing ran");
}

/// A consumer that leaves stops a running derivation within a few thousand
/// rounds: 2^24 iterations would take seconds; this returns at the first ask.
#[test]
fn a_dropped_reader_stops_a_running_kdf() {
    let asked = Cell::new(0);
    let gone = || {
        asked.set(asked.get() + 1);
        true
    };
    let started = std::time::Instant::now();
    let err = rar5_keys("pw", &[1; 16], RAR_KDF_MAX_LG2_COUNT, &gone)
        .err()
        .expect("stopped");
    assert!(matches!(err, ArchiveError::Io { .. }), "{err:?}");
    assert_eq!(asked.get(), 1);
    assert!(rar4_key("pw", &[1; 8], &gone).is_err());
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
}

/// RFC 4231 § 4.3 (test case 2): the one-block HMAC over raw compressions.
#[test]
fn the_hmac_is_hmac_sha256() {
    let mut out = [0u8; 32];
    HmacSha256::new(b"Jefe").mac(b"what do ya want for nothing?", &mut out);
    assert_eq!(
        hex(&out),
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
    );
}

/// RAR 2.9's in-place SHA-1 is plain SHA-1 while no whole block comes straight
/// from the buffer (key material under 64 bytes), and rewrites the buffer once
/// one does. (The 37- and 148-character fixtures prove the rewrite is RAR's.)
#[test]
fn the_sha1_stream_is_sha1_until_a_block_hashes_in_place() {
    let short: Vec<u8> = (0..40u8).collect();
    let mut stream = Sha1Stream::new();
    let mut whole = Vec::new();
    for _ in 0..9 {
        let mut buffer = short.clone();
        stream.update_in_place(&mut buffer);
        assert_eq!(buffer, short, "nothing hashed in place");
        whole.extend_from_slice(&short);
    }
    assert_eq!(stream.digest()[..], sha1::Sha1::digest(&whole)[..]);

    let mut long: Vec<u8> = (0..130u8).collect();
    let before = long.clone();
    let mut stream = Sha1Stream::new();
    stream.update_in_place(&mut long[..7]);
    stream.update_in_place(&mut long);
    assert_eq!(long[..57], before[..57], "the block SHA-1's own buffer completed");
    assert_ne!(
        long[57..121],
        before[57..121],
        "the block hashed in place holds its schedule"
    );
    assert_eq!(long[121..], before[121..]);
}

/// The unrolled 16-word ring leaves what the textbook 80-word schedule's last
/// 16 words are (FIPS 180-4 § 6.1.2), little-endian.
#[test]
fn the_block_rewrite_is_the_schedule_tail() {
    let mut block = [0u8; 64];
    for (i, byte) in block.iter_mut().enumerate() {
        *byte = (i as u8).wrapping_mul(37).wrapping_add(11);
    }
    let mut w = [0u32; 80];
    for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
        w[i] = u32::from_be_bytes(*word);
    }
    for t in 16..80 {
        w[t] = (w[t - 3] ^ w[t - 8] ^ w[t - 14] ^ w[t - 16]).rotate_left(1);
    }
    let want: Vec<u8> = w[64..].iter().flat_map(|word| word.to_le_bytes()).collect();
    rewrite_block(&mut block);
    assert_eq!(block[..], want[..]);
}

/// RAR 5's chain gives the key at iteration `2^n`, then the hash key 16
/// further and the check 32 further: each the PBKDF2 block at that count
/// (RFC 7914 § 11's vector, the key at 2^12, as above, by a textbook PBKDF2).
#[test]
fn the_rar5_chain_runs_on_past_the_key() {
    let pbkdf2 = |count: u32| {
        let mut message = b"salt".to_vec();
        message.extend_from_slice(&1u32.to_be_bytes());
        let mac = HmacSha256::new(b"password");
        let mut u = [0u8; 32];
        mac.mac(&message, &mut u);
        let mut acc = u;
        for _ in 1..count {
            let mut next = [0u8; 32];
            mac.mac(&u, &mut next);
            u = next;
            for (a, b) in acc.iter_mut().zip(&u) {
                *a ^= b;
            }
        }
        acc
    };
    let keys = rar5_keys("password", b"salt", 4, NEVER).expect("derive");
    assert_eq!(keys.key[..], pbkdf2(16));
    assert_eq!(keys.hash_key[..], pbkdf2(32));
    let mut folded = [0u8; 8];
    for (i, b) in pbkdf2(48).iter().enumerate() {
        folded[i % 8] ^= b;
    }
    assert_eq!(keys.check, folded);
}

#[test]
fn a_cbc_decryption_continues_its_chain_across_calls() {
    use aes::cipher::BlockModeEncrypt;
    let key = CipherKey::Aes128 {
        key: Zeroizing::new([7; 16]),
        iv: [5; 16],
    };
    let plain: Vec<u8> = (0..64u8).collect();
    let mut sealed = plain.clone();
    let mut encryptor = cbc::Encryptor::<aes::Aes128>::new((&[7u8; 16]).into(), (&[5u8; 16]).into());
    let (blocks, _) = Array::slice_as_chunks_mut(&mut sealed);
    encryptor.encrypt_blocks(blocks);
    let mut decryptor = key.decryptor();
    let (head, tail) = sealed.split_at_mut(BLOCK);
    decryptor.decrypt(head);
    decryptor.decrypt(tail);
    assert_eq!(sealed, plain);
}
