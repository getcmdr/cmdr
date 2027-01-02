//! A home laid out for the tools: everything they'd hear of from the app, read from the one tree.

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_agent_memory::MemoryStore;
use cmdr_agent_tools::place::{IndexSources, VolumeFact, VolumeFacts, VolumeKind};
use cmdr_agent_tools::{
    GrantedGround, Host, IndexReads, IndexVolumeFact, LiveSearch, LiveSearchError, VolumeFactsSource,
};
use cmdr_fs::app_path::app_text;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::system_dirs::SYSTEM_DIR_EXCLUDES;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeId, root_volume_id};
use cmdr_index::Freshness;
use cmdr_index::store::{DirStats, EntryRow};
use cmdr_search::matcher::{Candidate, CompiledQuery, Evaluator};
use cmdr_search::run::{AnswerEnding, CoverageKind, LiveAnswer, SearchRunCoverage, SearchRunError, WalkEnding};
use cmdr_search::types::SearchResultEntry;
use cmdr_search::{NameRules, SearchQuery, SearchSort, TagCoverage};
use cmdr_suggested_ops::IndexedFile;
use cmdr_suggested_ops::testing::FilesIndex;
use cmdr_tools::standalone::Contents;

use super::tree::{Home, is_under};

/// The most one tool result may cost the model, the app's own ceiling.
const RESULT_TOKENS: usize = cmdr_tools::budget::MAX_TOOL_RESULT_TOKENS;

/// A home with everything the tools read it through, in a scratch folder of its own that goes when this does.
pub struct Ground {
    pub home: Arc<Home>,
    pub volume_id: VolumeId,
    pub facts: VolumeFacts,
    pub volume: Arc<dyn Volume>,
    pub selectors: FilesIndex,
    pub host: Host,
    pub memory: MemoryStore,
    copies: Mutex<HashMap<String, PathBuf>>,
    scratch: TestDir,
}

impl Ground {
    /// Lays `home` out. Its host runs on the current runtime.
    ///
    /// # Panics
    ///
    /// When the scratch folder or the store can't be made.
    pub async fn lay(home: Arc<Home>) -> Self {
        let scratch = TestDir::new("home-eval");
        let volume = InMemoryVolume::new("Test disk");
        for (path, file) in &home.files {
            let at = app_text::read_on_volume(path).expect("a home's path is an app path");
            volume.create_file(&at, &file.bytes).await.expect("lay a file");
            volume.set_modified_at(&*at, Some(file.modified_at));
        }
        let facts = facts();
        let host = Host::builder(tokio::runtime::Handle::current(), RESULT_TOKENS)
            .volume_facts(Arc::new(Facts(facts.clone())))
            .index_reads(Arc::new(HomeIndex(Arc::clone(&home))))
            .live_search(Arc::new(HomeSearch(Arc::clone(&home))))
            .build();
        crate::store::open_main_db(&cmdr_main_db::main_db_path(&scratch)).expect("a store");
        Self {
            volume_id: root_volume_id(),
            facts,
            volume: Arc::new(volume),
            selectors: selectors(&home),
            host,
            memory: MemoryStore::new(scratch.join("memory")),
            copies: Mutex::default(),
            scratch,
            home,
        }
    }

    /// Its `main.db`.
    pub fn db_path(&self) -> PathBuf {
        cmdr_main_db::main_db_path(&self.scratch)
    }

    /// Where Cmdr's data would be: nothing is scored here.
    pub fn data_dir(&self) -> &std::path::Path {
        &self.scratch
    }

    /// What's at `path`, a file as a copy on this machine's disk, written the first time it's asked for.
    pub fn contents(&self, path: &str) -> Contents {
        if self.home.folders.contains(path) {
            return Contents::Folder;
        }
        let Some(file) = self.home.files.get(path) else {
            return Contents::Nothing;
        };
        let mut copies = self.copies.lock_ignore_poison();
        let next = copies.len();
        let copy = copies.entry(path.to_string()).or_insert_with(|| {
            let copy = self.scratch.join(format!("copy-{next}"));
            std::fs::write(&copy, &file.bytes).expect("write a copy");
            copy
        });
        Contents::File {
            copy: copy.clone(),
            modified: Some(file.modified_at),
        }
    }

    /// Every file of exactly `size` bytes.
    pub fn same_size(&self, size: u64) -> Vec<String> {
        let files = self.home.files.iter();
        files
            .filter(|(_, file)| file.bytes.len() as u64 == size)
            .map(|(path, _)| path.clone())
            .collect()
    }
}

fn selectors(home: &Home) -> FilesIndex {
    FilesIndex {
        files: home
            .files
            .iter()
            .map(|(path, file)| IndexedFile {
                path: path.clone(),
                size: Some(file.bytes.len() as u64),
                modified_at: i64::try_from(file.modified_at).ok(),
                inode: None,
            })
            .collect(),
        folders: home.folders.iter().cloned().collect(),
    }
}

/// One local disk, indexed and up to date.
fn facts() -> VolumeFacts {
    VolumeFacts {
        volumes: vec![VolumeFact {
            id: root_volume_id(),
            name: "Test disk".to_string(),
            kind: VolumeKind::Local,
            root: "/".to_string(),
            live: true,
            connection_state: None,
            earlier_roots: Vec::new(),
            index: IndexSources {
                live: true,
                stored: true,
                ..IndexSources::none(&root_volume_id())
            },
            share: None,
        }],
        mount_areas: vec!["/Volumes".to_string()],
    }
}

struct Facts(VolumeFacts);

impl VolumeFactsSource for Facts {
    fn now(&self) -> Pin<Box<dyn Future<Output = VolumeFacts> + Send + '_>> {
        Box::pin(std::future::ready(self.0.clone()))
    }
}

/// The drive index's rows and totals, counted from the tree on every read.
struct HomeIndex(Arc<Home>);

impl HomeIndex {
    fn row(&self, path: &str) -> Option<EntryRow> {
        let file = self.0.files.get(path);
        let is_directory = self.0.folders.contains(path);
        if file.is_none() && !is_directory {
            return None;
        }
        let size = file.map(|file| file.bytes.len() as u64);
        Some(EntryRow {
            id: 0,
            parent_id: 0,
            name: path.rsplit('/').next().unwrap_or_default().to_string(),
            is_directory,
            is_symlink: false,
            logical_size: size,
            physical_size: size,
            // A folder is as old as the newest file in it.
            modified_at: self.0.files_under(path).map(|(_, file)| file.modified_at).max(),
            inode: None,
            tags: Vec::new(),
        })
    }
}

/// `path` without a trailing slash, `/` for the root.
fn trimmed(path: &str) -> &str {
    match path.trim_end_matches('/') {
        "" => "/",
        trimmed => trimmed,
    }
}

impl IndexReads for HomeIndex {
    fn list_children(&self, _: &VolumeId, path: &str) -> Result<Option<Vec<EntryRow>>, String> {
        let folder = trimmed(path);
        if !self.0.folders.contains(folder) {
            return Ok(None);
        }
        let below = folder.trim_end_matches('/');
        let children = self.0.children(folder);
        Ok(Some(
            children
                .iter()
                .filter_map(|(name, _)| self.row(&format!("{below}/{name}")))
                .collect(),
        ))
    }

    fn entry(&self, _: &VolumeId, path: &str) -> Result<Option<EntryRow>, String> {
        Ok(self.row(trimmed(path)))
    }

    fn dir_stats(&self, _: &VolumeId, path: &str) -> Result<Option<DirStats>, String> {
        let folder = trimmed(path);
        if !self.0.folders.contains(folder) {
            return Ok(None);
        }
        let (mut size, mut files) = (0, 0);
        for (_, file) in self.0.files_under(folder) {
            size += file.bytes.len() as u64;
            files += 1;
        }
        let folders = self.0.folders.iter();
        Ok(Some(DirStats {
            path: folder.to_string(),
            recursive_size: size,
            recursive_physical_size: size,
            recursive_file_count: files,
            recursive_dir_count: folders.filter(|at| *at != folder && is_under(at, folder)).count() as u64,
            recursive_has_symlinks: false,
            recursive_size_pending: false,
            recursive_size_pending_changes_in: None,
            recursive_size_complete: true,
            recursive_size_stale: false,
            shown_size: Default::default(),
        }))
    }

    fn dir_stats_batch(&self, volume_id: &VolumeId, paths: &[String]) -> Result<Vec<Option<DirStats>>, String> {
        paths.iter().map(|path| self.dir_stats(volume_id, path)).collect()
    }

    fn volume_status(&self, _: &VolumeId) -> IndexVolumeFact {
        IndexVolumeFact {
            enabled: true,
            freshness: Some(Freshness::Fresh),
            signals_lost: false,
            rescans_due: Vec::new(),
        }
    }

    fn walked_roots(&self, _: &VolumeId) -> Vec<String> {
        Vec::new()
    }

    fn scan_skips(&self, _: &VolumeId, _: &str) -> bool {
        false
    }
}

/// The live search over a tree the index covers whole: the app's matcher over every file and folder, with nothing to
/// walk.
struct HomeSearch(Arc<Home>);

impl HomeSearch {
    fn matches(&self, query: &SearchQuery) -> Result<(Vec<SearchResultEntry>, u32), String> {
        let evaluator = Evaluator::Arena {
            entries: self.0.files.len(),
        };
        let compiled = CompiledQuery::compile(query, evaluator, &NameRules::host(), None).map_err(|e| e.to_string())?;
        let index = HomeIndex(Arc::clone(&self.0));
        let mut found = Vec::new();
        let mut hidden = 0;
        for path in self.0.folders.iter().chain(self.0.files.keys()) {
            let within = |roots: &Vec<String>| roots.iter().any(|root| path != root && is_under(path, trimmed(root)));
            let Some(row) = index
                .row(path)
                .filter(|_| query.include_paths.as_ref().is_none_or(within))
            else {
                continue;
            };
            let size = if row.is_directory {
                index
                    .dir_stats(&root_volume_id(), path)?
                    .map(|stats| stats.recursive_size)
            } else {
                row.logical_size
            };
            let candidate = Candidate {
                name: &row.name,
                is_directory: row.is_directory,
                size,
                modified_at: row.modified_at,
            };
            if row.name.is_empty() || !compiled.matches_name_alone(&candidate) {
                continue;
            }
            if left_out(query, path) {
                hidden += 1;
                continue;
            }
            found.push(SearchResultEntry {
                name: row.name,
                parent_path: path
                    .rsplit_once('/')
                    .map_or("/", |(parent, _)| trimmed(parent))
                    .to_string(),
                path: path.clone(),
                is_directory: row.is_directory,
                size,
                modified_at: row.modified_at,
                icon_id: String::new(),
                entry_id: 0,
                shown_size: Default::default(),
                tags: Vec::new(),
            });
        }
        match query.sort_by {
            Some(SearchSort::Size) => found.sort_by_key(|entry| std::cmp::Reverse(entry.size)),
            Some(SearchSort::Modified) => found.sort_by_key(|entry| std::cmp::Reverse(entry.modified_at)),
            // No ranking worth faking: the order the tree names them in.
            Some(SearchSort::Relevance) | None => found.sort_by(|a, b| a.path.cmp(&b.path)),
        }
        Ok((found, hidden))
    }
}

/// Whether a folder on the way to `path` is one the query leaves out, by its whole name or its path.
fn left_out(query: &SearchQuery, path: &str) -> bool {
    let system: &[&str] = match query.exclude_system_dirs {
        Some(false) => &[],
        Some(true) | None => SYSTEM_DIR_EXCLUDES,
    };
    let own = query.exclude_dir_names.iter().flatten().map(String::as_str);
    let mut names = own.chain(system.iter().copied());
    names.any(|name| (name.starts_with('/') && is_under(path, name)) || path.split('/').any(|part| part == name))
}

impl LiveSearch for HomeSearch {
    fn run(&self, query: SearchQuery, _: Option<&VolumeId>, _: Duration) -> Result<LiveAnswer, LiveSearchError> {
        let answer = |entries, match_count, ending| LiveAnswer {
            target_volume_id: root_volume_id(),
            entries,
            match_count,
            dirs_found: 0,
            ending,
        };
        let (mut entries, hidden) = match self.matches(&query) {
            Ok(found) => found,
            Err(message) => {
                let error = SearchRunError::Query;
                return Ok(answer(Vec::new(), 0, AnswerEnding::Failed { error, message }));
            }
        };
        let match_count = u32::try_from(entries.len()).unwrap_or(u32::MAX);
        entries.truncate(if query.count_only { 0 } else { query.effective_limit() });
        let asked = query.include_paths.unwrap_or_default();
        let unknown = |path: &String| !self.0.folders.contains(trimmed(path));
        let coverage = SearchRunCoverage {
            walk: WalkEnding::NothingToWalk,
            kind: CoverageKind::Covered,
            permission_denied: Vec::new(),
            off_limits: Vec::new(),
            declined: Vec::new(),
            still_covering: Vec::new(),
            unresolved_scopes: asked.into_iter().filter(unknown).collect(),
            uncovered_scopes: Vec::new(),
            abandoned_ground: false,
            abandoned_locations: 0,
            failed_roots: Vec::new(),
            tag_coverage: TagCoverage::AllRead,
            capped: match_count as usize > entries.len(),
            target_volume_id: root_volume_id(),
            hidden_by_excludes: hidden,
            hidden_in_system_dirs: hidden,
        };
        Ok(answer(entries, match_count, AnswerEnding::Settled(Box::new(coverage))))
    }

    fn run_within(
        &self,
        query: SearchQuery,
        on_index: Option<&VolumeId>,
        budget: Duration,
        _: Arc<dyn GrantedGround>,
    ) -> Result<(LiveAnswer, Vec<String>), LiveSearchError> {
        // Ask Cmdr holds no grant, so nothing here asks for one.
        Ok((self.run(query, on_index, budget)?, Vec::new()))
    }

    fn volume_of(&self, _: &SearchQuery, _: Option<&VolumeId>) -> Option<VolumeId> {
        Some(root_volume_id())
    }

    fn home_dir(&self) -> Option<String> {
        Some(self.0.description.root.to_string())
    }
}
