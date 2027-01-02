//! License verification and status management.
//!
//! Uses Ed25519 signatures for offline license validation.
//! The public keys are embedded at compile time.

mod app_status;
mod device_id;
mod key_storage;
mod license_key;
mod managed_activation;
mod managed_key;
mod managed_slot;
#[cfg(any(debug_assertions, feature = "playwright-e2e"))]
mod mock;
mod offline_policy;
mod release_date;
// Only a debug build trusts the second dev key.
#[cfg(all(test, debug_assertions))]
mod rotation_rehearsal_test;
mod status_listeners;
mod third_party_notices;
mod update_slot;
mod update_terms;
#[cfg(all(test, debug_assertions))]
mod update_terms_test;
mod update_window;
mod validation_client;
mod verification;

pub use app_status::{
    ManagedLicenseState, commit_license, get_app_status, get_license_info, get_window_title, has_been_validated,
    managed_license_state, mark_commercial_reminder_dismissed, mark_expiration_modal_shown, needs_validation,
    refresh_window_title, reset_license, validate_license_async,
};
#[cfg(test)]
pub use app_status::{update_cached_status, write_cached_status_without_validation};
pub use key_storage::move_license_key_into_secret_store;
pub use license_key::{LicenseInfo, VerifyResult, own_license_info, verify_license_async};
pub use managed_activation::{ManagedLicenseChanged, on_managed_key_changed, start_managed_activation};
#[cfg(any(debug_assertions, feature = "playwright-e2e"))]
pub(crate) use mock::mocks_ended_updates;
pub use status_listeners::on_status_changed;
#[cfg(test)]
pub use third_party_notices::THIRD_PARTY_NOTICES;
pub use third_party_notices::third_party_notices_path;
pub use update_slot::UpdateTermsChanged;
pub use update_terms::{
    HeldUpdateNote, UpdateTerms, choose_updates, learn_release_date, mark_update_question_shown, note_held_update,
    note_installed_unasked, start_update_record, update_gate, update_terms,
};
pub use update_window::{HoldReason, UpdateChoice, UpdateGate, UtcDay};
pub use verification::LicenseActivationError;

use serde::{Deserialize, Serialize};

/// Redact an email for logging: "test_user_14@example.com" -> "t***@example.com"
pub(crate) fn redact_email(email: &str) -> String {
    match email.find('@') {
        Some(0) | None => "***".to_string(),
        Some(at) => format!("{}***{}", &email[..1], &email[at..]),
    }
}

/// License data encoded in the license key.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LicenseData {
    pub email: String,
    #[serde(rename = "transactionId")]
    pub transaction_id: String,
    #[serde(rename = "issuedAt")]
    pub issued_at: String,
    #[serde(rename = "type")]
    pub license_type: Option<String>,
    #[serde(rename = "organizationName")]
    pub organization_name: Option<String>,
    #[serde(rename = "shortCode")]
    pub short_code: Option<String>,
    /// RFC 3339, only on a dated license. Signed in, so the app enforces it offline.
    #[serde(rename = "expiresAt")]
    pub expires_at: Option<String>,
}

/// Type of license.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum LicenseType {
    CommercialSubscription,
    CommercialPerpetual,
}

/// Current status of the application license.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AppStatus {
    /// No license - personal use only.
    Personal {
        /// Whether to show the commercial license reminder modal.
        show_commercial_reminder: bool,
    },
    /// Active commercial license.
    Commercial {
        license_type: LicenseType,
        organization_name: Option<String>,
        expires_at: Option<String>,
    },
    /// Expired commercial license - reverted to personal.
    Expired {
        organization_name: Option<String>,
        expired_at: String,
        show_modal: bool,
    },
}

/// Convert string to LicenseType.
///
/// Legacy "supporter" keys are treated as personal (returns `None`).
pub fn string_to_license_type(s: &str) -> Option<LicenseType> {
    match s {
        "commercial_subscription" => Some(LicenseType::CommercialSubscription),
        "commercial_perpetual" => Some(LicenseType::CommercialPerpetual),
        _ => None,
    }
}
