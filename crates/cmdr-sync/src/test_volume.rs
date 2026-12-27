//! A volume the walk and content tests script: an `InMemoryVolume` underneath,
//! with listings that fail or go silent, folder rows that loop back up the path
//! the way Samba lists a symlink, and read streams that answer in chosen chunk
//! sizes, fail partway, declare a length of their own, or never open.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathFlavor};
use cmdr_fs::entry::{FileEntry, ListedNode};
use cmdr_fs::file_identity::FileId;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{
    BackendKind, EntryKind, InMemoryVolume, ListingProgress, StreamLength, Volume, VolumeError, VolumeReadStream,
};
use tokio_util::sync::CancellationToken;

/// The app path spelled `text`: a POSIX volume path on every host, as a share's or a
/// device's is (`from_text` reads this host's flavor, so it refuses `/a` on Windows).
pub(crate) fn path(text: &str) -> AppPathBuf {
    AppPathBuf::parse(text, PathFlavor::Posix).expect("a test path")
}

/// What a scripted read does.
#[derive(Default, Clone)]
pub(crate) struct ReadScript {
    /// Chunk sizes, used in turn and then repeated; empty means the whole file at once.
    pub(crate) chunks: Vec<usize>,
    /// Fail the read once this many bytes have been handed out.
    pub(crate) fail_after: Option<usize>,
    /// The length the stream declares instead of the file's own.
    pub(crate) declares: Option<StreamLength>,
    /// The open never answers.
    pub(crate) silent: bool,
}

/// Counters a test reads back.
#[derive(Default)]
pub(crate) struct Seen {
    pub(crate) listings_in_flight: AtomicUsize,
    pub(crate) most_listings_in_flight: AtomicUsize,
    pub(crate) chunks_read: AtomicUsize,
    pub(crate) streams_released: AtomicUsize,
    pub(crate) kind_asks: AtomicUsize,
    pub(crate) targets_read: AtomicUsize,
}

pub(crate) struct ScriptedVolume {
    pub(crate) inner: InMemoryVolume,
    root: AppPathBuf,
    backend: BackendKind,
    ops: usize,
    names_nodes: bool,
    list_delay: Option<Duration>,
    failing_lists: HashSet<String>,
    silent_lists: HashSet<String>,
    /// No question about a link's target is ever answered.
    silent_targets: bool,
    /// The connection drops at the first question about a link's target.
    lost_at_targets: bool,
    /// A folder row at the key lists as the folder at the value (a link Samba
    /// shows as a plain folder).
    aliases: Vec<(String, String)>,
    reads: HashMap<String, ReadScript>,
    /// Paths a stat reports as a link (Samba 4.23+ stats a Unix symlink as one,
    /// while its listing still shows the folder it points to).
    stat_links: HashSet<String>,
    /// Rows the listing shows twice, as a mounted share shows two files under one name.
    twice: HashSet<String>,
    /// A folder that lists without one of its items, as a phone that won't describe it does.
    short_list: Option<String>,
    /// Whether that folder was listed yet.
    listed_short: AtomicBool,
    /// The mount point, for a volume that is one.
    mounted: Option<AppPathBuf>,
    nodes: Mutex<HashMap<String, u64>>,
    pub(crate) seen: Arc<Seen>,
}

impl ScriptedVolume {
    pub(crate) fn new() -> Self {
        Self {
            inner: InMemoryVolume::new("Scripted").with_held_folders_only(),
            root: path("/"),
            backend: BackendKind::Local,
            ops: 32,
            names_nodes: false,
            list_delay: None,
            failing_lists: HashSet::new(),
            silent_lists: HashSet::new(),
            silent_targets: false,
            lost_at_targets: false,
            aliases: Vec::new(),
            reads: HashMap::new(),
            stat_links: HashSet::new(),
            twice: HashSet::new(),
            short_list: None,
            listed_short: AtomicBool::new(false),
            mounted: None,
            nodes: Mutex::new(HashMap::new()),
            seen: Arc::new(Seen::default()),
        }
    }

    pub(crate) async fn folder(self, at: &str) -> Self {
        self.inner
            .import_folder(Path::new(at), Some(1_000))
            .await
            .expect("a folder");
        self
    }

    pub(crate) async fn file(self, at: &str, bytes: &[u8]) -> Self {
        self.inner
            .import_file(Path::new(at), bytes.to_vec(), Some(2_000))
            .await
            .expect("a file");
        self
    }

    pub(crate) fn symlink(self, at: &str, target: &str) -> Self {
        self.inner.plant_symlink(Path::new(at), Path::new(target));
        self
    }

    pub(crate) fn failing_list(mut self, at: &str) -> Self {
        self.failing_lists.insert(at.to_owned());
        self
    }

    /// The folder at `at` holds an item its listing can't name.
    pub(crate) fn short_list(mut self, at: &str) -> Self {
        self.short_list = Some(at.to_owned());
        self
    }

    pub(crate) fn silent_list(mut self, at: &str) -> Self {
        self.silent_lists.insert(at.to_owned());
        self
    }

    pub(crate) fn silent_targets(mut self) -> Self {
        self.silent_targets = true;
        self
    }

    pub(crate) fn lost_at_targets(mut self) -> Self {
        self.lost_at_targets = true;
        self
    }

    /// Like a Samba share: its listings don't mark links, and its rows name nodes.
    pub(crate) fn like_samba(mut self) -> Self {
        self.backend = BackendKind::Smb;
        self.names_nodes = true;
        self
    }

    /// The folder row at `at` lists as `target`'s folder, its node `target`'s.
    pub(crate) fn alias(mut self, at: &str, target: &str) -> Self {
        self.aliases.push((at.to_owned(), target.to_owned()));
        self
    }

    /// A share this machine mounted, listing each of `rows` twice.
    pub(crate) fn mounted_listing_twice(mut self, rows: &[&str]) -> Self {
        self.mounted = Some(path("/"));
        self.twice = rows.iter().map(|row| (*row).to_owned()).collect();
        self
    }

    /// A stat of `at` reports a link.
    pub(crate) fn stat_says_link(mut self, at: &str) -> Self {
        self.stat_links.insert(at.to_owned());
        self
    }

    pub(crate) fn ops(mut self, ops: usize) -> Self {
        self.ops = ops;
        self
    }

    pub(crate) fn list_delay(mut self, delay: Duration) -> Self {
        self.list_delay = Some(delay);
        self
    }

    pub(crate) fn read(mut self, at: &str, script: ReadScript) -> Self {
        self.reads.insert(at.to_owned(), script);
        self
    }

    pub(crate) fn shared(self) -> Arc<Self> {
        Arc::new(self)
    }

    /// `text` with every alias on it replaced by its target.
    fn resolve(&self, text: &str) -> String {
        let mut text = text.to_owned();
        'again: loop {
            for (alias, target) in &self.aliases {
                if text == *alias || text.starts_with(&format!("{alias}/")) {
                    text = format!("{target}{}", &text[alias.len()..]);
                    continue 'again;
                }
            }
            return text;
        }
    }

    fn node_of(&self, resolved: &str) -> u64 {
        let mut nodes = self.nodes.lock_ignore_poison();
        let next = nodes.len() as u64 + 1;
        *nodes.entry(resolved.to_owned()).or_insert(next)
    }

    async fn listing(&self, at: &AppPath, cancel: Option<&CancellationToken>) -> Result<Vec<FileEntry>, VolumeError> {
        let text = at.wire();
        if self.failing_lists.contains(&*text) {
            return Err(VolumeError::PermissionDenied {
                path: text.into_owned(),
                raw_os_error: Some(13),
            });
        }
        if self.silent_lists.contains(&*text) {
            match cancel {
                Some(cancel) => cancel.cancelled().await,
                None => std::future::pending().await,
            }
            return Err(VolumeError::Cancelled("the walk let go".into()));
        }
        if let Some(delay) = self.list_delay {
            cmdr_fs::rt::time::sleep(delay).await;
        }
        let resolved = self.resolve(&text);
        let mut entries = self.inner.list_directory(&path(&resolved), None).await?;
        for entry in &mut entries {
            let joined = format!("{}/{}", text.trim_end_matches('/'), entry.name.wire());
            entry.path = AppPath::from_listed_row(&joined)
                .expect("a listed row's path")
                .into_owned();
            if self.names_nodes {
                let child = self.resolve(&entry.path.wire());
                entry.node_id = Some(ListedNode::InFolder(self.node_of(&child)));
                if self.aliases.iter().any(|(alias, _)| *alias == entry.path) {
                    entry.is_directory = true;
                }
            }
        }
        let again: Vec<FileEntry> = (entries.iter())
            .filter(|entry| self.twice.contains(&*entry.path.wire()))
            .cloned()
            .collect();
        entries.extend(again);
        Ok(entries)
    }
}

impl Volume for ScriptedVolume {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, links_land_last, node_identity, supports_local_fs_access,
        tells_links_apart, undecided_folder, unlisted_files, create_directory_errors_on_existing_dir, flush_writes,
        unknown_length_files,
    );
    fn name(&self) -> &str {
        "Scripted"
    }

    fn root(&self) -> &AppPath {
        &self.root
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn local_path(&self) -> Option<AppPathBuf> {
        self.mounted.clone()
    }

    fn backend_kind(&self) -> BackendKind {
        self.backend
    }

    fn max_concurrent_ops(&self) -> usize {
        self.ops
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(self.listing(path, None))
    }

    fn list_directory_with_cancel<'a>(
        &'a self,
        path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
        cancel: Option<&'a CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let now = self.seen.listings_in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.seen.most_listings_in_flight.fetch_max(now, Ordering::SeqCst);
            let listed = self.listing(path, cancel).await;
            if self.short_list.as_deref() == Some(&*path.wire()) {
                self.listed_short.store(true, Ordering::SeqCst);
            }
            self.seen.listings_in_flight.fetch_sub(1, Ordering::SeqCst);
            listed
        })
    }

    /// Like a phone, it only knows once it listed the folder.
    fn listings_end_early<'a>(&'a self) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async { self.listed_short.load(Ordering::SeqCst) })
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        self.inner.get_metadata(path)
    }

    fn entry_kind<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<EntryKind, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            self.seen.kind_asks.fetch_add(1, Ordering::SeqCst);
            if self.stat_links.contains(&*path.wire()) {
                return Ok(EntryKind::Symlink);
            }
            self.inner.get_metadata(path).await.map(|entry| EntryKind::of(&entry))
        })
    }

    fn reached_node<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Option<FileId>> + Send + 'a>> {
        Box::pin(async move {
            self.names_nodes
                .then(|| FileId::from_stored(1, u128::from(self.node_of(&self.resolve(&path.wire())))))
        })
    }

    fn read_link_target<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Option<std::path::PathBuf>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            self.seen.targets_read.fetch_add(1, Ordering::SeqCst);
            if self.silent_targets {
                std::future::pending::<()>().await;
            }
            if self.lost_at_targets {
                return Err(VolumeError::ConnectionTimeout("the test server left".into()));
            }
            self.inner.read_link_target(path).await
        })
    }

    fn open_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let script = self.reads.get(&*path.wire()).cloned().unwrap_or_default();
            if script.silent {
                std::future::pending::<()>().await;
            }
            let mut inner = self.inner.open_read_stream(path).await?;
            let mut bytes = Vec::new();
            while let Some(chunk) = inner.next_chunk().await {
                bytes.extend(chunk?);
            }
            let stream: Box<dyn VolumeReadStream> = Box::new(ScriptedStream {
                declares: script.declares.unwrap_or(StreamLength::Known(bytes.len() as u64)),
                bytes,
                at: 0,
                turn: 0,
                script,
                seen: Arc::clone(&self.seen),
            });
            Ok(stream)
        })
    }
}

struct ScriptedStream {
    bytes: Vec<u8>,
    at: usize,
    turn: usize,
    declares: StreamLength,
    script: ReadScript,
    seen: Arc<Seen>,
}

impl VolumeReadStream for ScriptedStream {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            self.seen.chunks_read.fetch_add(1, Ordering::SeqCst);
            if self.script.fail_after.is_some_and(|after| self.at >= after) {
                return Some(Err(VolumeError::DeviceDisconnected("the test drive left".into())));
            }
            if self.at >= self.bytes.len() {
                return None;
            }
            let size = match self.script.chunks.as_slice() {
                [] => self.bytes.len(),
                sizes => sizes[self.turn % sizes.len()],
            };
            self.turn += 1;
            let end = (self.at + size).min(self.bytes.len());
            let chunk = self.bytes[self.at..end].to_vec();
            self.at = end;
            Some(Ok(chunk))
        })
    }

    fn total_size(&self) -> StreamLength {
        self.declares
    }

    fn bytes_read(&self) -> u64 {
        self.at as u64
    }

    fn modified_at(&self) -> Option<std::time::SystemTime> {
        None
    }

    fn cancel_and_release(&mut self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            self.seen.streams_released.fetch_add(1, Ordering::SeqCst);
        })
    }
}
