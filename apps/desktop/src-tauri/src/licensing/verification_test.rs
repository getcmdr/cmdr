use super::*;
use ed25519_dalek::{Signer, SigningKey};

#[test]
fn test_hex_decode_valid() {
    let result = hex_decode("48656c6c6f").unwrap();
    assert_eq!(result, b"Hello");
}

#[test]
fn test_hex_decode_empty() {
    let result = hex_decode("").unwrap();
    assert!(result.is_empty());
}

#[test]
fn test_hex_decode_odd_length() {
    let result = hex_decode("abc");
    assert!(result.is_err());
}

#[test]
fn test_hex_decode_invalid_chars() {
    let result = hex_decode("gg");
    assert!(result.is_err());
}

#[test]
fn test_validate_license_key_invalid_format_no_dot() {
    let result = validate_license_key("nodotinthiskey");
    assert!(matches!(result, Err(LicenseActivationError::InvalidFormat)));
}

#[test]
fn test_validate_license_key_invalid_format_multiple_dots() {
    let result = validate_license_key("too.many.dots");
    assert!(matches!(result, Err(LicenseActivationError::InvalidFormat)));
}

#[test]
fn test_validate_license_key_bad_base64_payload() {
    let result = validate_license_key("not_valid_base64!!!.YWJj");
    assert!(matches!(result, Err(LicenseActivationError::BadEncoding)));
}

#[test]
fn test_validate_license_key_bad_base64_signature() {
    // Valid base64 payload, invalid base64 signature
    let result = validate_license_key("YWJj.not_valid_base64!!!");
    assert!(matches!(result, Err(LicenseActivationError::BadEncoding)));
}

// The two lists

/// Everything the lists hold, as literals: id, algorithm, and key bytes. Adding or retiring a key
/// means changing it here too, on purpose (`docs/guides/rotating-license-keys.md`).
const PINNED_PRODUCTION_KEYS: &[(&str, KeyAlgorithm, &str)] = &[(
    "k1",
    KeyAlgorithm::Ed25519,
    "c3b18e765fc5c74f9fb7f3a9869d14c6bdeda1f28ec85aa6182de78113930d26",
)];
const PINNED_DEV_KEYS: &[(&str, KeyAlgorithm, &str)] = &[
    (
        "k1",
        KeyAlgorithm::Ed25519,
        "2b40172372fc65384f2f8e640fc4d546b1b20045be9187ea462432e16eed7c00",
    ),
    (
        "k2",
        KeyAlgorithm::Ed25519,
        "8f905eebc3f15a2b161d11da0b19f30314621cc4f130710712a4c10a65bc9748",
    ),
];

/// ❌ TEST ONLY: the private half of dev `k2`, public on purpose so a rotation can be rehearsed.
/// `apps/api-server` signs its half of the rehearsal with the same bytes.
const TEST_ONLY_DEV_K2_PRIVATE_KEY: &[u8; 32] = b"cmdr-TEST-ONLY-dev-license-key-2";

pub(in crate::licensing) fn test_only_dev_k2() -> SigningKey {
    SigningKey::from_bytes(TEST_ONLY_DEV_K2_PRIVATE_KEY)
}

fn contents(keys: &[TrustedKey]) -> Vec<(&str, KeyAlgorithm, &str)> {
    keys.iter()
        .map(|key| (key.kid, key.algorithm, key.public_key_hex))
        .collect()
}

#[test]
fn both_key_lists_hold_exactly_the_pinned_keys() {
    assert_eq!(contents(PRODUCTION_KEYS), PINNED_PRODUCTION_KEYS);
    assert_eq!(contents(DEV_KEYS), PINNED_DEV_KEYS);
}

/// Anyone can sign with a test key, so one in the production list would let anyone mint licenses for
/// every shipped build. Compares decoded bytes, so upper-case hex can't slip one through.
#[test]
fn no_test_key_is_in_the_production_list() {
    let mut test_keys: Vec<Vec<u8>> = DEV_KEYS
        .iter()
        .map(|key| hex_decode(key.public_key_hex).expect("valid hex"))
        .collect();
    test_keys.push(test_only_dev_k2().verifying_key().as_bytes().to_vec());

    for key in PRODUCTION_KEYS {
        let bytes = hex_decode(key.public_key_hex).expect("valid hex");
        assert!(!test_keys.contains(&bytes), "production {} is a test key", key.kid);
    }
}

/// Each build must trust exactly the signers of the server it talks to: a debug build points
/// `LICENSE_SERVER_URL` at `localhost:8787` (signed with `apps/api-server/.dev.vars`), a release build
/// at `api.getcmdr.com` (signed with the Cloudflare secret). A debug build on the production list
/// would need that private key in the dev file again to be useful; a release build on the dev list
/// would reject every real license. Holds under `cargo test` and `cargo test --release` alike.
#[test]
fn each_build_trusts_its_own_servers_signers() {
    let expected = if cfg!(debug_assertions) {
        DEV_KEYS
    } else {
        PRODUCTION_KEYS
    };
    assert_eq!(TRUSTED_KEYS, expected);
    assert_eq!(
        trusted_kids(),
        expected.iter().map(|key| key.kid).collect::<Vec<_>>(),
        "the server hears about exactly those keys"
    );
}

/// A mistyped or truncated paste would refuse every license signed with that key; catch it here. A
/// kid used twice would hide the second key, and one with a dot or a newline couldn't be parsed or
/// would blur the signed prefix.
#[test]
fn every_trusted_key_is_well_formed() {
    for keys in [PRODUCTION_KEYS, DEV_KEYS] {
        let mut kids = std::collections::HashSet::new();
        for key in keys {
            assert!(ed25519_key_from_hex(key.public_key_hex).is_some(), "{}", key.kid);
            assert!(kids.insert(key.kid), "{} is in the list twice", key.kid);
            assert!(
                !key.kid.is_empty() && key.kid.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()),
                "{:?}",
                key.kid
            );
        }
        assert!(
            kids.contains(LEGACY_KID),
            "every license sold before key ids needs its key"
        );
    }
}

// Signing the way the server does

fn public_hex(key: &SigningKey) -> &'static str {
    let hex: String = key
        .verifying_key()
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Box::leak(hex.into_boxed_str())
}

fn trusted(kid: &'static str, key: &SigningKey) -> TrustedKey {
    TrustedKey {
        kid,
        algorithm: KeyAlgorithm::Ed25519,
        public_key_hex: public_hex(key),
    }
}

/// A throwaway pair of trusted keys, `k1` and `k2`.
fn two_keys() -> (SigningKey, SigningKey, [TrustedKey; 2]) {
    let (first, _) = test_signer();
    let (second, _) = test_signer();
    let list = [trusted("k1", &first), trusted("k2", &second)];
    (first, second, list)
}

const LICENSE_JSON: &str =
    r#"{"email":"test_user_1@example.com","transactionId":"txn_1","issuedAt":"2026-01-08T12:00:00Z"}"#;

fn signature_over(key: &SigningKey, message: &str) -> String {
    BASE64.encode(key.sign(message.as_bytes()).to_bytes())
}

fn legacy_license(key: &SigningKey, payload: &str) -> String {
    format!("{}.{}", BASE64.encode(payload), signature_over(key, payload))
}

/// Spelled out rather than built from the module's constants, so a changed prefix fails here.
fn v2_license(kid: &str, key: &SigningKey, payload: &str) -> String {
    let signature = signature_over(key, &format!("cmdr-license-v2\n{kid}\n{payload}"));
    format!("v2.{kid}.{}.{signature}", BASE64.encode(payload))
}

/// `(payload, signature)` of an answer that names its key, as they travel.
pub(in crate::licensing) fn keyed_answer(kid: &str, key: &SigningKey, payload: &str) -> (String, String) {
    let signature = signature_over(key, &format!("cmdr-validation-answer-v2\n{kid}\n{payload}"));
    (BASE64.encode(payload), signature)
}

// Bytes the server made. `apps/api-server/src/licensing/license.test.ts` holds the same literals and
// checks that it still produces them: change both sides together.

const SERVER_LICENSE_PAYLOAD: &str = "eyJlbWFpbCI6InRlc3RfdXNlcl8xQGV4YW1wbGUuY29tIiwidHJhbnNhY3Rpb25JZCI6Im1hbnVhbC1URVNUVEVTVFRFU1QiLCJpc3N1ZWRBdCI6IjIwMjYtMDEtMDhUMTI6MDA6MDAuMDAwWiIsInR5cGUiOiJjb21tZXJjaWFsX3BlcnBldHVhbCIsIm9yZ2FuaXphdGlvbk5hbWUiOiJUZXN0IENvcnAiLCJzaG9ydENvZGUiOiJDTURSLVRFU1QtVEVTVC1URVNUIn0=";
const SERVER_LEGACY_SIGNATURE: &str =
    "sPiuX+ZhVzJJunLcG6Dq8GruIn74gmVqh3aVysqewUJlLEz5ffMaXxwbOxRQYh2SLwORckxoX8NyVcgvvQ89CA==";
const SERVER_V2_SIGNATURE: &str =
    "CMh15REGZV4WRmbPnUHIYqsaQ8hso9hDP/Hy/In1ZfRrHJZa82s6zBV0TBlG065ijwwgecnzJ0YJF0wcHi/dAQ==";

/// A license the server mints with dev `k2`, which every debug build trusts.
pub(in crate::licensing) fn server_v2_license() -> String {
    format!("v2.k2.{SERVER_LICENSE_PAYLOAD}.{SERVER_V2_SIGNATURE}")
}

/// The two-part bytes the server has produced since the first sale (made here by the server code from
/// before key ids), checked with no network and no other state: what an offline install does.
#[test]
fn a_license_in_the_format_sold_so_far_still_verifies() {
    let first_key = trusted("k1", &test_only_dev_k2());
    let license = format!("{SERVER_LICENSE_PAYLOAD}.{SERVER_LEGACY_SIGNATURE}");

    let data = validate_license_key_with(&license, &[first_key]).expect("a license sold before key ids");

    assert_eq!(data.transaction_id, "manual-TESTTESTTEST");
    assert_eq!(data.license_type.as_deref(), Some("commercial_perpetual"));
    assert_eq!(data.organization_name.as_deref(), Some("Test Corp"));
}

#[test]
fn a_v2_license_from_the_server_verifies() {
    let data = validate_license_key_with(&server_v2_license(), DEV_KEYS).expect("signed with dev k2");

    assert_eq!(data.transaction_id, "manual-TESTTESTTEST");
}

#[test]
fn a_two_part_license_verifies_against_the_first_key_only_wherever_it_is_in_the_list() {
    let (first, second, [k1, k2]) = two_keys();

    for keys in [[k1, k2], [k2, k1]] {
        assert!(validate_license_key_with(&legacy_license(&first, LICENSE_JSON), &keys).is_ok());
        let by_the_backup = validate_license_key_with(&legacy_license(&second, LICENSE_JSON), &keys);
        assert!(matches!(by_the_backup, Err(LicenseActivationError::BadSignature)));
    }
    // With the first key retired, nothing else steps in for it.
    let retired = validate_license_key_with(&legacy_license(&first, LICENSE_JSON), &[k2]);
    assert!(matches!(retired, Err(LicenseActivationError::BadSignature)));
}

#[test]
fn a_v2_license_verifies_against_the_key_it_names() {
    let (first, second, keys) = two_keys();

    assert!(validate_license_key_with(&v2_license("k1", &first, LICENSE_JSON), &keys).is_ok());
    assert!(validate_license_key_with(&v2_license("k2", &second, LICENSE_JSON), &keys).is_ok());
    let wrong_signer = validate_license_key_with(&v2_license("k2", &first, LICENSE_JSON), &keys);
    assert!(matches!(wrong_signer, Err(LicenseActivationError::BadSignature)));
}

#[test]
fn a_changed_kid_payload_prefix_or_signature_is_refused() {
    let (first, _, _) = two_keys();
    // Both ids on ONE key, so only the signed kid can tell them apart.
    let keys = [trusted("k1", &first), trusted("k2", &first)];
    let payload = BASE64.encode(LICENSE_JSON);
    let good = signature_over(&first, &format!("cmdr-license-v2\nk1\n{LICENSE_JSON}"));
    assert!(validate_license_key_with(&format!("v2.k1.{payload}.{good}"), &keys).is_ok());

    let other_payload = BASE64.encode(LICENSE_JSON.replace("txn_1", "txn_2"));
    let other_prefix = signature_over(&first, &format!("cmdr-license-v3\nk1\n{LICENSE_JSON}"));
    let mut flipped = BASE64.decode(&good).unwrap();
    flipped[10] ^= 1;
    for (what, license) in [
        ("kid", format!("v2.k2.{payload}.{good}")),
        ("payload", format!("v2.k1.{other_payload}.{good}")),
        ("signed prefix", format!("v2.k1.{payload}.{other_prefix}")),
        ("signature", format!("v2.k1.{payload}.{}", BASE64.encode(&flipped))),
        (
            "short signature",
            format!("v2.k1.{payload}.{}", BASE64.encode(&flipped[..63])),
        ),
    ] {
        let result = validate_license_key_with(&license, &keys);
        assert!(
            matches!(result, Err(LicenseActivationError::BadSignature)),
            "{what}: {result:?}"
        );
    }
    for version in ["v1", "v3", "V2", ""] {
        let result = validate_license_key_with(&format!("{version}.k1.{payload}.{good}"), &keys);
        assert!(
            matches!(result, Err(LicenseActivationError::InvalidFormat)),
            "{version:?}: {result:?}"
        );
    }
}

#[test]
fn a_signature_never_moves_between_the_two_license_formats() {
    let (first, _, keys) = two_keys();
    let payload = BASE64.encode(LICENSE_JSON);
    let v2_signature = signature_over(&first, &format!("cmdr-license-v2\nk1\n{LICENSE_JSON}"));
    let legacy_signature = signature_over(&first, LICENSE_JSON);

    let v2_as_legacy = validate_license_key_with(&format!("{payload}.{v2_signature}"), &keys);
    assert!(matches!(v2_as_legacy, Err(LicenseActivationError::BadSignature)));
    let legacy_as_v2 = validate_license_key_with(&format!("v2.k1.{payload}.{legacy_signature}"), &keys);
    assert!(matches!(legacy_as_v2, Err(LicenseActivationError::BadSignature)));

    // The signed prefix smuggled along in the payload: the signature holds, but that's no license.
    let whole_message = BASE64.encode(format!("cmdr-license-v2\nk1\n{LICENSE_JSON}"));
    let smuggled = validate_license_key_with(&format!("{whole_message}.{v2_signature}"), &keys);
    assert!(matches!(smuggled, Err(LicenseActivationError::BadPayload)));
}

#[test]
fn a_license_naming_an_unknown_key_says_so() {
    let (first, _, keys) = two_keys();

    for kid in ["k3", "", "K1", "k1 "] {
        let result = validate_license_key_with(&v2_license(kid, &first, LICENSE_JSON), &keys);
        assert!(
            matches!(result, Err(LicenseActivationError::UnknownSigningKey)),
            "{kid:?}: {result:?}"
        );
    }
    let json = serde_json::to_string(&LicenseActivationError::UnknownSigningKey).unwrap();
    assert_eq!(json, r#"{"code":"unknownSigningKey"}"#);
}

/// Integration test: full cryptographic roundtrip
/// This mimics what the license server does (sign) and what the app does (verify)
#[test]
fn test_full_cryptographic_roundtrip() {
    use getrandom::{SysRng, rand_core::UnwrapErr};

    // Generate a test key pair
    let signing_key = SigningKey::generate(&mut UnwrapErr(SysRng));
    let verifying_key = signing_key.verifying_key();

    // Convert to hex for our functions
    let public_key_hex: String = verifying_key.as_bytes().iter().map(|b| format!("{:02x}", b)).collect();

    // Create license data (same structure as server)
    let license_data = LicenseData {
        email: "test@example.com".to_string(),
        transaction_id: "txn_test_123".to_string(),
        issued_at: "2026-01-08T12:00:00Z".to_string(),
        license_type: None,
        organization_name: Some("Test Corp".to_string()),
        short_code: None,
        expires_at: None,
    };

    // Serialize payload (same as server)
    let payload_json = serde_json::to_string(&license_data).unwrap();
    let payload_bytes = payload_json.as_bytes();

    // Sign (same algorithm as server)
    let signature = signing_key.sign(payload_bytes);

    // Create license key in same format as server: base64(payload).base64(signature)
    let payload_base64 = BASE64.encode(payload_bytes);
    let signature_base64 = BASE64.encode(signature.to_bytes());
    let license_key = format!("{}.{}", payload_base64, signature_base64);

    // Validate using our Rust validation function
    let result = validate_license_key_with_public_key(&license_key, &public_key_hex);
    assert!(result.is_ok(), "Expected valid license but got: {:?}", result);

    let data = result.unwrap();
    assert_eq!(data.email, "test@example.com");
    assert_eq!(data.transaction_id, "txn_test_123");
    assert_eq!(data.issued_at, "2026-01-08T12:00:00Z");
    assert_eq!(data.organization_name, Some("Test Corp".to_string()));
}

/// Test that tampering with license key is detected
#[test]
fn test_tampered_license_key_rejected() {
    use getrandom::{SysRng, rand_core::UnwrapErr};

    let signing_key = SigningKey::generate(&mut UnwrapErr(SysRng));
    let verifying_key = signing_key.verifying_key();
    let public_key_hex: String = verifying_key.as_bytes().iter().map(|b| format!("{:02x}", b)).collect();

    // Create and sign original license
    let original_data = LicenseData {
        email: "original@example.com".to_string(),
        transaction_id: "txn_original".to_string(),
        issued_at: "2026-01-08T12:00:00Z".to_string(),
        license_type: None,
        organization_name: Some("Original Corp".to_string()),
        short_code: None,
        expires_at: None,
    };
    let original_json = serde_json::to_string(&original_data).unwrap();
    let signature = signing_key.sign(original_json.as_bytes());
    let signature_base64 = BASE64.encode(signature.to_bytes());

    // Create tampered payload (different email)
    let tampered_data = LicenseData {
        email: "hacker@evil.com".to_string(),
        transaction_id: "txn_original".to_string(),
        issued_at: "2026-01-08T12:00:00Z".to_string(),
        license_type: None,
        organization_name: Some("Original Corp".to_string()),
        short_code: None,
        expires_at: None,
    };
    let tampered_json = serde_json::to_string(&tampered_data).unwrap();
    let tampered_payload_base64 = BASE64.encode(tampered_json.as_bytes());

    // Try to use original signature with tampered payload
    let tampered_license_key = format!("{}.{}", tampered_payload_base64, signature_base64);

    let result = validate_license_key_with_public_key(&tampered_license_key, &public_key_hex);
    assert!(matches!(result, Err(LicenseActivationError::BadSignature)));
}

/// Test that wrong public key rejects valid license
#[test]
fn test_wrong_public_key_rejects_license() {
    use getrandom::{SysRng, rand_core::UnwrapErr};

    // Generate two different key pairs
    let signing_key = SigningKey::generate(&mut UnwrapErr(SysRng));
    let wrong_key = SigningKey::generate(&mut UnwrapErr(SysRng));
    let wrong_public_hex: String = wrong_key
        .verifying_key()
        .as_bytes()
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect();

    // Create license signed with first key
    let license_data = LicenseData {
        email: "test@example.com".to_string(),
        transaction_id: "txn_test".to_string(),
        issued_at: "2026-01-08T12:00:00Z".to_string(),
        license_type: None,
        organization_name: None,
        short_code: None,
        expires_at: None,
    };
    let payload_json = serde_json::to_string(&license_data).unwrap();
    let signature = signing_key.sign(payload_json.as_bytes());
    let license_key = format!(
        "{}.{}",
        BASE64.encode(payload_json.as_bytes()),
        BASE64.encode(signature.to_bytes())
    );

    // Try to validate with wrong public key
    let result = validate_license_key_with_public_key(&license_key, &wrong_public_hex);
    assert!(matches!(result, Err(LicenseActivationError::BadSignature)));
}

/// A list holding this key as `k1`, the one that verifies what names no key.
fn only_k1(public_key_hex: &str) -> [TrustedKey; 1] {
    [TrustedKey {
        kid: "k1",
        algorithm: KeyAlgorithm::Ed25519,
        public_key_hex: Box::leak(public_key_hex.to_string().into_boxed_str()),
    }]
}

fn validate_license_key_with_public_key(
    license_key: &str,
    public_key_hex: &str,
) -> Result<LicenseData, LicenseActivationError> {
    validate_license_key_with(license_key, &only_k1(public_key_hex))
}

fn verify_validation_answer_with_public_key(
    payload: &str,
    signature: &str,
    transaction_id: &str,
    nonce: &str,
    public_key_hex: &str,
) -> Result<SignedValidationAnswer, AnswerRejection> {
    verify_validation_answer_with(payload, signature, transaction_id, nonce, &only_k1(public_key_hex))
}

// Signed validation answers

const NONCE: &str = "0123456789abcdef0123456789abcdef";

fn test_signer() -> (SigningKey, String) {
    use getrandom::{SysRng, rand_core::UnwrapErr};
    let signing_key = SigningKey::generate(&mut UnwrapErr(SysRng));
    let public_key_hex: String = signing_key
        .verifying_key()
        .as_bytes()
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect();
    (signing_key, public_key_hex)
}

fn answer_json(transaction_id: &str, nonce: &str, status: &str) -> String {
    format!(
        r#"{{"transactionId":"{transaction_id}","nonce":"{nonce}","status":"{status}","type":null,"organizationName":null,"expiresAt":null,"signedAt":"2026-10-05T12:00:00.000Z"}}"#
    )
}

/// Signs the way the server does: the prefix, then the payload bytes.
pub(in crate::licensing) fn sign_answer(signing_key: &SigningKey, payload: &str) -> (String, String) {
    let mut message = VALIDATION_ANSWER_SIGNATURE_PREFIX.as_bytes().to_vec();
    message.extend_from_slice(payload.as_bytes());
    let signature = signing_key.sign(&message);
    (BASE64.encode(payload), BASE64.encode(signature.to_bytes()))
}

#[test]
fn accepts_a_signed_answer_for_this_request() {
    let (signing_key, public_key_hex) = test_signer();
    let (payload, signature) = sign_answer(&signing_key, &answer_json("txn_1", NONCE, "invalid"));

    let answer = verify_validation_answer_with_public_key(&payload, &signature, "txn_1", NONCE, &public_key_hex)
        .expect("a correctly signed answer verifies");

    assert_eq!(answer.status, "invalid");
    assert_eq!(answer.signed_at, "2026-10-05T12:00:00.000Z");
}

#[test]
fn refuses_an_answer_replayed_from_another_request() {
    let (signing_key, public_key_hex) = test_signer();
    let (payload, signature) = sign_answer(&signing_key, &answer_json("txn_1", NONCE, "invalid"));

    let result = verify_validation_answer_with_public_key(
        &payload,
        &signature,
        "txn_1",
        "ffffffffffffffffffffffffffffffff",
        &public_key_hex,
    );

    assert!(matches!(result, Err(AnswerRejection::WrongNonce)));
}

#[test]
fn refuses_an_answer_about_another_license() {
    let (signing_key, public_key_hex) = test_signer();
    let (payload, signature) = sign_answer(&signing_key, &answer_json("txn_someone_else", NONCE, "invalid"));

    let result = verify_validation_answer_with_public_key(&payload, &signature, "txn_1", NONCE, &public_key_hex);

    assert!(matches!(result, Err(AnswerRejection::WrongTransaction)));
}

#[test]
fn refuses_an_answer_signed_by_anyone_else() {
    // A squatter on a lapsed domain, or a TLS-intercepting proxy, holds some key, never ours.
    let (impostor, _) = test_signer();
    let (_, public_key_hex) = test_signer();
    let (payload, signature) = sign_answer(&impostor, &answer_json("txn_1", NONCE, "invalid"));

    let result = verify_validation_answer_with_public_key(&payload, &signature, "txn_1", NONCE, &public_key_hex);

    assert!(matches!(result, Err(AnswerRejection::BadSignature)));
}

#[test]
fn refuses_a_signature_made_without_the_answer_prefix() {
    // What a license key's signature looks like: over the bare payload.
    let (signing_key, public_key_hex) = test_signer();
    let payload = answer_json("txn_1", NONCE, "invalid");
    let signature = BASE64.encode(signing_key.sign(payload.as_bytes()).to_bytes());

    let result =
        verify_validation_answer_with_public_key(&BASE64.encode(&payload), &signature, "txn_1", NONCE, &public_key_hex);

    assert!(matches!(result, Err(AnswerRejection::BadSignature)));
}

#[test]
fn refuses_a_tampered_verdict() {
    let (signing_key, public_key_hex) = test_signer();
    let (_, signature) = sign_answer(&signing_key, &answer_json("txn_1", NONCE, "active"));
    let tampered = BASE64.encode(answer_json("txn_1", NONCE, "invalid"));

    let result = verify_validation_answer_with_public_key(&tampered, &signature, "txn_1", NONCE, &public_key_hex);

    assert!(matches!(result, Err(AnswerRejection::BadSignature)));
}

fn keyed_answer_json(kid: &str, status: &str) -> String {
    answer_json("txn_1", NONCE, status).replacen('{', &format!(r#"{{"kid":"{kid}","#), 1)
}

fn check_answer(
    payload: &str,
    signature: &str,
    keys: &[TrustedKey],
) -> Result<SignedValidationAnswer, AnswerRejection> {
    verify_validation_answer_with(payload, signature, "txn_1", NONCE, keys)
}

#[test]
fn an_answer_from_the_server_that_names_its_key_verifies() {
    // The server's bytes (see `SERVER_LICENSE_PAYLOAD`).
    let payload = "eyJ0cmFuc2FjdGlvbklkIjoibWFudWFsLVRFU1RURVNUVEVTVCIsIm5vbmNlIjoiMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWYiLCJzdGF0dXMiOiJhY3RpdmUiLCJ0eXBlIjoiY29tbWVyY2lhbF9wZXJwZXR1YWwiLCJvcmdhbml6YXRpb25OYW1lIjoiVGVzdCBDb3JwIiwiZXhwaXJlc0F0IjpudWxsLCJraWQiOiJrMiIsInNpZ25lZEF0IjoiMjAyNi0xMC0wNVQxMjowMDowMC4wMDBaIn0=";
    let signature = "UvlyVA68j2uzzAInL7Vra3KMIA1bADGBmAQJ8SatKn6J1qkSjxzKNmW6rpGBNgP0a2iSW7x19CHNdYUQV6LsAg==";

    let answer = verify_validation_answer_with(payload, signature, "manual-TESTTESTTEST", NONCE, DEV_KEYS)
        .expect("signed with dev k2");

    assert_eq!(answer.status, "active");
}

#[test]
fn an_answer_verifies_against_the_key_it_names() {
    let (first, second, keys) = two_keys();

    for (kid, key) in [("k1", &first), ("k2", &second)] {
        let (payload, signature) = keyed_answer(kid, key, &keyed_answer_json(kid, "active"));
        assert!(check_answer(&payload, &signature, &keys).is_ok(), "{kid}");
    }
    let (payload, signature) = keyed_answer("k2", &first, &keyed_answer_json("k2", "invalid"));
    assert!(matches!(
        check_answer(&payload, &signature, &keys),
        Err(AnswerRejection::BadSignature)
    ));
    let (payload, signature) = keyed_answer("k3", &first, &keyed_answer_json("k3", "invalid"));
    assert!(matches!(
        check_answer(&payload, &signature, &keys),
        Err(AnswerRejection::UnknownSigningKey)
    ));
}

#[test]
fn an_answer_naming_no_key_verifies_against_the_first_key_only() {
    let (first, second, keys) = two_keys();
    let json = answer_json("txn_1", NONCE, "invalid");

    let (payload, signature) = sign_answer(&first, &json);
    assert!(check_answer(&payload, &signature, &keys).is_ok(), "today's server");
    let (payload, signature) = sign_answer(&second, &json);
    assert!(matches!(
        check_answer(&payload, &signature, &keys),
        Err(AnswerRejection::BadSignature)
    ));
}

#[test]
fn an_answer_signed_in_one_format_never_passes_as_the_other() {
    let (first, _, keys) = two_keys();

    // It names a key, but is signed the way an answer without one is, and the other way round.
    let (payload, signature) = sign_answer(&first, &keyed_answer_json("k1", "invalid"));
    assert!(matches!(
        check_answer(&payload, &signature, &keys),
        Err(AnswerRejection::BadSignature)
    ));
    let (payload, signature) = keyed_answer("k1", &first, &answer_json("txn_1", NONCE, "invalid"));
    assert!(matches!(
        check_answer(&payload, &signature, &keys),
        Err(AnswerRejection::BadSignature)
    ));

    // Neither passes as a license, and no license passes as an answer.
    for signed in [
        sign_answer(&first, &answer_json("txn_1", NONCE, "active")),
        keyed_answer("k1", &first, &keyed_answer_json("k1", "active")),
    ] {
        let (payload, signature) = signed;
        for license in [format!("{payload}.{signature}"), format!("v2.k1.{payload}.{signature}")] {
            let result = validate_license_key_with(&license, &keys);
            assert!(
                matches!(result, Err(LicenseActivationError::BadSignature)),
                "{result:?}"
            );
        }
    }
    let json = keyed_answer_json("k1", "invalid");
    let as_license = signature_over(&first, &format!("cmdr-license-v2\nk1\n{json}"));
    let result = check_answer(&BASE64.encode(&json), &as_license, &keys);
    assert!(matches!(result, Err(AnswerRejection::BadSignature)));
}

#[test]
fn an_answer_with_a_changed_kid_is_refused() {
    let (first, _, _) = two_keys();
    // Both ids on ONE key, so only the signed kid can tell them apart.
    let keys = [trusted("k1", &first), trusted("k2", &first)];
    let (_, signature) = keyed_answer("k1", &first, &keyed_answer_json("k1", "invalid"));
    let moved = BASE64.encode(keyed_answer_json("k2", "invalid"));

    assert!(matches!(
        check_answer(&moved, &signature, &keys),
        Err(AnswerRejection::BadSignature)
    ));

    // Two kids, for a parser that would read one and sign for the other.
    let twice = keyed_answer_json("k1", "invalid").replacen('{', r#"{"kid":"k2","#, 1);
    let (payload, signature) = keyed_answer("k1", &first, &twice);
    assert!(matches!(
        check_answer(&payload, &signature, &keys),
        Err(AnswerRejection::BadPayload)
    ));
}

/// A later server signs more fields (`updatesUntil` first, #2003). Every shipped app has to keep
/// reading its answers.
#[test]
fn signed_fields_this_build_does_not_know_are_ignored() {
    let (first, _, keys) = two_keys();
    let with_more = |json: String| json.replacen('{', r#"{"updatesUntil":"2027-12-25","later":{"deep":[1,null]},"#, 1);

    let (payload, signature) = sign_answer(&first, &with_more(answer_json("txn_1", NONCE, "active")));
    assert_eq!(
        check_answer(&payload, &signature, &keys).expect("no kid").status,
        "active"
    );
    let (payload, signature) = keyed_answer("k1", &first, &with_more(keyed_answer_json("k1", "active")));
    assert_eq!(
        check_answer(&payload, &signature, &keys).expect("with a kid").status,
        "active"
    );
}

#[test]
fn test_license_activation_error_serialization() {
    // Tag-based serialization with "code" field
    let err = LicenseActivationError::InvalidFormat;
    let json = serde_json::to_string(&err).unwrap();
    assert!(json.contains("\"code\":\"invalidFormat\""), "JSON: {}", json);

    let err = LicenseActivationError::BadSignature;
    let json = serde_json::to_string(&err).unwrap();
    assert!(json.contains("\"code\":\"badSignature\""), "JSON: {}", json);

    let err = LicenseActivationError::NetworkError {
        detail: "timeout".to_string(),
    };
    let json = serde_json::to_string(&err).unwrap();
    assert!(json.contains("\"code\":\"networkError\""), "JSON: {}", json);
    assert!(json.contains("\"detail\":\"timeout\""), "JSON: {}", json);

    let err = LicenseActivationError::ShortCodeNotFound;
    let json = serde_json::to_string(&err).unwrap();
    assert!(json.contains("\"code\":\"shortCodeNotFound\""), "JSON: {}", json);
}

#[test]
fn test_license_activation_error_display() {
    assert_eq!(
        LicenseActivationError::InvalidFormat.to_string(),
        "Invalid license key format"
    );
    assert_eq!(
        LicenseActivationError::BadSignature.to_string(),
        "Invalid license key: signature verification failed"
    );
    assert_eq!(
        LicenseActivationError::ShortCodeNotFound.to_string(),
        "License code not found"
    );
    assert_eq!(
        LicenseActivationError::NetworkError {
            detail: "connection refused".to_string()
        }
        .to_string(),
        "Failed to connect to license server: connection refused"
    );
}
