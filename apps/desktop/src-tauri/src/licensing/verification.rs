//! The trust check: verification of license keys and of signed `/validate` answers against the
//! compiled-in list of public keys. No I/O, no state.
//!
//! Every key has an id (`kid`). A license or answer may name one, which picks the entry; the entry
//! says how to verify. ❌ Never read the algorithm from the thing being verified.

use crate::licensing::LicenseData;
use crate::licensing::redact_email;
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};

/// Typed errors for the license activation flow.
///
/// Serialized with `tag = "code"` so the frontend receives `{ code: "badSignature", ... }` and
/// can switch on the code instead of pattern-matching English error strings.
#[derive(Debug, Clone, Serialize, specta::Type, thiserror::Error)]
#[serde(tag = "code", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum LicenseActivationError {
    /// Key doesn't have the expected format (no dot separator, wrong structure).
    #[error("Invalid license key format")]
    InvalidFormat,
    /// Base64 decoding failed for payload or signature.
    #[error("Invalid license key: bad encoding")]
    BadEncoding,
    /// Ed25519 signature verification failed (typo, tampered key).
    #[error("Invalid license key: signature verification failed")]
    BadSignature,
    /// JSON payload couldn't be parsed.
    #[error("Invalid license key: bad payload data")]
    BadPayload,
    /// The license names a signing key this build doesn't have: a newer Cmdr knows it.
    #[error("The license names a signing key this version doesn't know")]
    UnknownSigningKey,
    /// Short code not found on the license server.
    #[error("License code not found")]
    ShortCodeNotFound,
    /// Couldn't reach the license server (network error, timeout).
    #[error("Failed to connect to license server: {detail}")]
    NetworkError { detail: String },
    /// License server returned an unexpected response.
    #[error("Invalid response from license server: {detail}")]
    ServerError { detail: String },
    /// The license server can't answer right now (its limiter's 429, or a 5xx from it or the
    /// proxy in front of it). Nothing is wrong with the code; trying again later is the fix.
    #[error("License server busy (HTTP {status})")]
    ServerBusy { status: u16 },
    /// Couldn't store the key (the Keychain refused the write, or `license.json` didn't open).
    /// Nothing was stored, so trying again is safe.
    #[error("Couldn't store the license key: {detail}")]
    StorageError { detail: String },
}

/// How a trusted key signs. The compiled-in entry says it, never the license.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyAlgorithm {
    Ed25519,
}

/// One public key this build trusts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TrustedKey {
    /// Names this key for good. ❌ Never reuse one, even after its key is retired.
    kid: &'static str,
    algorithm: KeyAlgorithm,
    public_key_hex: &'static str,
}

// The keys licenses and `/validate` answers are verified against, one list per kind of build.
//
// A build trusts only the signers of the server it talks to, so the lists switch on the same
// `debug_assertions` gate as `LICENSE_SERVER_URL` in `validation_client.rs`. Keep the two in
// lockstep: a build pointed at one server while trusting another's keys rejects every license it's
// handed. Both lists compile into tests, so `verification_test.rs` can pin them side by side.
//
// Private halves: production `k1` is a Cloudflare Worker secret, and MUST NOT be in a dev config.
// The production backup's lives only in David's Bitwarden. Dev `k1` is in `apps/api-server/.dev.vars`,
// and dev `k2` is public on purpose (`verification_test.rs`), so a rotation can be tried end to end.
// How to add, switch, and retire keys: `docs/guides/rotating-license-keys.md`.

//noinspection SpellCheckingInspection
#[cfg(any(not(debug_assertions), test))]
const PRODUCTION_KEYS: &[TrustedKey] = &[
    TrustedKey {
        kid: "k1",
        algorithm: KeyAlgorithm::Ed25519,
        public_key_hex: "c3b18e765fc5c74f9fb7f3a9869d14c6bdeda1f28ec85aa6182de78113930d26",
    },
    // ❗ THE OFFLINE BACKUP KEY, `k2`, GOES HERE. Only David makes it, and only its public half comes
    // here: `docs/guides/rotating-license-keys.md` § Make the backup pair.
];

//noinspection SpellCheckingInspection
#[cfg(any(debug_assertions, test))]
const DEV_KEYS: &[TrustedKey] = &[
    TrustedKey {
        kid: "k1",
        algorithm: KeyAlgorithm::Ed25519,
        public_key_hex: "2b40172372fc65384f2f8e640fc4d546b1b20045be9187ea462432e16eed7c00",
    },
    // ❌ TEST ONLY: anyone can sign with this one. It must never reach `PRODUCTION_KEYS`.
    TrustedKey {
        kid: "k2",
        algorithm: KeyAlgorithm::Ed25519,
        public_key_hex: "8f905eebc3f15a2b161d11da0b19f30314621cc4f130710712a4c10a65bc9748",
    },
];

#[cfg(debug_assertions)]
const TRUSTED_KEYS: &[TrustedKey] = DEV_KEYS;

#[cfg(not(debug_assertions))]
const TRUSTED_KEYS: &[TrustedKey] = PRODUCTION_KEYS;

/// The one key that verifies what names no key: a two-part license, which is every license sold
/// before key ids, and a `/validate` answer without a `kid`. ❌ Never try the other keys for those.
const LEGACY_KID: &str = "k1";

/// The ids of the keys this build trusts, sent with `/activate` and `/validate` so the server can
/// sign with one of them.
pub fn trusted_kids() -> Vec<&'static str> {
    TRUSTED_KEYS.iter().map(|key| key.kid).collect()
}

fn find_key<'a>(keys: &'a [TrustedKey], kid: &str) -> Option<&'a TrustedKey> {
    keys.iter().find(|key| key.kid == kid)
}

impl TrustedKey {
    /// Whether `signature` is this key's over exactly `message`.
    fn verifies(&self, message: &[u8], signature: &[u8]) -> bool {
        match self.algorithm {
            KeyAlgorithm::Ed25519 => {
                let Some(public_key) = ed25519_key_from_hex(self.public_key_hex) else {
                    // A malformed constant, which `every_trusted_key_is_well_formed` catches in tests.
                    log::error!("The compiled-in license key {} is malformed", self.kid);
                    return false;
                };
                Signature::from_slice(signature).is_ok_and(|signature| public_key.verify(message, &signature).is_ok())
            }
        }
    }
}

/// Starts the signed bytes of a `v2` license, followed by the kid, a newline, and the payload. Must
/// match `licenseV2SignaturePrefix` in `apps/api-server/src/licensing/license.ts`. The two-part
/// format signs the bare payload, so a signature made for one format never holds in the other.
const LICENSE_V2_SIGNATURE_PREFIX: &str = "cmdr-license-v2\n";

/// Validate a license key and extract the data.
pub fn validate_license_key(license_key: &str) -> Result<LicenseData, LicenseActivationError> {
    validate_license_key_with(license_key, TRUSTED_KEYS)
}

/// The check against an explicit key list, so tests can sign with throwaway keys.
///
/// Two formats: `base64(payload).base64(signature)`, and `v2.<kid>.base64(payload).base64(signature)`.
fn validate_license_key_with(license_key: &str, keys: &[TrustedKey]) -> Result<LicenseData, LicenseActivationError> {
    let parts: Vec<&str> = license_key.trim().split('.').collect();
    let (key, signed_prefix, payload_b64, signature_b64) = match parts[..] {
        [payload, signature] => {
            // Without its key in the list, no two-part license can hold.
            let key = find_key(keys, LEGACY_KID).ok_or(LicenseActivationError::BadSignature)?;
            (key, String::new(), payload, signature)
        }
        ["v2", kid, payload, signature] => {
            let key = find_key(keys, kid).ok_or(LicenseActivationError::UnknownSigningKey)?;
            (key, keyed_prefix(LICENSE_V2_SIGNATURE_PREFIX, key), payload, signature)
        }
        _ => return Err(LicenseActivationError::InvalidFormat),
    };

    let payload = BASE64
        .decode(payload_b64)
        .map_err(|_| LicenseActivationError::BadEncoding)?;
    let signature = BASE64
        .decode(signature_b64)
        .map_err(|_| LicenseActivationError::BadEncoding)?;

    if !key.verifies(&prefixed(&signed_prefix, &payload), &signature) {
        return Err(LicenseActivationError::BadSignature);
    }

    // Parse payload
    let data: LicenseData = serde_json::from_slice(&payload).map_err(|e| {
        log::info!("License payload parse error: {}", e);
        LicenseActivationError::BadPayload
    })?;

    // allowed-log-private: `redact_email` keeps only a masked shape of the address
    log::debug!("License validated successfully for: {}", redact_email(&data.email));

    Ok(data)
}

/// The signed prefix of a format that names its key. The kid is signed too, so it can't be changed.
fn keyed_prefix(format_prefix: &str, key: &TrustedKey) -> String {
    format!("{format_prefix}{}\n", key.kid)
}

fn prefixed(prefix: &str, payload: &[u8]) -> Vec<u8> {
    [prefix.as_bytes(), payload].concat()
}

/// Signed before the payload of a `/validate` answer that names no key. Must match
/// `validationAnswerSignaturePrefix` in `apps/api-server/src/licensing/license.ts`. A license's signed
/// bytes start differently, so neither kind of signature can pass for the other.
const VALIDATION_ANSWER_SIGNATURE_PREFIX: &str = "cmdr-validation-answer-v1\n";

/// Starts the signed bytes of an answer that names its key, followed by the kid and a newline. Must
/// match `keyedValidationAnswerSignaturePrefix` in the same file.
const KEYED_VALIDATION_ANSWER_SIGNATURE_PREFIX: &str = "cmdr-validation-answer-v2\n";

/// The server's signed verdict on one license, bound to the nonce of the request that asked.
///
/// ❌ Never `deny_unknown_fields`: a newer server signs fields this build doesn't know, and refusing
/// them would cut every shipped app off from its answers (`DETAILS.md` § Signed validation answers).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedValidationAnswer {
    pub transaction_id: String,
    pub nonce: String,
    /// `active`, `expired`, or `invalid`.
    pub status: String,
    #[serde(rename = "type")]
    pub license_type: Option<String>,
    pub organization_name: Option<String>,
    pub expires_at: Option<String>,
    /// The server's clock when it signed, RFC 3339.
    pub signed_at: String,
}

/// The one field read before the signature is checked, because it says which key to check with. An
/// answer that names a key is signed under a prefix of its own, so nothing is trusted here yet.
#[derive(Deserialize)]
struct AnswerKeyId {
    #[serde(default)]
    kid: Option<String>,
}

/// Why a `/validate` answer wasn't trusted. For the log only: every variant is treated like an
/// unreachable server, which keeps the cached status.
#[derive(Debug)]
pub enum AnswerRejection {
    Unsigned,
    BadEncoding,
    BadSignature,
    BadPayload,
    /// It names a signing key this build doesn't have.
    UnknownSigningKey,
    WrongTransaction,
    WrongNonce,
}

/// Verify a signed `/validate` answer against the compiled-in keys, for this license and request.
pub fn verify_validation_answer(
    payload_b64: &str,
    signature_b64: &str,
    transaction_id: &str,
    nonce: &str,
) -> Result<SignedValidationAnswer, AnswerRejection> {
    verify_validation_answer_with(payload_b64, signature_b64, transaction_id, nonce, TRUSTED_KEYS)
}

fn verify_validation_answer_with(
    payload_b64: &str,
    signature_b64: &str,
    transaction_id: &str,
    nonce: &str,
    keys: &[TrustedKey],
) -> Result<SignedValidationAnswer, AnswerRejection> {
    let payload = BASE64.decode(payload_b64).map_err(|_| AnswerRejection::BadEncoding)?;
    let signature = BASE64.decode(signature_b64).map_err(|_| AnswerRejection::BadEncoding)?;

    let named: AnswerKeyId = serde_json::from_slice(&payload).map_err(|_| AnswerRejection::BadPayload)?;
    let (key, signed_prefix) = match named.kid {
        None => {
            let key = find_key(keys, LEGACY_KID).ok_or(AnswerRejection::BadSignature)?;
            (key, VALIDATION_ANSWER_SIGNATURE_PREFIX.to_string())
        }
        Some(kid) => {
            let key = find_key(keys, &kid).ok_or(AnswerRejection::UnknownSigningKey)?;
            (key, keyed_prefix(KEYED_VALIDATION_ANSWER_SIGNATURE_PREFIX, key))
        }
    };
    if !key.verifies(&prefixed(&signed_prefix, &payload), &signature) {
        return Err(AnswerRejection::BadSignature);
    }

    let answer: SignedValidationAnswer = serde_json::from_slice(&payload).map_err(|_| AnswerRejection::BadPayload)?;
    if answer.transaction_id != transaction_id {
        return Err(AnswerRejection::WrongTransaction);
    }
    if answer.nonce != nonce {
        return Err(AnswerRejection::WrongNonce);
    }
    Ok(answer)
}

fn ed25519_key_from_hex(public_key_hex: &str) -> Option<VerifyingKey> {
    let bytes: [u8; 32] = hex_decode(public_key_hex).ok()?.try_into().ok()?;
    VerifyingKey::from_bytes(&bytes).ok()
}

fn hex_decode(hex: &str) -> Result<Vec<u8>, ()> {
    if !hex.len().is_multiple_of(2) {
        return Err(());
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| ()))
        .collect()
}

#[cfg(test)]
#[path = "verification_test.rs"]
pub(super) mod tests;
