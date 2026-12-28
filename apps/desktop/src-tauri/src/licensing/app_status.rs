//! Application license status and validation.
//!
//! This module handles:
//! - License status checking (personal, commercial)
//! - Periodic server checks, which only ever learn a signed verdict (revoked, expired, renewed)
//! - Caching that verdict, and the clock guard for time-limited licenses
//! - Mock mode for local testing
//!
//! ❗ The license an organization manages wins over the person's own while it's there, whatever it's
//! worth, and every reader here asks for it first (`managed_key.rs`). The store keys below are the
//! person's; the managed one has its own slot (`managed_slot.rs`).
//!
//! What a license is worth offline is decided in `offline_policy.rs`.

use crate::licensing::key_storage::{self, save_license_file};
use crate::licensing::license_key::{self, LicenseInfo, own_license_info};
use crate::licensing::managed_key::{self, KeyState, ManagedKey};
use crate::licensing::managed_slot;
use crate::licensing::offline_policy::{self, CachedLicenseStatus, KeyTerms, LicenseState};
use crate::licensing::status_listeners::tell_status_listeners;
use crate::licensing::verification::{LicenseActivationError, SignedValidationAnswer};
use crate::licensing::{LicenseType, string_to_license_type};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{Manager, Runtime};

/// How often to re-validate license (7 days in seconds).
const VALIDATION_INTERVAL_SECS: u64 = 7 * 24 * 60 * 60;

/// Don't re-attempt a failed periodic revalidation more often than this (seconds).
const FAILED_VALIDATION_RETRY_COOLDOWN_SECS: u64 = 60;

/// Serializes server validations so a burst of concurrent triggers coalesces into one request
/// instead of a stampede of identical ones.
static VALIDATION_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Unix timestamp of the last failed validation attempt (0 = never failed).
static LAST_FAILED_VALIDATION_AT: AtomicU64 = AtomicU64::new(0);

/// The clock guard only writes when the clock has moved on by this much, so a status check (which
/// runs often) doesn't write the store every time.
const CLOCK_HIGH_WATER_STEP_SECS: u64 = 60 * 60;

/// How often to show commercial license reminder to Personal users (30 days in seconds).
const COMMERCIAL_REMINDER_INTERVAL_SECS: u64 = 30 * 24 * 60 * 60;

/// Store keys for cached validation data.
const STORE_KEY_CACHED_STATUS: &str = "cached_license_status";
const STORE_KEY_LAST_VALIDATION: &str = "last_validation_timestamp";
const STORE_KEY_EXPIRATION_SHOWN: &str = "expiration_modal_shown";
const STORE_KEY_REMINDER_LAST_DISMISSED: &str = "commercial_reminder_last_dismissed";
/// The latest time this install has seen (Unix seconds). Time-limited licenses are judged against
/// it, so setting the clock back doesn't stretch one. A verified server answer resets it.
const STORE_KEY_CLOCK_HIGH_WATER: &str = "license_clock_high_water";

/// Why the person can't change the license, for the log and the developer-facing error text.
const MANAGED_REFUSAL: &str = "The organization manages this license";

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

/// How the license the organization manages is doing, for Settings > License.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ManagedLicenseState {
    /// It licenses this install.
    Active,
    /// It ran out.
    Expired,
    /// A short code that no server answered for yet. Cmdr keeps trying.
    WaitingForServer,
    /// Unreadable, invalid, unknown to the server, or revoked. Cmdr works as without a license.
    NotWorking,
}

/// `None`: nothing manages the license, so it's the person's own.
pub fn managed_license_state<R: Runtime>(app: &tauri::AppHandle<R>) -> Option<ManagedLicenseState> {
    let key = managed_key::current(app)?;
    if matches!(key.state, KeyState::ShortCode(_)) {
        return Some(ManagedLicenseState::WaitingForServer);
    }
    Some(match managed_status(app, &key) {
        AppStatus::Commercial { .. } => ManagedLicenseState::Active,
        AppStatus::Expired { .. } => ManagedLicenseState::Expired,
        AppStatus::Personal { .. } => ManagedLicenseState::NotWorking,
    })
}

/// The license in force, if any: the organization's while it manages one, else the person's own.
pub fn get_license_info<R: Runtime>(app: &tauri::AppHandle<R>) -> Option<LicenseInfo> {
    match managed_key::current(app) {
        Some(key) => match key.state {
            KeyState::Verified(license) => Some(license.info),
            KeyState::ShortCode(_) | KeyState::Refused => None,
        },
        None => own_license_info(app),
    }
}

/// What the managed license is worth. Never a reminder or an expiration popup: the person can't act
/// on either, so Settings > License is the one place that says anything.
fn managed_status<R: Runtime>(app: &tauri::AppHandle<R>, key: &ManagedKey) -> AppStatus {
    let unlicensed = AppStatus::Personal {
        show_commercial_reminder: false,
    };
    let KeyState::Verified(license) = &key.state else {
        return unlicensed;
    };
    let record = managed_slot::read(app, &key.binding);
    let now = current_timestamp().max(record.as_ref().map_or(0, |record| record.clock_high_water));
    let cached = record.as_ref().map(|record| &record.verdict);
    let organization_name = organization_of(cached, &license.info);
    match offline_policy::resolve_license_state(&terms_of(&license.info), cached, now) {
        LicenseState::Active {
            license_type,
            expires_at,
        } => AppStatus::Commercial {
            license_type,
            organization_name,
            expires_at,
        },
        LicenseState::Expired { expired_at } => AppStatus::Expired {
            organization_name,
            expired_at,
            show_modal: false,
        },
        LicenseState::Unlicensed => unlicensed,
    }
}

fn terms_of(info: &LicenseInfo) -> KeyTerms {
    KeyTerms {
        license_type: info.license_type.as_deref().and_then(string_to_license_type),
        expires_at: info.expires_at.clone(),
    }
}

/// The server's name for the organization wins over the key's.
fn organization_of(cached: Option<&CachedLicenseStatus>, info: &LicenseInfo) -> Option<String> {
    cached
        .and_then(|cached| cached.organization_name.clone())
        .or_else(|| info.organization_name.clone())
}

/// Get the current application status.
///
/// Priority:
/// 1. Check for mock mode (debug and E2E builds only)
/// 2. Check for a license the organization manages
/// 3. Check for stored license key
/// 4. Validate with server if needed (every 7 days)
/// 5. Fall back to cached status or personal use
pub fn get_app_status<R: Runtime>(app: &tauri::AppHandle<R>) -> AppStatus {
    // In debug and E2E builds, check for mock mode first
    #[cfg(any(debug_assertions, feature = "playwright-e2e"))]
    if let Some(status) = get_mock_status(app) {
        return status;
    }

    if let Some(key) = managed_key::current(app) {
        return managed_status(app, &key);
    }

    // Check for a valid license key
    let license_info = match own_license_info(app) {
        Some(info) => info,
        None => {
            return AppStatus::Personal {
                show_commercial_reminder: should_show_commercial_reminder(app),
            };
        }
    };

    // Get cached status
    get_cached_or_validate(app, &license_info)
}

/// Check if license needs re-validation (called by frontend to trigger async validation). Never for
/// a managed one, which `managed_activation.rs` keeps up to date by itself.
pub fn needs_validation<R: Runtime>(app: &tauri::AppHandle<R>) -> bool {
    // In mock mode, skip server validation entirely
    #[cfg(any(debug_assertions, feature = "playwright-e2e"))]
    if std::env::var("CMDR_MOCK_LICENSE").is_ok() {
        return false;
    }

    !managed_key::is_managed() && own_needs_validation(app)
}

fn own_needs_validation<R: Runtime>(app: &tauri::AppHandle<R>) -> bool {
    let store = match key_storage::license_store(app) {
        Ok(s) => s,
        Err(_) => return true,
    };

    let last_validation: Option<u64> = store.get(STORE_KEY_LAST_VALIDATION).and_then(|v| v.as_u64());
    let now = current_timestamp();

    match last_validation {
        Some(ts) => now.saturating_sub(ts) > VALIDATION_INTERVAL_SECS,
        None => true,
    }
}

/// Check if a server validation has ever completed successfully.
/// Returns false if no `last_validation_timestamp` exists (license was committed locally but never
/// server-verified).
pub fn has_been_validated<R: Runtime>(app: &tauri::AppHandle<R>) -> bool {
    if let Some(key) = managed_key::current(app) {
        return managed_slot::read(app, &key.binding).is_some_and(|record| record.validated_at.is_some());
    }
    let store = match key_storage::license_store(app) {
        Ok(s) => s,
        Err(_) => return false,
    };
    store.get(STORE_KEY_LAST_VALIDATION).and_then(|v| v.as_u64()).is_some()
}

/// Validate the person's own license with the server, and return the updated status. A given
/// `transaction_id` is used directly (before a commit); `None` reads the stored license (the 7-day
/// re-validation). While the organization manages the license there's nothing to ask here: no request
/// goes out, `None` answers the status in force, and an activation is refused.
pub async fn validate_license_async<R: Runtime>(
    app: &tauri::AppHandle<R>,
    transaction_id: Option<&str>,
) -> Result<AppStatus, String> {
    use crate::licensing::validation_client::ValidationOutcome;

    // In debug and E2E builds, check for mock mode first
    #[cfg(any(debug_assertions, feature = "playwright-e2e"))]
    if let Some(status) = get_mock_status(app) {
        return Ok(status);
    }

    if managed_key::is_managed() {
        return match transaction_id {
            None => Ok(get_app_status(app)),
            Some(_) => Err(MANAGED_REFUSAL.to_string()),
        };
    }

    // Resolve the transaction ID: use explicit parameter or fall back to stored license
    let resolved_transaction_id = match transaction_id {
        Some(id) => id.to_string(),
        None => match own_license_info(app) {
            Some(info) => info.transaction_id,
            None => {
                return Ok(AppStatus::Personal {
                    show_commercial_reminder: should_show_commercial_reminder(app),
                });
            }
        },
    };

    // Single-flight: hold the lock across the server call so concurrent triggers (multiple
    // windows firing validation at startup) coalesce instead of stampeding the server.
    let _guard = VALIDATION_LOCK.lock().await;

    // Periodic revalidation (no explicit transaction ID) can short-circuit; explicit activation
    // always goes through.
    if transaction_id.is_none() {
        if !own_needs_validation(app) {
            // Another caller validated successfully while we waited for the lock.
            return Ok(get_app_status(app));
        }
        if failed_validation_recently(LAST_FAILED_VALIDATION_AT.load(Ordering::Relaxed), current_timestamp()) {
            log::debug!(
                "Skipping license revalidation: last attempt failed under {FAILED_VALIDATION_RETRY_COOLDOWN_SECS}s ago"
            );
            return Err("Couldn't reach the license server".to_string());
        }
    }

    // Call the license server
    let outcome = crate::licensing::validation_client::validate_with_server(&resolved_transaction_id).await;

    match outcome {
        ValidationOutcome::Success(answer) => {
            LAST_FAILED_VALIDATION_AT.store(0, Ordering::Relaxed);
            // About a key being entered, which `commit_license` refuses now, so the answer mustn't
            // become the verdict on the license the person already has.
            if transaction_id.is_some() && managed_key::is_managed() {
                return Err(MANAGED_REFUSAL.to_string());
            }
            let license_type = answer.license_type.as_deref().and_then(string_to_license_type);

            // The server signed a definitive answer for this request: cache it, and take its clock
            // as the truth (this is also how a clock that ran ahead gets corrected).
            update_cached_status(
                app,
                &answer.status,
                license_type,
                answer.organization_name.clone(),
                answer.expires_at.clone(),
            );
            if let Some(server_now) = offline_policy::parse_timestamp(&answer.signed_at) {
                set_clock_high_water(app, server_now);
            }

            // The answer is about the person's own license, which the organization's may have replaced
            // while it was on its way.
            if managed_key::is_managed() {
                return Ok(get_app_status(app));
            }
            Ok(response_to_app_status(app, &answer))
        }
        ValidationOutcome::Unverified => {
            // validation_client logged why. An answer we can't verify changes nothing.
            LAST_FAILED_VALIDATION_AT.store(current_timestamp(), Ordering::Relaxed);
            Err("Couldn't verify the license server's answer".to_string())
        }
        ValidationOutcome::UpstreamError => {
            LAST_FAILED_VALIDATION_AT.store(current_timestamp(), Ordering::Relaxed);
            log::warn!("License server couldn't reach Paddle");
            Err("License server couldn't reach payment provider".to_string())
        }
        ValidationOutcome::NetworkError => {
            // validation_client already logged the error with detail; don't log it twice.
            LAST_FAILED_VALIDATION_AT.store(current_timestamp(), Ordering::Relaxed);
            Err("Couldn't reach the license server".to_string())
        }
    }
}

/// True when a validation attempt failed less than the cooldown ago.
fn failed_validation_recently(last_failed_at: u64, now: u64) -> bool {
    last_failed_at != 0 && now.saturating_sub(last_failed_at) < FAILED_VALIDATION_RETRY_COOLDOWN_SECS
}

/// Convert validation response to AppStatus.
fn response_to_app_status<R: Runtime>(app: &tauri::AppHandle<R>, resp: &SignedValidationAnswer) -> AppStatus {
    let license_type = resp.license_type.as_deref().and_then(string_to_license_type);
    to_app_status(
        app,
        &resp.status,
        license_type,
        resp.organization_name.clone(),
        resp.expires_at.clone(),
    )
}

/// Shared logic for converting a status string + license metadata into AppStatus.
fn to_app_status<R: Runtime>(
    app: &tauri::AppHandle<R>,
    status: &str,
    license_type: Option<LicenseType>,
    organization_name: Option<String>,
    expires_at: Option<String>,
) -> AppStatus {
    match status {
        "active" => match license_type {
            Some(lt) => AppStatus::Commercial {
                license_type: lt,
                organization_name,
                expires_at,
            },
            None => AppStatus::Personal {
                show_commercial_reminder: should_show_commercial_reminder(app),
            },
        },
        "expired" => {
            let show_modal = !expiration_modal_shown(app);
            AppStatus::Expired {
                organization_name,
                expired_at: expires_at.unwrap_or_else(|| "unknown".to_string()),
                show_modal,
            }
        }
        _ => AppStatus::Personal {
            show_commercial_reminder: should_show_commercial_reminder(app),
        },
    }
}

/// The status from the signed key and the last verified server answer, with no network involved.
/// `offline_policy::resolve_license_state` makes the call; this adds the store reads and UI flags.
fn get_cached_or_validate<R: Runtime>(app: &tauri::AppHandle<R>, license_info: &LicenseInfo) -> AppStatus {
    let cached: Option<CachedLicenseStatus> = key_storage::license_store(app)
        .ok()
        .and_then(|store| store.get(STORE_KEY_CACHED_STATUS))
        .and_then(|v| serde_json::from_value(v).ok());

    let organization_name = organization_of(cached.as_ref(), license_info);

    match offline_policy::resolve_license_state(&terms_of(license_info), cached.as_ref(), effective_now(app)) {
        LicenseState::Active {
            license_type,
            expires_at,
        } => AppStatus::Commercial {
            license_type,
            organization_name,
            expires_at,
        },
        LicenseState::Expired { expired_at } => AppStatus::Expired {
            organization_name,
            expired_at,
            show_modal: !expiration_modal_shown(app),
        },
        LicenseState::Unlicensed => AppStatus::Personal {
            show_commercial_reminder: should_show_commercial_reminder(app),
        },
    }
}

/// The clock-guarded "now": the later of the system clock and the latest time this install has
/// seen, so winding the clock back can't stretch a time-limited license. Perpetual licenses don't
/// read the clock at all.
fn effective_now<R: Runtime>(app: &tauri::AppHandle<R>) -> u64 {
    let now = current_timestamp();
    let Ok(store) = key_storage::license_store(app) else {
        return now;
    };
    let high_water = store
        .get(STORE_KEY_CLOCK_HIGH_WATER)
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    if now >= high_water.saturating_add(CLOCK_HIGH_WATER_STEP_SECS) {
        store.set(STORE_KEY_CLOCK_HIGH_WATER, serde_json::json!(now));
        save_license_file(&store);
    }
    now.max(high_water)
}

/// Replace the clock guard with the server's signed time.
fn set_clock_high_water<R: Runtime>(app: &tauri::AppHandle<R>, timestamp: u64) {
    if let Ok(store) = key_storage::license_store(app) {
        store.set(STORE_KEY_CLOCK_HIGH_WATER, serde_json::json!(timestamp));
        save_license_file(&store);
    }
}

/// Check if expiration modal has been shown for current expiration.
fn expiration_modal_shown<R: Runtime>(app: &tauri::AppHandle<R>) -> bool {
    let store = match key_storage::license_store(app) {
        Ok(s) => s,
        Err(_) => return false,
    };
    store
        .get(STORE_KEY_EXPIRATION_SHOWN)
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Mark expiration modal as shown.
pub fn mark_expiration_modal_shown(app: &tauri::AppHandle) {
    if let Ok(store) = key_storage::license_store(app) {
        store.set(STORE_KEY_EXPIRATION_SHOWN, serde_json::json!(true));
        save_license_file(&store);
    }
}

/// Check if we should show the commercial license reminder.
/// Returns true if 30+ days have passed since the last dismissal or first launch.
fn should_show_commercial_reminder<R: Runtime>(app: &tauri::AppHandle<R>) -> bool {
    let store = match key_storage::license_store(app) {
        Ok(s) => s,
        Err(_) => return false, // Can't check, don't show
    };

    let last_dismissed: Option<u64> = store.get(STORE_KEY_REMINDER_LAST_DISMISSED).and_then(|v| v.as_u64());

    match last_dismissed {
        Some(ts) => {
            let now = current_timestamp();
            now.saturating_sub(ts) >= COMMERCIAL_REMINDER_INTERVAL_SECS
        }
        None => {
            // First time seeing this user - initialize the timer to now
            // so they won't see the reminder until 30 days from now
            store.set(
                STORE_KEY_REMINDER_LAST_DISMISSED,
                serde_json::json!(current_timestamp()),
            );
            save_license_file(&store);
            false
        }
    }
}

/// Mark commercial reminder as dismissed (resets the 30-day timer).
pub fn mark_commercial_reminder_dismissed(app: &tauri::AppHandle) {
    if let Ok(store) = key_storage::license_store(app) {
        store.set(
            STORE_KEY_REMINDER_LAST_DISMISSED,
            serde_json::json!(current_timestamp()),
        );
        save_license_file(&store);
    }
}

/// Persist a verified license key and seed the cached status from it.
/// This is the "save it" step: only call after verification confirms the key is good
/// (or on network fallback when the key is crypto-valid but the server is unreachable).
/// On `Err`, nothing was stored. Refused while the organization manages the license: the person's own
/// would be stored and not used, which looks like a broken activation.
pub fn commit_license<R: Runtime>(
    app: &tauri::AppHandle<R>,
    license_key: &str,
    short_code: Option<&str>,
) -> Result<LicenseInfo, LicenseActivationError> {
    if managed_key::is_managed() {
        return Err(LicenseActivationError::StorageError {
            detail: MANAGED_REFUSAL.to_string(),
        });
    }
    let info = license_key::store_license(app, license_key, short_code)?;

    // Write an initial cached status so get_app_status returns the correct license type
    // even before server validation. Deliberately does NOT write last_validation_timestamp,
    // so needs_validation() returns true and the frontend can detect "pending verification."
    let license_type = info.license_type.as_deref().and_then(string_to_license_type);
    write_cached_status_without_validation(
        app,
        "active",
        license_type,
        info.organization_name.clone(),
        info.expires_at.clone(),
    );

    Ok(info)
}

/// Write cached license status without marking it as server-validated.
/// Used by `commit_license` so the app shows the correct license type immediately,
/// while `needs_validation()` still returns true (triggering server verification on next launch).
pub fn write_cached_status_without_validation<R: Runtime>(
    app: &tauri::AppHandle<R>,
    status: &str,
    license_type: Option<LicenseType>,
    organization_name: Option<String>,
    expires_at: Option<String>,
) {
    let cached = CachedLicenseStatus {
        status: status.to_string(),
        license_type,
        organization_name,
        expires_at,
        cached_at: current_timestamp(),
    };
    save_cached_status(app, &cached, None);
}

/// Update cached license status from server response.
pub fn update_cached_status<R: Runtime>(
    app: &tauri::AppHandle<R>,
    status: &str,
    license_type: Option<LicenseType>,
    organization_name: Option<String>,
    expires_at: Option<String>,
) {
    let cached = CachedLicenseStatus {
        status: status.to_string(),
        license_type,
        organization_name,
        expires_at,
        cached_at: current_timestamp(),
    };
    save_cached_status(app, &cached, Some(current_timestamp()));
}

/// Saves `cached` as the status, with `validated_at` when the server just answered, and shows it.
fn save_cached_status<R: Runtime>(app: &tauri::AppHandle<R>, cached: &CachedLicenseStatus, validated_at: Option<u64>) {
    if let Ok(store) = key_storage::license_store(app) {
        store.set(STORE_KEY_CACHED_STATUS, serde_json::json!(cached));
        if let Some(validated_at) = validated_at {
            store.set(STORE_KEY_LAST_VALIDATION, serde_json::json!(validated_at));
        }

        // Reset expiration shown flag if status changes from expired
        if cached.status != "expired" {
            store.delete(STORE_KEY_EXPIRATION_SHOWN);
        }
        save_license_file(&store);
    }

    refresh_window_title(app);
}

/// The main window's OS-level title, from the licence status. This is the one
/// Mission Control and the Window menu read; the in-app title bar draws its own
/// from the same catalog key (`routes/(main)/+page.svelte`), so a language
/// switch moves it live without a round-trip here.
///
/// Reads the catalog through [`crate::intl::menu_t`] rather than the webview's
/// `t()`: `lib.rs` sets this title during `setup`, before any frontend code
/// runs. A commercial licence gets the bare product name, which is a brand and
/// so carries no catalog key.
pub fn get_window_title(status: &AppStatus) -> String {
    match status {
        AppStatus::Personal { .. } | AppStatus::Expired { .. } => {
            crate::intl::menu_t("licensing.windowTitle.personalUse")
        }
        AppStatus::Commercial { .. } => "Cmdr".to_string(),
    }
}

/// Re-reads the licence status and re-applies the main window's OS-level title.
///
/// The in-app title bar is reactive and follows the status by itself; the OS-level one is a
/// `set_title` call and stays wherever it was last put. Every write to the cached status calls
/// this, so the two can't drift apart within a session. Without it, someone activating a licence
/// kept "Cmdr – Personal use only" in the Dock's window list, Mission Control, and the Window
/// menu until the next launch.
///
/// Whoever else shows the status hears it first (`status_listeners.rs`): the menu bar item's first
/// row and tooltip say the same.
///
/// A no-op before the main window exists, so `setup` can call it on the way past.
pub fn refresh_window_title<R: Runtime>(app: &tauri::AppHandle<R>) {
    tell_status_listeners();
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let title = get_window_title(&get_app_status(app));
    if let Err(e) = window.set_title(&title) {
        log::warn!("Couldn't update the main window title: {}", e);
    }
}

/// Reset the person's own license data, returning the app to unlicensed (Personal) state. Does nothing
/// while the organization manages the license: theirs isn't the person's to remove, and the person's
/// own waits untouched.
pub fn reset_license<R: Runtime>(app: &tauri::AppHandle<R>) {
    if managed_key::is_managed() {
        log::info!("Kept the license as it is: {MANAGED_REFUSAL}");
        return;
    }
    license_key::clear_license_cache();
    key_storage::clear_stored_license(app);
    if let Ok(store) = key_storage::license_store(app) {
        store.delete(STORE_KEY_CACHED_STATUS);
        store.delete(STORE_KEY_LAST_VALIDATION);
        store.delete(STORE_KEY_EXPIRATION_SHOWN);
        store.delete(STORE_KEY_REMINDER_LAST_DISMISSED);
        store.delete(STORE_KEY_CLOCK_HIGH_WATER);
        save_license_file(&store);
    }

    refresh_window_title(app);
}

pub(super) fn current_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs()
}

// ============================================================================
// Mock mode for local testing (debug and E2E builds only)
// ============================================================================

/// Get mock status from environment variable.
///
/// Compiled into debug builds and `playwright-e2e` builds: the i18n screenshot run drives its
/// license surfaces through this on the release-profile E2E binary. Neither ships, so a stray
/// `CMDR_MOCK_LICENSE` can never unlock a user's install.
///
/// Set CMDR_MOCK_LICENSE to one of:
/// - "personal" - No license (no reminder)
/// - "personal_reminder" - No license (shows commercial reminder modal)
/// - "commercial" - Active commercial subscription
/// - "perpetual" - Active perpetual license
/// - "expired" - Expired subscription (shows modal)
/// - "expired_no_modal" - Expired subscription (modal already shown)
#[cfg(any(debug_assertions, feature = "playwright-e2e"))]
fn get_mock_status<R: Runtime>(_app: &tauri::AppHandle<R>) -> Option<AppStatus> {
    let mock_value = std::env::var("CMDR_MOCK_LICENSE").ok()?;

    match mock_value.to_lowercase().as_str() {
        "personal" => Some(AppStatus::Personal {
            show_commercial_reminder: false,
        }),
        "personal_reminder" => Some(AppStatus::Personal {
            show_commercial_reminder: true,
        }),
        // Legacy: treat "supporter" / "supporter_reminder" as Personal
        "supporter" => Some(AppStatus::Personal {
            show_commercial_reminder: false,
        }),
        "supporter_reminder" => Some(AppStatus::Personal {
            show_commercial_reminder: true,
        }),
        "commercial" => Some(AppStatus::Commercial {
            license_type: LicenseType::CommercialSubscription,
            organization_name: Some("Test Corporation".to_string()),
            expires_at: Some("2027-01-10T00:00:00Z".to_string()),
        }),
        "perpetual" => Some(AppStatus::Commercial {
            license_type: LicenseType::CommercialPerpetual,
            organization_name: Some("Perpetual Inc.".to_string()),
            expires_at: None,
        }),
        "expired" => Some(AppStatus::Expired {
            organization_name: Some("Expired Corp".to_string()),
            expired_at: "2026-01-01T00:00:00Z".to_string(),
            show_modal: true,
        }),
        "expired_no_modal" => Some(AppStatus::Expired {
            organization_name: Some("Expired Corp".to_string()),
            expired_at: "2026-01-01T00:00:00Z".to_string(),
            show_modal: false,
        }),
        _ => None,
    }
}

#[cfg(test)]
#[path = "app_status_test.rs"]
mod tests;
