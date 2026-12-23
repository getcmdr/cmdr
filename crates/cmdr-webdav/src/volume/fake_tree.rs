//! What [`FakeDav`](super::fake_dav::FakeDav) serves: the writable tree under
//! `/dav/tree/` and the small Nextcloud's, how each request changes it, and what
//! another client does to it meanwhile. The wire is `fake_dav.rs`'s.

use std::collections::BTreeMap;
use std::sync::Arc;

use tokio::sync::RwLock;
use url::Url;

use super::fake_dav::Request;
use super::fake_uploads::{BodyEnd, LengthlessPuts, Listings, Upload, row};

/// Where the writable tree lives, decoded and with no trailing slash.
pub(super) const TREE: &str = "/dav/tree";

/// Where the small Nextcloud lives: its files, and its uploads home.
pub(super) const NEXTCLOUD: &str = "/remote.php/dav";

/// The account's files on the small Nextcloud, where its volumes are rooted.
pub(super) const NEXTCLOUD_FILES: &str = "/remote.php/dav/files/test_user_1";

/// The account's uploads home there.
pub(super) const NEXTCLOUD_UPLOADS: &str = "/remote.php/dav/uploads/test_user_1";

/// Whether the tree answers for the request path `path`.
pub(super) fn in_the_tree(path: &str) -> bool {
    let path = decoded(path);
    path.starts_with(TREE) || path.starts_with(NEXTCLOUD)
}

/// `rel` under the tree, as a node key.
pub(super) fn tree_key(rel: &str) -> String {
    format!("{TREE}/{}", rel.trim_matches('/'))
}

/// A request path as a node key: percent-decoded, trailing slash dropped.
fn decoded(path: &str) -> String {
    percent_encoding::percent_decode_str(path)
        .decode_utf8_lossy()
        .trim_end_matches('/')
        .to_string()
}

/// What sits at one name.
#[derive(Debug, Clone)]
pub(super) enum Node {
    Collection,
    File(Vec<u8>),
}

impl Node {
    pub(super) fn empty(collection: bool) -> Self {
        if collection {
            Self::Collection
        } else {
            Self::File(Vec::new())
        }
    }

    pub(super) fn is_collection(&self) -> bool {
        matches!(self, Self::Collection)
    }
}

/// The writable tree: what's on the "disk", and what another client does to it.
pub(super) struct Tree {
    /// Every node by key.
    pub(super) nodes: BTreeMap<String, Node>,
    /// What lands after which request, each once.
    pub(super) after: Vec<Landing>,
    /// `(onto, status)`: a MOVE whose destination contains `onto` is answered
    /// `status` instead.
    pub(super) refuse_moves: Option<(&'static str, &'static str)>,
    pub(super) ignores_overwrite: bool,
    /// Whether a `PUT` under `If-None-Match: *` leaves a taken name alone, as httpd's
    /// does. The small Nextcloud's always does.
    pub(super) honors_if_none_match: bool,
    /// What every DELETE is answered instead of being done.
    pub(super) refuse_deletes: Option<&'static str>,
    pub(super) makes_folders_twice: bool,
    /// `(onto, bytes)`: a file that lands right before the next MOVE onto it.
    pub(super) before_move: Option<(String, Vec<u8>)>,
    pub(super) lengthless_puts: LengthlessPuts,
    pub(super) refuse_known_lengths: Option<&'static str>,
    pub(super) refuse_uploads_collections: Option<&'static str>,
    pub(super) refuse_empty_chunks: Option<&'static str>,
    pub(super) listings: Listings,
    pub(super) uploads: Vec<Upload>,
    pub(super) lengthless_bytes: usize,
    /// Every `PUT` whose body is still being read holds this, and a DELETE waits
    /// for them: so one sent after a cut-off upload finds what that one left,
    /// ❌ never races it (a real server's late landing is
    /// `cut_off_write_may_land_late`'s, not a cell's here).
    pub(super) bodies: Arc<RwLock<()>>,
    /// The method of every request answered.
    pub(super) requests: Vec<String>,
}

/// Once the next `method` at the node `at` is answered, `lands` appear
/// (`(key, collection)`).
pub(super) struct Landing {
    pub(super) method: String,
    pub(super) at: String,
    pub(super) lands: Vec<(String, bool)>,
}

impl Default for Tree {
    fn default() -> Self {
        let homes = [TREE, NEXTCLOUD_FILES, NEXTCLOUD_UPLOADS];
        Self {
            nodes: homes.map(|home| (home.to_string(), Node::Collection)).into(),
            after: Vec::new(),
            refuse_moves: None,
            ignores_overwrite: false,
            honors_if_none_match: false,
            refuse_deletes: None,
            makes_folders_twice: false,
            before_move: None,
            lengthless_puts: LengthlessPuts::Stores,
            refuse_known_lengths: None,
            refuse_uploads_collections: None,
            refuse_empty_chunks: None,
            listings: Listings::Whole,
            uploads: Vec::new(),
            lengthless_bytes: 0,
            bodies: Arc::new(RwLock::new(())),
            requests: Vec::new(),
        }
    }
}

impl Tree {
    /// Answers `request`, then lets whatever was scripted to land after it land.
    /// `None` for a connection that just closes.
    pub(super) fn answer(&mut self, request: &Request) -> Option<(&'static str, String)> {
        let at = decoded(&request.path);
        self.requests.push(request.method.clone());
        let answered = match request.method.as_str() {
            "PROPFIND" if self.listings == Listings::Dropped => return None,
            "PROPFIND" => self.propfind(&at, request.depth.as_deref() == Some("1")),
            "MKCOL" if self.makes_folders_twice && self.nodes.get(&at).is_some_and(Node::is_collection) => {
                ("201 Created", String::new())
            }
            "MKCOL" if self.nodes.contains_key(&at) => ("405 Method Not Allowed", String::new()),
            "MKCOL" | "PUT" if !self.nodes.contains_key(parent(&at)) => ("409 Conflict", String::new()),
            "MKCOL" if at.starts_with(NEXTCLOUD_UPLOADS) && self.refuse_uploads_collections.is_some() => {
                (self.refuse_uploads_collections?, String::new())
            }
            "MKCOL" => {
                self.nodes.insert(at.clone(), Node::Collection);
                ("201 Created", String::new())
            }
            "PUT" => (self.put(&at, request)?, String::new()),
            "DELETE" if self.refuse_deletes.is_some() => (self.refuse_deletes?, String::new()),
            "DELETE" if self.take(&at).is_empty() => ("404 Not Found", String::new()),
            "DELETE" => ("204 No Content", String::new()),
            "MOVE" => (self.move_node(&at, request), String::new()),
            _ => ("405 Method Not Allowed", String::new()),
        };
        if let Some(index) = self
            .after
            .iter()
            .position(|landing| landing.method == request.method && landing.at == at)
        {
            let lands = self.after.remove(index).lands;
            self.nodes.extend(
                lands
                    .into_iter()
                    .map(|(key, collection)| (key, Node::empty(collection))),
            );
        }
        Some(answered)
    }

    /// Stores a `PUT`'s body, as the policy has it for one without a length.
    ///
    /// ❗ A body the client cut off is kept as far as it came, unanswered: what
    /// rclone and Nextcloud do, and the server that shows whether the volume
    /// cleans up after itself.
    fn put(&mut self, at: &str, request: &Request) -> Option<&'static str> {
        let upload = request.upload.clone()?;
        let (declared, end, mut bytes) = (upload.declared, upload.end, upload.bytes.clone());
        self.uploads.push(upload);
        if declared.is_none() {
            match self.lengthless_puts {
                LengthlessPuts::Refuses(status) => return Some(status),
                LengthlessPuts::RefusesAndStaysOpen => return Some("411 Length Required"),
                LengthlessPuts::Drops => return None,
                LengthlessPuts::Keeps(most) => bytes.truncate(most),
                LengthlessPuts::Stores | LengthlessPuts::AnswersEarly => {}
            }
        } else if let Some(status) = self.refuse_known_lengths {
            return Some(status);
        }
        if (at.starts_with(NEXTCLOUD) || self.honors_if_none_match)
            && request.if_none_match.is_some()
            && self.nodes.contains_key(at)
        {
            return Some("412 Precondition Failed");
        }
        self.nodes.insert(at.to_string(), Node::File(bytes));
        (end != BodyEnd::CutOff).then_some("201 Created")
    }

    fn propfind(&self, at: &str, with_children: bool) -> (&'static str, String) {
        if let Listings::Refused(status) = self.listings {
            return (status, String::new());
        }
        let hides_lengths = self.listings == Listings::WithoutLengths;
        let Some(node) = self.nodes.get(at) else {
            return ("404 Not Found", String::new());
        };
        let mut rows = vec![row(at, node, hides_lengths)];
        if node.is_collection() && with_children {
            let inside = format!("{at}/");
            rows.extend(
                self.nodes
                    .iter()
                    .filter(|(key, _)| key.strip_prefix(&inside).is_some_and(|rest| !rest.contains('/')))
                    .map(|(key, node)| row(&self.listings.key_of(key), node, hides_lengths)),
            );
        }
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><D:multistatus xmlns:D=\"DAV:\">{}</D:multistatus>",
            rows.concat()
        );
        ("207 Multi-Status", body)
    }

    /// Removes `at` and everything under it, and hands them back.
    fn take(&mut self, at: &str) -> Vec<(String, Node)> {
        let inside = format!("{at}/");
        let keys: Vec<String> = self
            .nodes
            .keys()
            .filter(|key| *key == at || key.starts_with(&inside))
            .cloned()
            .collect();
        keys.into_iter()
            .filter_map(|key| self.nodes.remove(&key).map(|node| (key, node)))
            .collect()
    }

    fn move_node(&mut self, at: &str, request: &Request) -> &'static str {
        let Some(to) = request
            .destination
            .as_deref()
            .and_then(|destination| Url::parse(destination).ok())
            .map(|url| decoded(url.path()))
        else {
            return "400 Bad Request";
        };
        if let Some((onto, status)) = self.refuse_moves
            && to.contains(onto)
        {
            return status;
        }
        if at.ends_with("/.file") {
            return self.assemble(parent(at), &to);
        }
        if !self.nodes.contains_key(at) {
            return "404 Not Found";
        }
        if !self.nodes.contains_key(parent(&to)) {
            return "409 Conflict";
        }
        if let Some((_, bytes)) = self.before_move.take_if(|(onto, _)| *onto == to) {
            self.nodes.insert(to.clone(), Node::File(bytes));
        }
        let replaced = self.nodes.contains_key(&to);
        if replaced {
            if request.overwrite.as_deref() == Some("F") && !self.ignores_overwrite {
                return "412 Precondition Failed";
            }
            self.take(&to);
        }
        for (key, node) in self.take(at) {
            self.nodes.insert(format!("{to}{}", &key[at.len()..]), node);
        }
        if replaced { "204 No Content" } else { "201 Created" }
    }

    /// Puts the chunks of the uploads collection `upload` together at `to`, in
    /// name order, and drops the collection.
    fn assemble(&mut self, upload: &str, to: &str) -> &'static str {
        let inside = format!("{upload}/");
        let chunks = self.nodes.iter().filter(|(key, _)| key.starts_with(&inside));
        let empty: Vec<bool> = chunks
            .map(|(_, node)| matches!(node, Node::File(bytes) if bytes.is_empty()))
            .collect();
        if let (Some(status), Some((_, all_but_the_last))) = (self.refuse_empty_chunks, empty.split_last())
            && all_but_the_last.contains(&true)
        {
            return status;
        }
        let chunks = self.take(upload);
        if chunks.is_empty() {
            return "404 Not Found";
        }
        let bytes = chunks
            .into_iter()
            .filter_map(|(_, node)| match node {
                Node::File(bytes) => Some(bytes),
                Node::Collection => None,
            })
            .collect::<Vec<_>>()
            .concat();
        self.nodes.insert(to.to_string(), Node::File(bytes));
        "201 Created"
    }
}

fn parent(key: &str) -> &str {
    key.rsplit_once('/').map_or("", |(parent, _)| parent)
}
