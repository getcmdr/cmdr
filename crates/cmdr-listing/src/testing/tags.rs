//! A scripted tag store for a test: which paths carry which tags, whether the volume
//! reads them, and a gate that holds a read until the test lets it through.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use cmdr_fs::entry::TagRef;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{Volume, VolumeId};

use crate::host::TagReader;

/// A [`TagReader`] answering from a map. Reads every volume as holding tags unless
/// told otherwise, and records the size of every chunk it was asked for.
pub struct FakeTags {
    readable: bool,
    tags: Mutex<HashMap<String, Vec<TagRef>>>,
    chunks: Mutex<Vec<usize>>,
    /// `Some`: every read waits for a permit, so a test paces the sweep.
    gate: Option<Arc<tokio::sync::Semaphore>>,
    /// Paths whose next `n` reads fail (left out of the answer, as a real failed read is).
    failing: Mutex<HashMap<String, usize>>,
}

impl FakeTags {
    /// A store that reads tags and answers instantly.
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            readable: true,
            tags: Mutex::new(HashMap::new()),
            chunks: Mutex::new(Vec::new()),
            gate: None,
            failing: Mutex::new(HashMap::new()),
        })
    }

    /// A store whose volume holds no tags (an archive's, a share without xattrs).
    pub fn unreadable() -> Arc<Self> {
        Arc::new(Self {
            readable: false,
            tags: Mutex::new(HashMap::new()),
            chunks: Mutex::new(Vec::new()),
            gate: None,
            failing: Mutex::new(HashMap::new()),
        })
    }

    /// A store whose reads each wait for [`Self::release`].
    pub fn gated() -> Arc<Self> {
        Arc::new(Self {
            readable: true,
            tags: Mutex::new(HashMap::new()),
            chunks: Mutex::new(Vec::new()),
            gate: Some(Arc::new(tokio::sync::Semaphore::new(0))),
            failing: Mutex::new(HashMap::new()),
        })
    }

    /// Fails `path`'s next `reads` reads (`usize::MAX`: every read).
    pub fn fail(&self, path: &str, reads: usize) {
        self.failing.lock_ignore_poison().insert(path.to_string(), reads);
    }

    /// Lets `reads` more chunk reads through a gated store.
    pub fn release(&self, reads: usize) {
        if let Some(gate) = &self.gate {
            gate.add_permits(reads);
        }
    }

    /// Gives `path` these `(name, color)` tags.
    pub fn tag(&self, path: &str, tags: &[(&str, u8)]) {
        let tags = tags
            .iter()
            .map(|(name, color)| TagRef {
                name: (*name).to_string(),
                color: *color,
            })
            .collect();
        self.tags.lock_ignore_poison().insert(path.to_string(), tags);
    }

    /// The size of every chunk read so far, in order.
    pub fn chunk_sizes(&self) -> Vec<usize> {
        self.chunks.lock_ignore_poison().clone()
    }
}

impl TagReader for FakeTags {
    fn reads_tags(&self, _volume: &dyn Volume) -> bool {
        self.readable
    }

    fn read_tags<'a>(
        &'a self,
        _volume_id: &'a VolumeId,
        paths: Vec<String>,
    ) -> Pin<Box<dyn Future<Output = Vec<(String, Vec<TagRef>)>> + Send + 'a>> {
        Box::pin(async move {
            if let Some(gate) = &self.gate
                && let Ok(permit) = gate.acquire().await
            {
                permit.forget();
            }
            self.chunks.lock_ignore_poison().push(paths.len());
            let tags = self.tags.lock_ignore_poison();
            let mut failing = self.failing.lock_ignore_poison();
            paths
                .into_iter()
                .filter(|path| match failing.get_mut(path) {
                    Some(left) if *left > 0 => {
                        *left = left.saturating_sub(1);
                        false
                    }
                    _ => true,
                })
                .map(|path| {
                    let found = tags.get(&path).cloned().unwrap_or_default();
                    (path, found)
                })
                .collect()
        })
    }
}
