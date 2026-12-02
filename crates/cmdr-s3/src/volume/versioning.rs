//! Whether a bucket keeps older versions, for the delete dialog's note that
//! deleted bytes stay stored (and billed) there: one `GetBucketVersioning` per
//! bucket per volume, cached.
//!
//! ❗ Asked only when a delete dialog opens on this place, ❌ never on connect
//! or per listing: every request costs the user money. A server's answer is
//! cached whatever it said (a key without `s3:GetBucketVersioning` would
//! otherwise pay for the same refusal on every dialog); a request that never
//! got an answer (offline, timed out) isn't, so the next dialog asks again.

use std::collections::HashMap;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison as _;
use log::debug;

use super::S3Volume;
use super::paths::{Target, target_of};
use crate::ops;
use crate::transport::QUERY_BUDGET;
use crate::xml::parse_bucket_versioning;

/// A bucket's versioning state, as `GetBucketVersioning` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BucketVersioning {
    /// Every delete or overwrite keeps the old bytes as a noncurrent version.
    Enabled,
    /// Versioning was on and is paused: versions made while it was on stay.
    Suspended,
    /// Never turned on: a delete frees the bytes.
    Off,
}

/// The per-bucket answers this volume has had. `None` is a server that
/// refused or answered something unreadable: unknown, and not asked again.
#[derive(Default)]
pub(super) struct VersioningCache(std::sync::Mutex<HashMap<String, Option<BucketVersioning>>>);

impl S3Volume {
    /// The versioning state of the bucket `path` is in, `None` when it isn't
    /// known: the account root itself, a refusal, an unreadable answer, or no
    /// answer at all. ❗ One request per bucket per volume (module doc).
    pub async fn bucket_versioning(&self, path: &AppPath) -> Option<BucketVersioning> {
        let remote = self.resolve(path).ok()?.remote;
        let bucket = match target_of(&remote) {
            Target::Account => return None,
            Target::Bucket(bucket) | Target::Key { bucket, .. } => bucket.to_owned(),
        };
        let cache = &self.inner.versioning.0;
        if let Some(known) = cache.lock_ignore_poison().get(&bucket) {
            return *known;
        }
        let client = self.clone_client().await.ok()?;
        let request = ops::get_bucket_versioning(client.profile(), &bucket).ok()?;
        let answer = match client.exchange(request, QUERY_BUDGET).await {
            Ok(answer) => answer,
            Err(_) => {
                // No error text: a transport error can name the bucket's host.
                debug!(target: "volume", "s3: GetBucketVersioning got no answer; asking again next time");
                return None;
            }
        };
        let state = if answer.status.is_success() {
            parse_bucket_versioning(&answer.text()).ok()
        } else {
            debug!(target: "volume", "s3: GetBucketVersioning answered {}", answer.status);
            None
        };
        cache.lock_ignore_poison().insert(bucket, state);
        state
    }
}
