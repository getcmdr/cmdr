//! [`SourceVersion`]: which version of a file a read stream was reading, kept so
//! a copy can carry on from the byte it got to after a long outage, once the
//! backend proves the file is still that version
//! ([`Volume::resume_read_stream`](super::Volume::resume_read_stream)).

use std::any::Any;
use std::sync::Arc;

/// Which version of a file a [`VolumeReadStream`](super::VolumeReadStream) is
/// reading, in whatever terms its backend can check again later: SMB's
/// identity, length, and write and change times, an object store's ETag, a
/// local file's inode and change time.
///
/// Opaque to everyone but the backend that made it: the engine keeps it and
/// hands it back, and only that backend reads it
/// ([`downcast_ref`](Self::downcast_ref)). A version some other backend made
/// reads as `None` there, and the resume refuses as `NotSupported`.
///
/// In memory only, for one operation: nothing persists it, so it needs no
/// stable shape.
#[derive(Clone)]
pub struct SourceVersion {
    version: Arc<dyn Any + Send + Sync>,
    /// Whether a later stream's version is the same file, for a version that
    /// carries its rule ([`comparable`](Self::comparable)).
    judge: Option<fn(&SourceVersion, &SourceVersion) -> bool>,
}

/// A [`comparable`](SourceVersion::comparable) version: the value, and its
/// backend's rule for "the same file".
struct Comparable<T> {
    value: T,
    same: fn(&T, &T) -> bool,
}

impl SourceVersion {
    /// A version only `T`'s backend can read back: it proves the file itself
    /// in its own `resume_read_stream` (SMB, through smb2's resume).
    pub fn new<T: Any + Send + Sync>(version: T) -> Self {
        Self {
            version: Arc::new(version),
            judge: None,
        }
    }

    /// A version that says whether a later read saw the same file
    /// (`same(was, now)`), so the trait's default
    /// [`resume_read_stream`](super::Volume::resume_read_stream) carries a copy
    /// on for its backend: an offset open, then this rule against the version
    /// the new stream names. For a backend whose offset open learns the
    /// version anyway (S3, WebDAV, NFS, SFTP).
    pub fn comparable<T: Any + Send + Sync>(version: T, same: fn(&T, &T) -> bool) -> Self {
        Self {
            version: Arc::new(Comparable { value: version, same }),
            judge: Some(judge::<T>),
        }
    }

    /// The version as its backend made it, or `None` when another backend did.
    #[must_use]
    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        self.version.downcast_ref::<T>().or_else(|| {
            self.version
                .downcast_ref::<Comparable<T>>()
                .map(|comparable| &comparable.value)
        })
    }

    /// Whether `now`, named by a later stream, is this same file: `None` for a
    /// version that carries no rule ([`new`](Self::new)).
    #[must_use]
    pub fn is_same_as(&self, now: &SourceVersion) -> Option<bool> {
        self.judge.map(|judge| judge(self, now))
    }
}

/// [`SourceVersion::is_same_as`] for a `T` version: `was`'s rule over both
/// values, and never the same across two kinds of version.
fn judge<T: Any>(was: &SourceVersion, now: &SourceVersion) -> bool {
    let Some(was) = was.version.downcast_ref::<Comparable<T>>() else {
        return false;
    };
    now.downcast_ref::<T>().is_some_and(|now| (was.same)(&was.value, now))
}

/// Which version of an HTTP entity a GET read, as the server named it: what an
/// object store or a WebDAV server can prove again on a ranged GET.
///
/// A strong ETag when the server gave one (two answers with the same strong
/// ETag carry the same bytes, RFC 9110 § 8.8.3), else the `Last-Modified`
/// date, and the full length either way. A weak ETag (`W/"…"`) promises only
/// "equivalent", so the same one proves nothing, while another one still says the
/// file changed.
///
/// ❗ The date counts only when it's older than the answer (RFC 9110 § 8.8.2.2): it has
/// whole seconds, so a file written again in the second it was read keeps its date,
/// and a download carried on from there would join two versions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpEntityVersion {
    etag: Option<EntityTag>,
    last_modified: Option<String>,
    length: u64,
}

/// An `ETag`, as the server sent it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct EntityTag {
    /// What's between the quotes, and the quotes.
    opaque: String,
    strong: bool,
}

/// What a GET's answer says about which version of the file it is, each header as it came.
// DEFAULT-OK: no header named is "nothing said", which proves nothing.
#[derive(Clone, Copy, Debug, Default)]
pub struct HttpValidators<'a> {
    /// `ETag`.
    pub etag: Option<&'a str>,
    /// `Last-Modified`.
    pub last_modified: Option<&'a str>,
    /// `Date`: when the server answered, by its own clock.
    pub date: Option<&'a str>,
}

impl HttpEntityVersion {
    /// The version a response's headers and its full `length` name, or `None`
    /// when they name too little to prove the entity unchanged later (no strong
    /// ETag, and no date older than the answer).
    #[must_use]
    pub fn of(said: HttpValidators<'_>, length: u64) -> Option<Self> {
        let trimmed = |value: Option<&str>| value.map(str::trim).filter(|it| !it.is_empty()).map(str::to_owned);
        let etag = trimmed(said.etag).map(|etag| match etag.strip_prefix("W/") {
            Some(opaque) => EntityTag {
                opaque: opaque.to_owned(),
                strong: false,
            },
            None => EntityTag {
                opaque: etag,
                strong: true,
            },
        });
        // Both are the same clock's, in the one format a server may send.
        let answered_at = trimmed(said.date);
        let last_modified = trimmed(said.last_modified).filter(|date| answered_at.is_some_and(|now| now != *date));
        if last_modified.is_none() && !etag.as_ref().is_some_and(|etag| etag.strong) {
            return None;
        }
        Some(Self {
            etag,
            last_modified,
            length,
        })
    }

    /// Whether `now`, read off a later response, is this same entity: the
    /// same length, and the same strong ETag when this one had one, else the
    /// same date with no other ETag.
    #[must_use]
    pub fn is_same_as(&self, now: &Self) -> bool {
        if self.length != now.length {
            return false;
        }
        match (&self.etag, &now.etag) {
            (Some(was), now) if was.strong => now.as_ref() == Some(was),
            (Some(was), Some(now)) if was.opaque != now.opaque => false,
            _ => self.last_modified.is_some() && self.last_modified == now.last_modified,
        }
    }
}

impl std::fmt::Debug for SourceVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // What's inside is the backend's, and may name a path.
        f.write_str("SourceVersion(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::{HttpEntityVersion, HttpValidators};

    const MODIFIED: &str = "Mon, 02 Nov 2026 10:00:00 GMT";
    const LATER: &str = "Mon, 02 Nov 2026 10:00:01 GMT";

    fn version(etag: Option<&str>, last_modified: Option<&str>, length: u64) -> Option<HttpEntityVersion> {
        let said = HttpValidators {
            etag,
            last_modified,
            date: Some("Tue, 03 Nov 2026 08:00:00 GMT"),
        };
        HttpEntityVersion::of(said, length)
    }

    #[test]
    fn a_strong_etag_decides_and_the_same_weak_one_never_counts() {
        let was = version(Some("\"abc\""), Some(MODIFIED), 10).unwrap();
        let same = version(Some("\"abc\""), Some(LATER), 10).unwrap();
        let rewritten = version(Some("\"abd\""), Some(MODIFIED), 10).unwrap();
        assert!(was.is_same_as(&same), "the same strong ETag is the same bytes");
        assert!(!was.is_same_as(&rewritten), "a new strong ETag is a new entity");
        let weakened = version(Some("W/\"abc\""), Some(MODIFIED), 10).unwrap();
        assert!(!was.is_same_as(&weakened), "the proof is gone");
        assert!(
            version(Some("W/\"abc\""), None, 10).is_none(),
            "a weak ETag alone proves nothing"
        );
    }

    #[test]
    fn without_a_strong_etag_the_date_and_length_decide() {
        let was = version(Some("W/\"x\""), Some(MODIFIED), 10).unwrap();
        assert!(was.is_same_as(&version(None, Some(MODIFIED), 10).unwrap()));
        assert!(!was.is_same_as(&version(None, Some(LATER), 10).unwrap()));
        assert!(!was.is_same_as(&version(None, Some(MODIFIED), 11).unwrap()));
        assert!(version(None, None, 10).is_none(), "nothing named, nothing to prove");
    }

    /// A proxy that compresses weakens every ETag, and another one still says another file.
    #[test]
    fn another_weak_etag_is_another_file_whatever_the_date() {
        let was = version(Some("W/\"x\""), Some(MODIFIED), 10).unwrap();
        assert!(!was.is_same_as(&version(Some("W/\"y\""), Some(MODIFIED), 10).unwrap()));
        assert!(was.is_same_as(&version(Some("W/\"x\""), Some(MODIFIED), 10).unwrap()));
        assert!(was.is_same_as(&version(Some("\"x\""), Some(MODIFIED), 10).unwrap()));
    }

    /// Written again within that second, the file would keep its date, and its length may match.
    #[test]
    fn a_date_from_the_second_of_the_answer_proves_nothing() {
        let said = HttpValidators {
            etag: None,
            last_modified: Some(MODIFIED),
            date: Some(MODIFIED),
        };
        assert!(HttpEntityVersion::of(said, 10).is_none());
        assert!(HttpEntityVersion::of(HttpValidators { date: None, ..said }, 10).is_none());
        let a_second_on = HttpValidators {
            date: Some(LATER),
            ..said
        };
        assert!(HttpEntityVersion::of(a_second_on, 10).is_some());
    }
}

#[cfg(test)]
mod comparable_tests {
    use super::{HttpEntityVersion, HttpValidators, SourceVersion};

    fn http(etag: &str) -> SourceVersion {
        let said = HttpValidators {
            etag: Some(etag),
            ..HttpValidators::default()
        };
        SourceVersion::comparable(HttpEntityVersion::of(said, 10).unwrap(), HttpEntityVersion::is_same_as)
    }

    #[test]
    fn a_comparable_version_judges_a_later_one_by_its_own_rule() {
        assert_eq!(http("\"a\"").is_same_as(&http("\"a\"")), Some(true));
        assert_eq!(http("\"a\"").is_same_as(&http("\"b\"")), Some(false));
        assert!(
            http("\"a\"").downcast_ref::<HttpEntityVersion>().is_some(),
            "still readable by its backend"
        );
    }

    #[test]
    fn another_kind_of_version_is_never_the_same_and_an_opaque_one_has_no_rule() {
        let other = SourceVersion::comparable(7u64, |a: &u64, b: &u64| a == b);
        assert_eq!(http("\"a\"").is_same_as(&other), Some(false));
        assert_eq!(SourceVersion::new(7u64).is_same_as(&other), None);
    }
}
