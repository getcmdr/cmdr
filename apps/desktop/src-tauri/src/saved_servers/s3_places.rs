//! The saved entry an S3 target describes.

use crate::network::s3_known_places;

/// The saved entry an S3 target describes, trimmed the way a dial trims it so
/// the two derive one id. ❗ `pinned: true` is only ever read for a NEW entry
/// (`s3_known_places::remember` keeps a stored pin). The target's name is the
/// ACCOUNT's, so it travels beside this, ❌ never in it.
pub(super) fn s3_place(
    provider: s3_known_places::S3ProviderChoice,
    access_key_id: String,
    bucket: Option<String>,
    auto_reconnect: bool,
) -> s3_known_places::KnownS3Place {
    s3_known_places::KnownS3Place {
        provider,
        access_key_id: access_key_id.trim().to_string(),
        bucket: bucket.map(|b| b.trim().to_string()).filter(|b| !b.is_empty()),
        auto_reconnect,
        pinned: true,
        last_connected_at: String::new(),
    }
}

#[cfg(test)]
#[path = "s3_places_test.rs"]
mod s3_places_test;
