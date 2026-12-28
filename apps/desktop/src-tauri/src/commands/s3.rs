//! The IPC surface for S3 accounts that the protocol-agnostic
//! `commands::servers` facade has no reason to widen: the secret, and whether a
//! mounted place can come back on its own.
//!
//! Pass-throughs. The connect flow lives in `cmdr_network::s3_volume_wiring`, the
//! place list in `cmdr_network::s3_known_places`, and the secret store in
//! `cmdr_network::keychain`.
//!
//! ❗ **The secret is the ACCOUNT's**: one entry per endpoint plus access key id
//! (`S3ConnectionParams::credential_service`, scoped by the key id), which every
//! bucket place under that key reads.

use cmdr_fs::volume::VolumeId;
use serde::{Deserialize, Serialize};

use cmdr_network::keychain::{self, KeychainError};
use cmdr_network::s3_known_places;
use cmdr_network::s3_volume_wiring;
use cmdr_s3::UnattendedReconnect;
use cmdr_saved_servers::{KnownS3Place, S3ProviderChoice};
use std::time::Duration;

use crate::s3_costs::{CostEstimate, CostEstimateRequest};
use cmdr_fs::deadline::{Raced, blocking_with_timeout, race_detached};

/// Whether an S3 volume can actually come back on its own as it stands. The
/// WebDAV twin (`WebdavUnattendedReconnect`), for the same reasons: ❌ never
/// derive it in the frontend from a credential check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum S3UnattendedReconnect {
    /// On, and it works.
    Possible,
    /// The switch is off.
    SwitchOff,
    /// ❗ On, and nothing is stored to redial with: the state a UI warns about.
    NoStoredSecret,
}

impl From<UnattendedReconnect> for S3UnattendedReconnect {
    fn from(answer: UnattendedReconnect) -> Self {
        match answer {
            UnattendedReconnect::Possible => Self::Possible,
            UnattendedReconnect::SwitchOff => Self::SwitchOff,
            UnattendedReconnect::NoStoredSecret => Self::NoStoredSecret,
        }
    }
}

/// The answer when the provider can't make an endpoint, so there's no key to
/// file a secret under. ❗ `Other`, ❌ not `AccessDenied`: nobody said no.
fn not_an_account() -> KeychainError {
    KeychainError::Other("the provider doesn't make an endpoint".to_string())
}

/// Saves the secret access key for one account.
///
/// ❗ **This command IS the "remember the secret" switch**, the WebDAV twin's
/// contract: `has_s3_credentials` reads it back, `delete_s3_credentials` turns
/// it off, and there's no second flag anywhere. On a blocking task: the store
/// can put a Keychain prompt in front of it.
#[tauri::command]
#[specta::specta]
pub async fn save_s3_credentials(
    provider: S3ProviderChoice,
    access_key_id: String,
    secret: String,
) -> Result<(), KeychainError> {
    let access_key_id = access_key_id.trim().to_string();
    let Some(service) = s3_volume_wiring::credential_service(&provider, &access_key_id) else {
        return Err(not_an_account());
    };
    blocking_with_timeout(
        Duration::from_secs(15),
        Err(KeychainError::store_did_not_answer()),
        move || {
            keychain::save_credentials(
                crate::secrets::store(),
                &service,
                Some(&access_key_id),
                &access_key_id,
                &secret,
            )
        },
    )
    .await
}

/// Whether a secret is stored for one account. ❗ No command hands the secret
/// itself to the frontend, which asks through `servers.rs`'s `has_server_secret`.
/// A store that didn't answer in time reads as `false`.
pub(crate) async fn has_s3_credentials(provider: S3ProviderChoice, access_key_id: String) -> bool {
    let access_key_id = access_key_id.trim().to_string();
    let Some(service) = s3_volume_wiring::credential_service(&provider, &access_key_id) else {
        return false;
    };
    blocking_with_timeout(Duration::from_secs(15), false, move || {
        keychain::has_credentials(crate::secrets::store(), &service, Some(&access_key_id))
    })
    .await
}

/// Forgets the stored secret for one account, and so for every place under it.
/// The frontend asks through `servers.rs`'s `forget_server_secret`.
pub(crate) async fn delete_s3_credentials(
    provider: S3ProviderChoice,
    access_key_id: String,
) -> Result<(), KeychainError> {
    let access_key_id = access_key_id.trim().to_string();
    let Some(service) = s3_volume_wiring::credential_service(&provider, &access_key_id) else {
        return Err(not_an_account());
    };
    blocking_with_timeout(
        Duration::from_secs(15),
        Err(KeychainError::store_did_not_answer()),
        move || keychain::delete_credentials(crate::secrets::store(), &service, Some(&access_key_id)),
    )
    .await
}

/// One saved S3 place as the frontend reads it: the stored entry plus the
/// volume id its row and its switcher entry carry, so a caller matches by id
/// rather than re-deriving one.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SavedS3Place {
    /// The place's volume id (`cmdr_fs::volume::s3_volume_id`).
    #[serde(with = "cmdr_fs::volume::stored_volume_id")]
    #[specta(type = String)]
    pub volume_id: VolumeId,
    /// The provider preset, with Other's endpoint, region, and path style.
    pub provider: S3ProviderChoice,
    /// The account's key.
    pub access_key_id: String,
    /// The bucket, or `null` for the account root.
    pub bucket: Option<String>,
    /// The name a person gave its ACCOUNT, empty when nobody did. ❗ The
    /// account's, ❌ never the place's: a bucket reads as its own name.
    pub display_name: String,
    /// The place's "Reconnect automatically" switch.
    pub auto_reconnect: bool,
    /// Whether it shows in the volume switcher.
    pub pinned: bool,
}

impl SavedS3Place {
    fn of(entry: KnownS3Place) -> Option<Self> {
        Some(Self {
            volume_id: entry.volume_id()?,
            display_name: s3_known_places::account_name(&entry),
            provider: entry.provider,
            access_key_id: entry.access_key_id,
            bucket: entry.bucket,
            auto_reconnect: entry.auto_reconnect,
            pinned: entry.pinned,
        })
    }
}

/// Every S3 place the user has saved, with its provider, for an edit sheet
/// that has to show (and resend) what identifies the place. A place whose
/// provider no longer makes an endpoint has no id, so it's left out.
/// What a copy, move, or delete about to start will cost at list prices, one
/// entry per S3 provider it touches (`crate::s3_costs`). Reads the dialog's
/// settled scan preview, never S3; the price table may come off disk, hence the
/// blocking pool and the deadline, which answers "no estimate".
#[tauri::command]
#[specta::specta]
pub async fn estimate_operation_cost(app: tauri::AppHandle, request: CostEstimateRequest) -> Vec<CostEstimate> {
    let data_dir = crate::config::resolved_app_data_dir(&app).ok();
    blocking_with_timeout(ESTIMATE_TIMEOUT, Vec::new(), move || {
        crate::s3_costs::estimate(&request, data_dir.as_deref())
    })
    .await
}

const ESTIMATE_TIMEOUT: Duration = Duration::from_secs(2);

#[tauri::command]
#[specta::specta]
pub fn get_known_s3_places() -> Vec<SavedS3Place> {
    s3_known_places::all()
        .into_iter()
        .filter_map(SavedS3Place::of)
        .collect()
}

/// A bucket's versioning state, for the delete dialog's note that deleted
/// bytes stay stored (and billed) as older versions. Mirrors
/// `cmdr_s3::volume::BucketVersioning`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum S3BucketVersioning {
    /// Every delete keeps the old bytes as a noncurrent version.
    Enabled,
    /// Paused: versions made while it was on stay.
    Suspended,
    /// Never turned on: a delete frees the bytes.
    Off,
}

impl From<cmdr_s3::volume::BucketVersioning> for S3BucketVersioning {
    fn from(state: cmdr_s3::volume::BucketVersioning) -> Self {
        use cmdr_s3::volume::BucketVersioning;
        match state {
            BucketVersioning::Enabled => Self::Enabled,
            BucketVersioning::Suspended => Self::Suspended,
            BucketVersioning::Off => Self::Off,
        }
    }
}

/// The versioning state of the bucket `path` is in on S3 volume `volume_id`.
/// `null` when it's unknown: no S3 volume under that id, the account root, a
/// refusal, or no answer. ❗ One billed request per bucket per connection
/// (`crates/cmdr-s3/src/volume/versioning.rs` caches it); ask when a delete
/// dialog opens, ❌ never poll.
#[tauri::command]
#[specta::specta]
pub async fn get_s3_bucket_versioning(volume_id: String, path: String) -> Option<S3BucketVersioning> {
    let volume_id = VolumeId::from_wire(volume_id);
    let path = crate::commands::wire_path::app_path(&path).ok().flatten()?;
    // Detached, so an answer landing after the deadline still fills the cache
    // for the next dialog.
    let asked = async move {
        s3_volume_wiring::bucket_versioning(crate::network_host::network().live.registry, &volume_id, &path).await
    };
    match race_detached(VERSIONING_TIMEOUT, asked).await {
        Raced::Answered(Ok(state)) => state.map(S3BucketVersioning::from),
        Raced::Answered(Err(_)) | Raced::StillRunning(_) => None,
    }
}

/// The dialog's line can come late, so this only bounds how long the IPC call
/// stays open: `deadline::SESSION_IO_TIMEOUT`, a live session's read budget.
const VERSIONING_TIMEOUT: Duration = cmdr_fs::deadline::SESSION_IO_TIMEOUT;

/// Whether an S3 volume can come back on its own as it stands. `null` when
/// nothing S3 is registered under that id. ❗ Reads the store: ask when a
/// banner renders, ❌ never poll.
#[tauri::command]
#[specta::specta]
pub async fn get_s3_unattended_reconnect(volume_id: String) -> Option<S3UnattendedReconnect> {
    let volume_id = VolumeId::from_wire(volume_id);
    s3_volume_wiring::unattended_reconnect(crate::network_host::network().live.registry, &volume_id)
        .await
        .map(S3UnattendedReconnect::from)
}
