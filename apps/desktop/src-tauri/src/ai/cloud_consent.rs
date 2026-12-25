//! "Allow cloud AI": the one consent every cloud LLM call needs, made STRUCTURAL.
//!
//! Nothing reaches a cloud AI service until the user turns this on. The Settings switch is the
//! UX layer; this is the enforcement. ⚠️ **The predicate has ONE caller path into the send
//! decision: [`super::manager::resolve_backend`]**, which every LLM call in the app resolves its
//! backend through (folder suggestions, search and selection translation, MCP `ai_search`, both
//! Ask Cmdr slots). Beside it, only the wake readiness snapshot (through the same resolution),
//! [`super::connection_check::check_ai_connection`], and the status command read it. Local AI
//! needs no consent: nothing leaves the Mac.
//!
//! The record lives in `main.db`'s `meta` table (`main_db::ConsentRecord::CloudAi`), and
//! every check fails CLOSED: an absent record, a stale version, an unreadable store, or a "no"
//! still held for the store all read as "not allowed".

use crate::main_db;
use std::sync::OnceLock;

use rusqlite::Connection;
use serde::Serialize;
use tauri::{AppHandle, Manager, Runtime};
use tauri_specta::Event as _;

use crate::main_db::AgentDb;
use crate::main_db::{AgentStoreError, ConsentRecord};
use crate::managed_policy::{ManagedAiRefusal, ManagedPolicy};

const LOG_TARGET: &str = "ai::cloud_consent";

/// The consent-copy version the user must have accepted for cloud AI to be allowed. **Bump this
/// whenever the `ai.cloudConsent.*` copy changes materially**, so a stale acceptance no longer
/// counts and users re-consent to the new wording. The copy lives in the frontend catalog; this
/// integer is its machine-checkable version, recorded in `main.db`.
///
/// 3: "Tell me about this" (the card's AI take, and Ask Cmdr's lookup of the same facts), whose
/// projection (`cmdr_about::model`) carries download sites, signers, owning apps, git status, and
/// Cmdr's own copy history, which version 2 never named.
///
/// 4: spreadsheets (sheet names and some rows) and office documents (some of the text of Word
/// files, presentations, and the like), for Ask Cmdr and "Tell me about this". Which of these
/// is built: `ai/DETAILS.md` § Cloud AI consent. Also names `CMDR.md`, which rail turns carried
/// all along, and the server names in the user's SSH config (`list_ssh_hosts`).
///
/// ❗ A bump also needs an answer in [`change_since`] for people coming from EACH earlier version.
pub const CLOUD_AI_CONSENT_VERSION: u32 = 4;

/// What changed in the consent copy since the version a person agreed to: which notice they read by
/// the switch when a bump turned cloud AI off for them. The words live in the frontend
/// (`lib/ai/cloud-consent-changes.ts`, a `Record` over this, so a new variant fails the typecheck
/// until it has some).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CloudAiConsentChange {
    /// Only that cloud AI may look into spreadsheets, docs, and presentations, that a continued
    /// card's AI take goes to Ask Cmdr, that Ask Cmdr may read the server names in the SSH config,
    /// and that the list names `CMDR.md`.
    Documents,
    /// Only that it and "Tell me about this" may look up facts about files (download site, signer,
    /// git status), and what's inside docs, that a continued card's AI take goes to Ask Cmdr,
    /// that Ask Cmdr may read the server names in the SSH config, and that the list names
    /// `CMDR.md`.
    FileFactsAndDocuments,
    /// Too much for one sentence, so the notice points at the full list.
    Several,
}

/// What someone who agreed to version `accepted` is told now that [`CLOUD_AI_CONSENT_VERSION`]
/// applies. The one place that maps versions to a notice.
///
/// ❗ Each arm names BOTH ends, so a bump matches none of them and
/// `every_earlier_version_is_told_what_changed` fails until each earlier version has been looked at
/// again: a notice saying "only four things are new" can stop being true for the same person at the next
/// bump. ❌ Don't write an arm with a wildcard.
fn change_since(accepted: u32) -> Option<CloudAiConsentChange> {
    match (accepted, CLOUD_AI_CONSENT_VERSION) {
        (1, 4) => Some(CloudAiConsentChange::Several),
        (2, 4) => Some(CloudAiConsentChange::FileFactsAndDocuments),
        (3, 4) => Some(CloudAiConsentChange::Documents),
        _ => None,
    }
}

/// Whether a "no" to cloud AI is still waiting to reach `main.db`.
///
/// Turning the switch off (or onboarding's "no AI" pick) clears the record in `main.db`. When
/// the store refuses that write twice, the frontend holds the answer in `settings.json`
/// (`ai.cloudConsentRevokePending`) and retries until the store takes it. It lives there
/// because `main.db` is the store that just refused. ⚠️ **Every consent check takes it**, so
/// the "no" holds on the very next check and the retry only makes the store catch up: that's
/// why it's an argument of [`has_current_cloud_consent`] rather than something a caller may
/// remember to check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevokePending {
    No,
    Yes,
}

impl RevokePending {
    /// Read fresh from `settings.json`. An absent or unreadable marker reads as `No`, since the
    /// store record is then the only answer there is; the marker only ever exists on the path
    /// where a revoke was refused.
    pub fn load<R: Runtime>(app: &AppHandle<R>) -> Self {
        if crate::settings::load_cloud_consent_revoke_pending(app) {
            Self::Yes
        } else {
            Self::No
        }
    }
}

/// Whether the user has allowed cloud AI under the CURRENT consent copy. Fails CLOSED: an absent
/// record, a stale version, an unreadable store, or a "no" still held for the store all read as
/// "not allowed".
///
/// This is the single predicate every gate calls. The organization's managed policy is one more
/// input, the way [`RevokePending`] is: when it rules out every cloud host, the answer is "not
/// allowed" whatever the record says, and the record stays untouched for when the profile goes.
/// A host list doesn't count here; it narrows where cloud AI goes, not whether the user agreed.
pub fn has_current_cloud_consent(conn: &Connection, revoke: RevokePending, policy: &ManagedPolicy) -> bool {
    policy.any_cloud_refusal().is_none()
        && revoke == RevokePending::No
        && matches!(
            main_db::get_consent(conn, ConsentRecord::CloudAi),
            Ok(Some(consent)) if consent.version == CLOUD_AI_CONSENT_VERSION
        )
}

/// [`has_current_cloud_consent`] against the live app: no agent store, a connection that won't
/// open, or anything else unreadable answers `false` with a warning.
pub(crate) fn cloud_consent_from_app<R: Runtime>(app: &AppHandle<R>) -> bool {
    let Some(db) = app.try_state::<AgentDb>() else {
        log::warn!(target: LOG_TARGET, "no agent store to read cloud AI consent from, refusing");
        return false;
    };
    match db.open_read_connection() {
        Ok(conn) => has_current_cloud_consent(&conn, RevokePending::load(app), &crate::managed_policy::current()),
        Err(e) => {
            log::warn!(target: LOG_TARGET, "reading cloud AI consent failed, refusing: {e}");
            false
        }
    }
}

// ── IPC ──────────────────────────────────────────────────────────────────────────

/// Whether the user allowed cloud AI, and the audit of what they accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CloudAiConsentStatus {
    /// True only when the user accepted the CURRENT `current_version` and no "no" is held for
    /// the store: exactly what every cloud gate answers. The one flag the switch reads.
    pub accepted: bool,
    /// The copy version the user must have accepted to be `accepted`.
    pub current_version: u32,
    /// The version the user last accepted, or `None` if never.
    pub accepted_version: Option<u32>,
    /// When the user last accepted (unix secs), or `None` if never.
    pub accepted_at: Option<i64>,
    /// Set when the organization's policy rules out every cloud host: the switch is locked off
    /// for this reason, whatever the record says.
    pub managed: Option<ManagedAiRefusal>,
    /// Set only when a copy bump is WHY cloud AI is off: an older acceptance is on record, with no
    /// held "no" and no policy over it. What changed since then, for the notice by the switch.
    pub changed: Option<CloudAiConsentChange>,
}

/// Why a consent write didn't land. The frontend re-reads the status either way; this tells it
/// whether to retry or hold a "no".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CloudAiConsentWriteError {
    /// The agent store never opened this launch, so there's nowhere to record anything.
    StoreUnavailable,
    /// `main.db` refused the write. `detail` is for logs only.
    StoreRefused { detail: String },
}

impl From<AgentStoreError> for CloudAiConsentWriteError {
    fn from(e: AgentStoreError) -> Self {
        CloudAiConsentWriteError::StoreRefused { detail: e.to_string() }
    }
}

/// Emitted after every consent write and every held-revoke change, so each window refreshes the
/// switch, the locked cloud setup, and the feature gates. No payload: listeners re-read the
/// status.
#[derive(Debug, Clone, Serialize, serde::Deserialize, specta::Type, tauri_specta::Event)]
pub struct CloudAiConsentChanged;

/// The cloud AI consent status. A missing or unreadable store reads as not accepted, so the gate
/// stays closed rather than failing open.
#[tauri::command]
#[specta::specta]
pub async fn cloud_ai_consent_status(app: AppHandle) -> CloudAiConsentStatus {
    let not_accepted = CloudAiConsentStatus {
        accepted: false,
        current_version: CLOUD_AI_CONSENT_VERSION,
        accepted_version: None,
        accepted_at: None,
        managed: crate::managed_policy::current().any_cloud_refusal(),
        changed: None,
    };
    let revoke = RevokePending::load(&app);
    let policy = crate::managed_policy::current();
    let Some(db_path) = app.try_state::<AgentDb>().map(|db| db.db_path().to_path_buf()) else {
        return not_accepted;
    };
    let read = tauri::async_runtime::spawn_blocking(move || -> Result<CloudAiConsentStatus, AgentStoreError> {
        let conn = main_db::open_read_connection(&db_path)?;
        status_from(&conn, revoke, &policy)
    })
    .await;
    match read {
        Ok(Ok(status)) => status,
        Ok(Err(e)) => {
            log::warn!(target: LOG_TARGET, "reading the cloud AI consent status failed: {e}");
            not_accepted
        }
        Err(e) => {
            log::warn!(target: LOG_TARGET, "the cloud AI consent status read didn't finish: {e}");
            not_accepted
        }
    }
}

/// The status as the store and the held "no" see it. Pure over a connection, so it's testable.
fn status_from(
    conn: &Connection,
    revoke: RevokePending,
    policy: &ManagedPolicy,
) -> Result<CloudAiConsentStatus, AgentStoreError> {
    let stored = main_db::get_consent(conn, ConsentRecord::CloudAi)?;
    let the_bump_is_why = revoke == RevokePending::No && policy.any_cloud_refusal().is_none();
    Ok(CloudAiConsentStatus {
        accepted: has_current_cloud_consent(conn, revoke, policy),
        current_version: CLOUD_AI_CONSENT_VERSION,
        accepted_version: stored.map(|c| c.version),
        accepted_at: stored.map(|c| c.at),
        managed: policy.any_cloud_refusal(),
        changed: stored.filter(|_| the_bump_is_why).and_then(|c| change_since(c.version)),
    })
}

/// Record the user's "Allow cloud AI" (timestamp + copy version). Idempotent. ❌ Only the
/// switch's own click may call this: nothing else grants consent.
#[tauri::command]
#[specta::specta]
pub async fn accept_cloud_ai_consent(app: AppHandle) -> Result<(), CloudAiConsentWriteError> {
    let now = now_secs();
    let recorded = write(&app, move |conn| accept_on(conn, now)).await;
    announce_change(&app);
    recorded
}

/// Turn cloud AI off: clear the record, then stop every in-flight cloud call (running Ask Cmdr
/// turns, rail and wake alike, and folder-suggestion streams). The cancel runs whether or not
/// the store took the clear: the user said "stop", and a refused write is held as a "no" by the
/// frontend, which closes every gate on the next check anyway. `ai.provider` stays as it is.
#[tauri::command]
#[specta::specta]
pub async fn revoke_cloud_ai_consent(app: AppHandle) -> Result<(), CloudAiConsentWriteError> {
    withdraw(&app).await
}

async fn withdraw<R: Runtime>(app: &AppHandle<R>) -> Result<(), CloudAiConsentWriteError> {
    let cleared = write(app, revoke_on).await;
    stop_in_flight_calls("cloud AI turned off");
    announce_change(app);
    cleared
}

/// The withdrawal as the app runs it, over a mock app.
#[cfg(test)]
pub(super) async fn withdraw_for_test<R: Runtime>(app: &AppHandle<R>) -> Result<(), CloudAiConsentWriteError> {
    on_withdrawn(crate::about::stop_verdicts);
    withdraw(app).await
}

/// Records the consent, and notes it in the security log when it changes the answer: a repeat
/// click on an already current consent isn't a new one.
fn accept_on(conn: &Connection, now: i64) -> Result<(), AgentStoreError> {
    let already = matches!(
        main_db::get_consent(conn, ConsentRecord::CloudAi),
        Ok(Some(consent)) if consent.version == CLOUD_AI_CONSENT_VERSION
    );
    main_db::set_cloud_ai_consent(conn, CLOUD_AI_CONSENT_VERSION, now)?;
    if !already {
        crate::security_log::record(crate::security_log::SecurityEvent::CloudAiConsentGiven);
    }
    Ok(())
}

/// Clears the consent, and notes it in the security log when there was one to clear: the
/// frontend retries a held "no" until the store takes it, and only the take is a withdrawal.
fn revoke_on(conn: &Connection) -> Result<(), AgentStoreError> {
    let had = matches!(main_db::get_consent(conn, ConsentRecord::CloudAi), Ok(Some(_)));
    main_db::clear_cloud_ai_consent(conn)?;
    if had {
        crate::security_log::record(crate::security_log::SecurityEvent::CloudAiConsentWithdrawn);
    }
    Ok(())
}

/// Tell the cloud gates that a held "no" (`ai.cloudConsentRevokePending`) was just set or let go
/// of. No value crosses: the gates read `settings.json` themselves, so the frontend calls this
/// right after saving it. A newly held "no" stops in-flight calls exactly like a revoke.
#[tauri::command]
#[specta::specta]
pub async fn cloud_ai_consent_revoke_pending_changed(app: AppHandle) {
    if RevokePending::load(&app) == RevokePending::Yes {
        stop_in_flight_calls("cloud AI turned off");
    }
    announce_change(&app);
}

/// What stops above this module when a consent goes: `lib.rs` connects the card's verdict.
static ON_WITHDRAWN: OnceLock<fn() -> usize> = OnceLock::new();

/// Connects `stop`, which ends what it has in flight and answers how many that was. ❗ It's over
/// when it returns: a withdrawal waits for it before anyone hears that cloud AI is off. `lib.rs`
/// connects it ahead of the managed policy, whose narrowing stops the same calls.
pub fn on_withdrawn(stop: fn() -> usize) {
    let _ = ON_WITHDRAWN.set(stop);
}

/// Cancel every in-flight AI call: running Ask Cmdr turns, suggestion streams, and the "Tell me
/// about this" verdict. `reason` labels
/// the log line. Translate calls are one-shot requests of a few seconds and aren't tracked: they
/// finish, and the next one refuses. Also what a narrowing managed policy runs (`super::managed`).
pub(super) fn stop_in_flight_calls(reason: &str) {
    let turns = crate::agent::chat::cancel::cancel_all();
    let streams = super::stream_registry::cancel_all();
    let verdicts = ON_WITHDRAWN.get().map_or(0, |stop| stop());
    if turns + streams + verdicts > 0 {
        log::info!(
            target: LOG_TARGET,
            "{reason}: stopped {turns} Ask Cmdr turn(s), {streams} suggestion stream(s), and {verdicts} card verdict(s)"
        );
    }
}

/// The wake loop's readiness is a cached answer, and every window shows the switch: both hear
/// about a change here.
fn announce_change<R: Runtime>(app: &AppHandle<R>) {
    crate::agent::wake::refresh_readiness(app);
    if let Err(e) = CloudAiConsentChanged.emit(app) {
        log::warn!(target: LOG_TARGET, "the cloud AI consent change didn't reach the windows: {e}");
    }
}

/// Run one consent write on a short-lived `main.db` connection off the IPC thread.
async fn write<R: Runtime, F>(app: &AppHandle<R>, op: F) -> Result<(), CloudAiConsentWriteError>
where
    F: FnOnce(&Connection) -> Result<(), AgentStoreError> + Send + 'static,
{
    let Some(db_path) = app.try_state::<AgentDb>().map(|db| db.db_path().to_path_buf()) else {
        return Err(CloudAiConsentWriteError::StoreUnavailable);
    };
    tauri::async_runtime::spawn_blocking(move || {
        let conn = main_db::open_write_connection(&db_path)?;
        op(&conn).map_err(CloudAiConsentWriteError::from)
    })
    .await
    .map_err(|e| CloudAiConsentWriteError::StoreRefused { detail: e.to_string() })?
}

fn now_secs() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed_policy::testing::{self, ALLOWED_CLOUD_AI_HOSTS, DISABLE_AI, DISABLE_CLOUD_AI};
    use crate::managed_policy::{ManagedAiRefusal, ManagedPolicy};

    fn no_policy() -> ManagedPolicy {
        ManagedPolicy::default()
    }

    /// Turning cloud AI off (or a held "no") stops the card's verdict in flight beside the
    /// turns and the suggestion streams.
    #[test]
    fn a_revoke_stops_the_cards_verdict() {
        let verdict = tokio_util::sync::CancellationToken::new();
        let _claim = crate::about::verdict::limits::LIMITS.claim(
            "cloud-consent-revoke-test",
            verdict.clone(),
            crate::about::verdict::limits::LIMITS.stops_seen(),
        );
        on_withdrawn(crate::about::stop_verdicts);
        stop_in_flight_calls("a test revoke");
        assert!(verdict.is_cancelled());
    }

    /// A policy that rules out every cloud host closes the gate over a consent the store still
    /// records, without touching the record: remove the profile and the user's own answer is back.
    #[test]
    fn a_policy_without_cloud_ai_closes_the_gate_over_a_recorded_consent() {
        let conn = migrated_conn();
        main_db::set_cloud_ai_consent(&conn, CLOUD_AI_CONSENT_VERSION, 1_780_000_000).expect("set");
        for (policy, refusal) in [
            (testing::forcing(&[DISABLE_CLOUD_AI]), ManagedAiRefusal::CloudAiOff),
            (testing::forcing(&[DISABLE_AI]), ManagedAiRefusal::AiOff),
        ] {
            assert!(!has_current_cloud_consent(&conn, RevokePending::No, &policy));
            let status = status_from(&conn, RevokePending::No, &policy).expect("status");
            assert!(!status.accepted);
            assert_eq!(status.managed, Some(refusal));
            assert_eq!(
                status.accepted_version,
                Some(CLOUD_AI_CONSENT_VERSION),
                "the record stays"
            );
        }
        assert!(has_current_cloud_consent(&conn, RevokePending::No, &no_policy()));
    }

    /// A host list narrows WHERE cloud AI goes, not whether the user agreed to it.
    #[test]
    fn a_host_list_leaves_consent_to_the_user() {
        let conn = migrated_conn();
        main_db::set_cloud_ai_consent(&conn, CLOUD_AI_CONSENT_VERSION, 1_780_000_000).expect("set");
        let listed = testing::from_values(&[(
            ALLOWED_CLOUD_AI_HOSTS,
            plist::Value::Array(vec![plist::Value::String("api.openai.com".into())]),
        )]);
        assert!(has_current_cloud_consent(&conn, RevokePending::No, &listed));
        assert_eq!(
            status_from(&conn, RevokePending::No, &listed).expect("status").managed,
            None
        );
    }

    fn migrated_conn() -> Connection {
        let conn = crate::sqlite_util::open_in_memory().expect("in-memory db");
        main_db::run_migrations(&conn, main_db::MIGRATIONS).expect("migrate");
        conn
    }

    #[test]
    fn consent_changes_reach_the_security_log_once_per_change() {
        use crate::security_log::{SecurityEvent, testing};
        let conn = migrated_conn();
        let capture = testing::capture_events();
        accept_on(&conn, 1_780_000_000).expect("accept");
        accept_on(&conn, 1_780_000_001).expect("accept again");
        revoke_on(&conn).expect("revoke");
        revoke_on(&conn).expect("revoke again");
        assert_eq!(
            capture.events(),
            vec![
                SecurityEvent::CloudAiConsentGiven,
                SecurityEvent::CloudAiConsentWithdrawn
            ]
        );
        assert!(!has_current_cloud_consent(&conn, RevokePending::No, &no_policy()));
    }

    #[test]
    fn no_record_is_not_allowed() {
        let conn = migrated_conn();
        assert!(
            !has_current_cloud_consent(&conn, RevokePending::No, &no_policy()),
            "a fresh DB with no consent record ⇒ gate closed"
        );
    }

    #[test]
    fn a_stale_copy_version_is_not_allowed() {
        let conn = migrated_conn();
        // An older accepted version no longer counts once the copy (and the constant) moved on.
        main_db::set_cloud_ai_consent(&conn, CLOUD_AI_CONSENT_VERSION.wrapping_sub(1), 1_780_000_000).expect("set");
        assert!(
            !has_current_cloud_consent(&conn, RevokePending::No, &no_policy()),
            "a stale copy version ⇒ gate closed"
        );
    }

    /// Version 2 never named what "Tell me about this" sends (download sites,
    /// signers, owning apps, git status, a look inside), so everyone who accepted
    /// it asks again.
    #[test]
    fn a_consent_from_before_tell_me_about_this_is_stale() {
        let conn = migrated_conn();
        main_db::set_cloud_ai_consent(&conn, 2, 1_780_000_000).expect("set");
        assert!(!has_current_cloud_consent(&conn, RevokePending::No, &no_policy()));
        let status = status_from(&conn, RevokePending::No, &no_policy()).expect("status");
        assert!(!status.accepted);
        assert_eq!(status.accepted_version, Some(2), "the old record stays for the audit");
    }

    /// Version 3 never named a spreadsheet's sheet names and rows, nor an office document's
    /// text, so everyone who accepted it is asked again through the same switch, and one
    /// click on it settles it.
    #[test]
    fn a_consent_from_before_spreadsheets_is_stale_until_accepted_again() {
        let conn = migrated_conn();
        main_db::set_cloud_ai_consent(&conn, 3, 1_780_000_000).expect("set");
        assert!(!has_current_cloud_consent(&conn, RevokePending::No, &no_policy()));
        let asked = status_from(&conn, RevokePending::No, &no_policy()).expect("status");
        assert!(!asked.accepted, "the switch shows off, so it asks");
        assert_eq!(asked.accepted_version, Some(3));
        assert_eq!(asked.current_version, 4);

        accept_on(&conn, 1_790_000_000).expect("accept");
        assert!(has_current_cloud_consent(&conn, RevokePending::No, &no_policy()));
        let settled = status_from(&conn, RevokePending::No, &no_policy()).expect("status");
        assert!(settled.accepted);
        assert_eq!(settled.accepted_version, Some(4));
    }

    /// ❗ Red after a `CLOUD_AI_CONSENT_VERSION` bump on purpose. Decide in `change_since` what
    /// people coming from EACH earlier version are told, and check "only four things are new" is
    /// still true for them: `ai/DETAILS.md` § Cloud AI consent.
    #[test]
    fn every_earlier_version_is_told_what_changed() {
        let undecided: Vec<u32> = (1..CLOUD_AI_CONSENT_VERSION)
            .filter(|version| change_since(*version).is_none())
            .collect();
        assert!(
            undecided.is_empty(),
            "no notice decided for people who agreed to version(s) {undecided:?} and now meet {CLOUD_AI_CONSENT_VERSION}"
        );
        assert_eq!(change_since(CLOUD_AI_CONSENT_VERSION), None);
    }

    /// The notice each earlier acceptance gets, up to the click that settles it.
    #[test]
    fn an_outdated_acceptance_says_what_changed_until_it_is_accepted_again() {
        for (version, change) in [
            (1, CloudAiConsentChange::Several),
            (2, CloudAiConsentChange::FileFactsAndDocuments),
            (3, CloudAiConsentChange::Documents),
        ] {
            let conn = migrated_conn();
            main_db::set_cloud_ai_consent(&conn, version, 1_780_000_000).expect("set");
            assert_eq!(changed(&conn, RevokePending::No, &no_policy()), Some(change));

            accept_on(&conn, 1_790_000_000).expect("accept");
            assert_eq!(changed(&conn, RevokePending::No, &no_policy()), None);
        }
    }

    /// Only a copy bump gets the notice: every other way to be off has its own reason.
    #[test]
    fn no_other_way_to_be_off_says_the_terms_changed() {
        let conn = migrated_conn();
        assert_eq!(changed(&conn, RevokePending::No, &no_policy()), None, "never agreed");

        main_db::set_cloud_ai_consent(&conn, 3, 1_780_000_000).expect("set");
        assert_eq!(
            changed(&conn, RevokePending::Yes, &no_policy()),
            None,
            "a held \"no\" is their own answer, though the store still has the record"
        );
        for policy in [DISABLE_CLOUD_AI, DISABLE_AI] {
            assert_eq!(
                changed(&conn, RevokePending::No, &testing::forcing(&[policy])),
                None,
                "the organization is why"
            );
        }

        revoke_on(&conn).expect("revoke");
        let off = status_from(&conn, RevokePending::No, &no_policy()).expect("status");
        assert_eq!(off.accepted_version, None, "turning it off leaves no record behind");
        assert_eq!(off.changed, None, "turned off by the person");

        // A newer build's acceptance, met after going back to this one.
        main_db::set_cloud_ai_consent(&conn, CLOUD_AI_CONSENT_VERSION + 1, 1_780_000_000).expect("set");
        assert_eq!(changed(&conn, RevokePending::No, &no_policy()), None);
    }

    fn changed(conn: &Connection, revoke: RevokePending, policy: &ManagedPolicy) -> Option<CloudAiConsentChange> {
        status_from(conn, revoke, policy).expect("status").changed
    }

    #[test]
    fn the_current_copy_version_is_allowed() {
        let conn = migrated_conn();
        main_db::set_cloud_ai_consent(&conn, CLOUD_AI_CONSENT_VERSION, 1_780_000_000).expect("set");
        assert!(
            has_current_cloud_consent(&conn, RevokePending::No, &no_policy()),
            "accepting the current copy ⇒ gate open"
        );
    }

    #[test]
    fn a_held_revoke_closes_the_gate_over_a_consent_the_store_still_records() {
        // The store refused the revoke, so the record is still there; the held "no" wins.
        let conn = migrated_conn();
        main_db::set_cloud_ai_consent(&conn, CLOUD_AI_CONSENT_VERSION, 1_780_000_000).expect("set");
        assert!(
            !has_current_cloud_consent(&conn, RevokePending::Yes, &no_policy()),
            "a revoke held for the store ⇒ gate closed, whatever the store still says"
        );
    }

    /// Ask Cmdr's old opt-in, at any version, is a different answer to a different question.
    #[test]
    fn a_legacy_ask_cmdr_opt_in_allows_no_cloud_ai() {
        let conn = migrated_conn();
        main_db::set_legacy_ask_cmdr_consent_for_tests(&conn, CLOUD_AI_CONSENT_VERSION, 1_780_000_000);
        main_db::set_legacy_ask_cmdr_consent_for_tests(&conn, 4, 1_780_000_000);
        assert!(!has_current_cloud_consent(&conn, RevokePending::No, &no_policy()));
    }

    #[test]
    fn the_status_reports_the_audit_and_the_same_answer_as_the_gate() {
        let conn = migrated_conn();
        main_db::set_cloud_ai_consent(&conn, CLOUD_AI_CONSENT_VERSION, 1_780_000_000).expect("set");
        let open = status_from(&conn, RevokePending::No, &no_policy()).expect("status");
        assert_eq!(
            open,
            CloudAiConsentStatus {
                accepted: true,
                current_version: CLOUD_AI_CONSENT_VERSION,
                accepted_version: Some(CLOUD_AI_CONSENT_VERSION),
                accepted_at: Some(1_780_000_000),
                managed: None,
                changed: None,
            }
        );
        // A held "no" closes it while the audit still says what the store holds.
        let held = status_from(&conn, RevokePending::Yes, &no_policy()).expect("status");
        assert!(!held.accepted);
        assert_eq!(held.accepted_version, Some(CLOUD_AI_CONSENT_VERSION));
    }
}
