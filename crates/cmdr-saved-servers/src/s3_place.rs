//! One S3 place the user saved: its provider choice, the entry a store keeps, and the ids it and its
//! account go by. The store itself is the app's (`crates/cmdr-network/src/s3_known_places.rs`).

use cmdr_fs::volume::VolumeId;
use cmdr_s3::{InvalidProvider, S3ConnectionParams, S3Provider};
use serde::{Deserialize, Serialize};

/// Which provider a saved S3 place is on, as the connect form's presets name
/// it. The wire and store twin of `cmdr_s3::S3Provider`.
///
/// ❗ The preset decides the endpoint, the signing region, and the addressing,
/// so only "Other" carries an endpoint at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum S3ProviderChoice {
    /// Amazon S3, in one region (`eu-west-1`).
    Aws {
        /// The endpoint's region.
        region: String,
    },
    /// Cloudflare R2, by account ID.
    R2 {
        /// The 32-hex account ID from the R2 dashboard.
        account_id: String,
    },
    /// Backblaze B2, in one region (`us-west-004`).
    B2 {
        /// The region from the bucket's S3 endpoint.
        region: String,
    },
    /// Wasabi, in one region (`eu-central-1`).
    Wasabi {
        /// The endpoint's region.
        region: String,
    },
    /// Hetzner Object Storage, in one location (`fsn1`, `nbg1`, `hel1`).
    Hetzner {
        /// The endpoint's location.
        location: String,
    },
    /// Google Cloud Storage, through its S3-compatible XML API with HMAC keys.
    Gcs,
    /// DigitalOcean Spaces, in one region (`fra1`).
    #[serde(rename = "digitalocean")]
    DigitalOcean {
        /// The endpoint's region.
        region: String,
    },
    /// Any other S3-compatible server.
    Other {
        /// `http(s)://host[:port]`, nothing after it.
        endpoint: String,
        /// The signing region; `us-east-1` when empty.
        region: Option<String>,
        /// Whether buckets go in the path rather than the host name.
        path_style: bool,
    },
}

impl S3ProviderChoice {
    /// The crate's provider, or `InvalidProvider` for an endpoint that isn't a
    /// URL. The crate checks the rest (host-safe regions, a bare endpoint).
    pub fn to_provider(&self) -> Result<S3Provider, InvalidProvider> {
        let trimmed = |text: &str| text.trim().to_string();
        Ok(match self {
            Self::Aws { region } => S3Provider::Aws {
                region: trimmed(region),
            },
            Self::R2 { account_id } => S3Provider::R2 {
                account_id: trimmed(account_id),
            },
            Self::B2 { region } => S3Provider::B2 {
                region: trimmed(region),
            },
            Self::Wasabi { region } => S3Provider::Wasabi {
                region: trimmed(region),
            },
            Self::Hetzner { location } => S3Provider::Hetzner {
                location: trimmed(location),
            },
            Self::Gcs => S3Provider::Gcs,
            Self::DigitalOcean { region } => S3Provider::DigitalOcean {
                region: trimmed(region),
            },
            Self::Other {
                endpoint,
                region,
                path_style,
            } => S3Provider::Other {
                endpoint: url::Url::parse(endpoint.trim()).map_err(|_| InvalidProvider)?,
                region: region
                    .as_deref()
                    .map(str::trim)
                    .filter(|r| !r.is_empty())
                    .map(str::to_string),
                path_style: *path_style,
            },
        })
    }
}

/// One S3 place the user has connected to, and how to reach it again.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct KnownS3Place {
    /// The provider, and with it the endpoint.
    pub provider: S3ProviderChoice,
    /// The account's key. ❗ Part of the identity.
    pub access_key_id: String,
    /// The bucket this place is, or `None` for the account root that lists the
    /// buckets. ❗ Part of the identity.
    pub bucket: Option<String>,
    /// Whether Cmdr may redial unattended when the session drops. ❗ Defaults to
    /// on, the same as SFTP's and WebDAV's.
    #[serde(default = "reconnects_automatically")]
    pub auto_reconnect: bool,
    /// Whether this place shows in the volume switcher. ❗ A `remember` never
    /// changes it on a replace (the WebDAV store's rule and reason).
    #[serde(default)]
    pub pinned: bool,
    /// When this place was last connected to, ISO 8601.
    pub last_connected_at: String,
}

impl KnownS3Place {
    /// The connection params this entry describes, "reconnect automatically"
    /// included.
    pub fn params(&self) -> Result<S3ConnectionParams, InvalidProvider> {
        let mut params = S3ConnectionParams::new(
            self.provider.to_provider()?,
            &self.access_key_id,
            self.bucket.as_deref(),
        )?;
        params.auto_reconnect = self.auto_reconnect;
        Ok(params)
    }

    /// The volume id this place is registered under, or `None` for a provider
    /// no dial could reach.
    pub fn volume_id(&self) -> Option<VolumeId> {
        let params = self.params().ok()?;
        Some(s3_place_id(&params))
    }

    /// The id of the account this place belongs to, or `None` for a provider no
    /// dial could reach.
    pub fn account_id(&self) -> Option<VolumeId> {
        let params = self.params().ok()?;
        Some(s3_account_id(&params))
    }
}

/// The id a place's params register under: `cmdr_fs::volume::s3_volume_id`.
pub fn s3_place_id(params: &S3ConnectionParams) -> VolumeId {
    cmdr_fs::volume::s3_volume_id(params.host(), params.port(), params.access_key_id(), params.bucket())
}

/// The id of the ACCOUNT a place belongs to: the account root's place id,
/// which names the account whether or not that place is saved.
pub fn s3_account_id(params: &S3ConnectionParams) -> VolumeId {
    cmdr_fs::volume::s3_volume_id(params.host(), params.port(), params.access_key_id(), None)
}

fn reconnects_automatically() -> bool {
    true
}

/// The saved entry an S3 target describes, trimmed the way a dial trims it so
/// the two derive one id. ❗ `pinned: true` is only ever read for a NEW entry
/// (the store keeps a stored pin). The target's name is the
/// ACCOUNT's, so it travels beside this, ❌ never in it.
pub fn s3_place(
    provider: S3ProviderChoice,
    access_key_id: String,
    bucket: Option<String>,
    auto_reconnect: bool,
) -> KnownS3Place {
    KnownS3Place {
        provider,
        access_key_id: access_key_id.trim().to_string(),
        bucket: bucket.map(|b| b.trim().to_string()).filter(|b| !b.is_empty()),
        auto_reconnect,
        pinned: true,
        last_connected_at: String::new(),
    }
}

#[cfg(test)]
#[path = "s3_place_test.rs"]
mod s3_place_test;
