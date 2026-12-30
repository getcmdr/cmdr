//! How a failed transfer starts again: the queue window's Retry on a "Couldn't
//! finish" row.
//!
//! A background job has no dialog holding its birth context the way the
//! foreground error dialog does (`dialog-state.svelte.ts::retryPropsFrom`), and
//! the queue window is a separate webview that never saw how the job began. So
//! the BACKEND keeps the recipe: the start's own arguments, captured at the one
//! routing entry every cross-volume copy and move goes through
//! (`super::start_volume_copy` / `super::start_volume_move`) or by an extract's
//! own start (`../extract/start.rs`), held with the
//! operation by the manager (as a `manager::StartAgain`, so the manager never
//! reaches back into the routing it would re-enter), and carried onto its
//! retained failure.
//!
//! **A retry is a NEW operation**, with the same sources, destination, and
//! conflict policy, and five things reset, the same five the foreground's
//! `retryPropsFrom` resets (❗ keep the two in step):
//!
//! - **No preview**: the backend refuses a second claim on one preview, and the
//!   retry runs its own scan.
//! - **No pre-known conflicts**: the failed run may have landed files, so the
//!   old pre-flight's list is stale; the backend finds conflicts itself.
//! - **The initiator is the user**: the click is theirs, whoever started the
//!   original (an agent, a drag). ❗ What an agent started stays marked as such
//!   (`first_started_by_agent`): a Retry isn't the person's word for a delete.
//! - **No source binding**: the binding is a promise to whoever started the
//!   original (`source_binding.rs`), and the person clicking Retry is looking at
//!   the row, not at that promise.
//! - **No warning about lost data** (`warned_of_lost_streams`): the dialog that
//!   showed it is long gone, so a move keeps what the destination can't store.
//!
//! **A partly done operation's retry takes just what stayed** ([`RetryRecipe::narrowed_to`]): those items
//! are its sources and the folder they were headed for is its destination, so it's an ordinary start too.
//! One that's gone by then is no source, and starts out on the new operation's own list.
//!
//! Everything else a start does, the retry does too, because it IS a start: it
//! queues behind a busy lane like any operation, and one that waited checks its
//! sources when admitted and asks "move the rest / cancel" about any that left
//! meanwhile (`../queued_sources.rs`). One admitted at once is a fresh start the
//! person just asked for, so a source gone by then fails it with its own typed
//! error, exactly as a new copy of that file would.

use cmdr_operation_log::types::OperationId;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use super::super::Operations;
use super::super::event_sinks::OperationEventSink;
use super::super::manager::StartAgain;
use super::super::stayed::Stayed;
use super::super::types::{
    ExtractLanding, Headed, TransferLeaves, VolumeCopyConfig, WriteOperationError, WriteOperationStartResult,
};
use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic as _};
use cmdr_fs::volume::{Presence, VolumeId};
use cmdr_operation_log::types::Initiator;

/// Which start a retry runs again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetryStart {
    Copy,
    Move,
    /// The one source is the archive file, ❌ never copied as a file: it's extracted again.
    Extract(ExtractLanding),
}

/// Everything a cross-volume copy or move needs to start again. See the module
/// docs for what carries over and what resets.
#[derive(Clone)]
pub(crate) struct RetryRecipe {
    pub start: RetryStart,
    pub events: Arc<dyn OperationEventSink>,
    pub source_volume_id: VolumeId,
    pub source_paths: Vec<AppPathBuf>,
    pub dest_volume_id: VolumeId,
    pub dest_path: String,
    pub config: VolumeCopyConfig,
    /// Who started the original.
    pub initiator: Initiator,
    /// The folder just what stayed is headed for, on a start [narrowed to that](Self::narrowed_to).
    pub stayed_for: Option<AppPathBuf>,
}

impl std::fmt::Debug for RetryRecipe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RetryRecipe")
            .field("start", &self.start)
            .field("source_volume_id", &self.source_volume_id)
            .field("sources", &self.source_paths.len())
            .field("dest_volume_id", &self.dest_volume_id)
            .finish_non_exhaustive()
    }
}

impl RetryRecipe {
    /// The config the retry starts with: the original's, minus what a NEW
    /// operation can't inherit (module docs).
    fn retry_config(&self) -> VolumeCopyConfig {
        VolumeCopyConfig {
            preview_id: None,
            pre_known_conflicts: Vec::new(),
            warned_of_lost_streams: false,
            first_started_by_agent: self.config.first_started_by_agent || self.initiator != Initiator::User,
            ..self.config.clone()
        }
    }

    /// Starts the transfer again as a new operation, through the same routing
    /// the original took.
    async fn start_routed(&self, engine: &Operations) -> Result<WriteOperationStartResult, WriteOperationError> {
        let events = Arc::clone(&self.events);
        let mut config = self.retry_config();
        let (sources, gone) = match (self.start, &self.stayed_for) {
            // A move that failed part way already moved some sources: re-sending them
            // would fail the retry on the first one, so only what's still there goes.
            (RetryStart::Move, None) => (self.sources_by_presence(engine).await?.0, Vec::new()),
            (_, None) => (self.source_paths.clone(), Vec::new()),
            // ❗ Here the ones that are gone have to be told: they're on the list the person retried.
            (_, Some(folder)) => {
                let (mut left, gone) = self.sources_by_presence(engine).await?;
                let mut listed = Vec::with_capacity(gone.len());
                for item in gone {
                    match self.place_of(&item, folder) {
                        Some(place) => listed.push(Headed { item, place }),
                        None => left.push(item),
                    }
                }
                (left, listed)
            }
        };
        config.already_gone.extend(gone);
        config.leaves = config.leaves.only_for(&sources);
        match self.start {
            RetryStart::Copy => {
                engine
                    .start_volume_copy(
                        events,
                        self.source_volume_id.clone(),
                        sources,
                        self.dest_volume_id.clone(),
                        self.dest_path.clone(),
                        config,
                        Initiator::User,
                        None,
                    )
                    .await
            }
            RetryStart::Extract(landing) => {
                let [archive] = self.source_paths.as_slice() else {
                    unreachable!("an extract names one archive");
                };
                engine
                    .start_extract(
                        events,
                        self.source_volume_id.clone(),
                        archive.clone(),
                        self.dest_volume_id.clone(),
                        self.dest_path.clone(),
                        landing,
                        config,
                        Initiator::User,
                    )
                    .await
            }
            RetryStart::Move => {
                engine
                    .start_volume_move(
                        events,
                        self.source_volume_id.clone(),
                        sources,
                        self.dest_volume_id.clone(),
                        self.dest_path.clone(),
                        config,
                        Initiator::User,
                        None,
                    )
                    .await
            }
        }
    }

    /// The recipe's sources the source volume still has, and the ones it hasn't. When none is left the
    /// retry refuses typed, naming the first.
    async fn sources_by_presence(
        &self,
        engine: &Operations,
    ) -> Result<(Vec<AppPathBuf>, Vec<AppPathBuf>), WriteOperationError> {
        let Some(volume) = engine.host().volumes().get(&self.source_volume_id) else {
            // The route says what's wrong with the volume.
            return Ok((self.source_paths.clone(), Vec::new()));
        };
        let (mut left, mut gone) = (Vec::with_capacity(self.source_paths.len()), Vec::new());
        for source in &self.source_paths {
            // Gone only when the volume SAYS so: a refusal or a dropped session is
            // `Unknown`, and the retry keeps that source for its own start to answer.
            match volume.presence(source).await {
                Presence::Absent => gone.push(source.clone()),
                _ => left.push(source.clone()),
            }
        }
        match (left.is_empty(), self.source_paths.first()) {
            (true, Some(first)) => Err(WriteOperationError::SourceNotFound {
                path: crate::transfer::volume::failed_path_text(first),
            }),
            _ => Ok((left, gone)),
        }
    }

    /// Where `item` lands in `folder`, by the name it was to have there.
    fn place_of(&self, item: &AppPath, folder: &AppPath) -> Option<AppPathBuf> {
        let name = match self.config.leaves.chosen_name_at(item) {
            Some(chosen) => AppName::from_app_spelling(chosen).ok()?,
            None => item.file_name()?,
        };
        folder.join(name).ok()
    }
}

/// Hands `recipe` to `engine`'s manager as `operation_id`'s way to start again.
pub(crate) fn attach(engine: &Operations, operation_id: &OperationId, recipe: RetryRecipe) {
    engine.manager().attach_retry(operation_id, Arc::new(recipe));
}

impl RetryRecipe {
    /// This start narrowed to `stayed`: those items as its sources, and the folder they were headed for
    /// as its destination. `None` when they aren't all this start's, or it's an extract, whose one source
    /// is the whole archive.
    fn narrowed_to(&self, stayed: &Stayed) -> Option<Self> {
        let Stayed::InOneFolder { folder, items } = stayed else {
            return None;
        };
        // One that was gone when this start was asked for is no source of it, and may be back.
        let was_gone = |item: &AppPathBuf| self.config.already_gone.iter().find(|gone| gone.item == *item);
        let is_ours = |item: &AppPathBuf| {
            self.source_paths.iter().any(|source| item.starts_with(source)) || was_gone(item).is_some()
        };
        if matches!(self.start, RetryStart::Extract(_)) || !items.iter().all(is_ours) {
            return None;
        }
        // A chosen name is a picked item's own; what's in one keeps its name.
        let leaves = match self.config.leaves.single_leaf() {
            Some(_) if *items == self.source_paths => self.config.leaves.clone(),
            Some(_) => TransferLeaves::default(),
            None => TransferLeaves::per_source(items.iter().filter_map(|item| {
                let chosen = match was_gone(item) {
                    Some(gone) if gone.place.file_name() != item.file_name() => {
                        gone.place.file_name()?.wire().into_owned()
                    }
                    _ => self.config.leaves.chosen_name_at(item)?.to_owned(),
                };
                Some((item.clone(), chosen))
            })),
        };
        Some(Self {
            source_paths: items.clone(),
            dest_path: folder.wire().into_owned(),
            config: VolumeCopyConfig {
                leaves,
                source_kinds: None,
                already_gone: Vec::new(),
                ..self.config.clone()
            },
            stayed_for: Some(folder.clone()),
            ..self.clone()
        })
    }
}

impl StartAgain for RetryRecipe {
    fn of_what_stayed(&self, stayed: &Stayed) -> Option<Arc<dyn StartAgain>> {
        let narrowed = self.narrowed_to(stayed)?;
        Some(Arc::new(narrowed))
    }

    fn start_again<'a>(
        &'a self,
        engine: &'a Operations,
    ) -> Pin<Box<dyn Future<Output = Result<WriteOperationStartResult, WriteOperationError>> + Send + 'a>> {
        Box::pin(self.start_routed(engine))
    }
}

#[cfg(test)]
mod tests {
    use cmdr_fs::app_path;
    use cmdr_fs::testing::test_volume_id;
    use cmdr_fs::volume::root_volume_id;

    use super::*;
    use crate::event_sinks::CollectorEventSink;
    use crate::testing::app_path_buf;
    use crate::types::ConflictResolution;

    /// The reset rule, pinned: a retry never claims the old preview (the
    /// backend refuses a second claim) or trusts the old conflict list (the
    /// failed run may have landed files), and keeps everything else.
    #[test]
    fn a_retry_starts_fresh_but_keeps_what_the_person_chose() {
        let original = VolumeCopyConfig {
            preview_id: Some("preview-1".into()),
            pre_known_conflicts: vec!["a.txt".into()],
            leaves: TransferLeaves::single("renamed.txt"),
            conflict_resolution: ConflictResolution::Skip,
            warned_of_lost_streams: true,
            ..VolumeCopyConfig::default()
        };
        let recipe = RetryRecipe {
            start: RetryStart::Copy,
            events: Arc::new(CollectorEventSink::new()),
            source_volume_id: root_volume_id(),
            source_paths: vec![app_path!("/a.txt").to_owned()],
            dest_volume_id: test_volume_id("smb-nas"),
            dest_path: "/share".into(),
            config: original,
            initiator: Initiator::User,
            stayed_for: None,
        };

        let retry = recipe.retry_config();

        assert_eq!(retry.preview_id, None);
        assert!(retry.pre_known_conflicts.is_empty());
        assert!(!retry.warned_of_lost_streams, "no warning is on screen at a Retry");
        assert_eq!(retry.leaves, TransferLeaves::single("renamed.txt"));
        assert_eq!(retry.conflict_resolution, ConflictResolution::Skip);
        assert!(!retry.first_started_by_agent, "the person's own");

        let of_an_agents = RetryRecipe {
            initiator: Initiator::Agent,
            ..recipe.clone()
        };
        assert!(of_an_agents.retry_config().first_started_by_agent);
        let of_that_retry = RetryRecipe {
            config: of_an_agents.retry_config(),
            ..recipe
        };
        assert!(
            of_that_retry.retry_config().first_started_by_agent,
            "a second Retry too"
        );
    }

    /// A retry names each item exactly as the first run did.
    #[test]
    fn a_retry_keeps_the_name_of_each_item() {
        let leaves = TransferLeaves::per_source([
            (app_path_buf("/a.pdf"), "alpha.pdf".to_string()),
            (app_path_buf("/b.pdf"), "beta.pdf".to_string()),
        ]);
        let recipe = RetryRecipe {
            start: RetryStart::Move,
            events: Arc::new(CollectorEventSink::new()),
            source_volume_id: root_volume_id(),
            source_paths: vec![
                app_path!("/a.pdf").to_owned(),
                app_path!("/b.pdf").to_owned(),
                app_path!("/c.pdf").to_owned(),
            ],
            dest_volume_id: root_volume_id(),
            dest_path: "/filed".into(),
            config: VolumeCopyConfig {
                leaves: leaves.clone(),
                ..VolumeCopyConfig::default()
            },
            initiator: Initiator::User,
            stayed_for: None,
        };

        assert_eq!(recipe.retry_config().leaves, leaves);
    }

    fn recipe_of(start: RetryStart, sources: &[&str], leaves: TransferLeaves) -> RetryRecipe {
        RetryRecipe {
            start,
            events: Arc::new(CollectorEventSink::new()),
            source_volume_id: root_volume_id(),
            source_paths: sources.iter().map(|path| app_path_buf(path)).collect(),
            dest_volume_id: test_volume_id("smb-nas"),
            dest_path: "/to".into(),
            config: VolumeCopyConfig {
                leaves,
                conflict_resolution: ConflictResolution::Skip,
                only_files: cmdr_fs::name_filter::NameFilter {
                    include: vec!["*.jpg".to_owned()],
                    exclude: Vec::new(),
                },
                ..VolumeCopyConfig::default()
            },
            initiator: Initiator::User,
            stayed_for: None,
        }
    }

    fn stayed(folder: &str, items: &[&str]) -> Stayed {
        Stayed::InOneFolder {
            folder: app_path_buf(folder),
            items: items.iter().map(|path| app_path_buf(path)).collect(),
        }
    }

    #[test]
    fn a_start_narrowed_to_what_stayed_keeps_what_the_person_chose() {
        let recipe = recipe_of(RetryStart::Move, &["/photos"], TransferLeaves::single("pics"));
        let inside = stayed("/to/pics", &["/photos/a.jpg", "/photos/b.jpg"]);

        let narrowed = recipe.narrowed_to(&inside).expect("one start does it");

        assert_eq!(narrowed.start, RetryStart::Move);
        assert_eq!(
            narrowed.source_paths,
            ["/photos/a.jpg", "/photos/b.jpg"].map(app_path_buf)
        );
        assert_eq!(narrowed.dest_path, "/to/pics");
        assert_eq!(narrowed.config.conflict_resolution, ConflictResolution::Skip);
        assert_eq!(narrowed.config.only_files, recipe.config.only_files);
        assert_eq!(
            narrowed.config.leaves,
            TransferLeaves::default(),
            "the name was the folder's"
        );
        let whole = recipe
            .narrowed_to(&stayed("/to", &["/photos"]))
            .expect("one start does it");
        assert_eq!(whole.config.leaves, TransferLeaves::single("pics"));
    }

    /// ❗ A start refuses a name for an item it isn't given, and one that comes back keeps its own.
    #[test]
    fn a_narrowed_start_names_just_its_own_items() {
        let named = |names: &[(&str, &str)]| {
            TransferLeaves::per_source(
                names
                    .iter()
                    .map(|(item, name)| (app_path_buf(item), (*name).to_owned())),
            )
        };
        let recipe = recipe_of(
            RetryStart::Copy,
            &["/a", "/b", "/c"],
            named(&[("/a", "one"), ("/b", "two")]),
        );
        let narrowed = recipe
            .narrowed_to(&stayed("/to", &["/b", "/c"]))
            .expect("one start does it");
        assert_eq!(narrowed.config.leaves, named(&[("/b", "two")]));

        let mut second = narrowed;
        second.source_paths = vec![app_path_buf("/c")];
        second.config.leaves = TransferLeaves::default();
        second.config.already_gone = vec![Headed {
            item: app_path_buf("/b"),
            place: app_path_buf("/to/two"),
        }];
        let third = second
            .narrowed_to(&stayed("/to", &["/b", "/c"]))
            .expect("❗ the gone one is still its own");
        assert_eq!(third.config.leaves, named(&[("/b", "two")]));
        assert!(third.config.already_gone.is_empty(), "it's looked for again");
    }

    #[test]
    fn what_no_one_start_does_isnt_narrowed() {
        let copy = recipe_of(RetryStart::Copy, &["/photos"], TransferLeaves::default());
        assert!(copy.narrowed_to(&Stayed::Elsewhere).is_none());
        assert!(copy.narrowed_to(&Stayed::Nothing).is_none());
        assert!(
            copy.narrowed_to(&stayed("/to", &["/other/a.jpg"])).is_none(),
            "not its own"
        );
        let extract = RetryStart::Extract(ExtractLanding::OwnFolder);
        let extract = recipe_of(extract, &["/a.zip"], TransferLeaves::default());
        assert!(extract.narrowed_to(&stayed("/to/a", &["/a.zip/b"])).is_none());
    }
}
