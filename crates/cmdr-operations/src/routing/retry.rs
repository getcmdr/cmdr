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
//! are its sources, and each lands at the place below the destination it was headed for
//! (`TransferLeaves::headed`), so it's an ordinary start too. One that's gone by then is no source, and
//! starts out on the new operation's own list. So does one whose folder went
//! (`transfer/headed_folders.rs`).
//!
//! **❗ No retry replaces what the first run landed** (`VolumeCopyConfig::landed_before`): two picked items
//! can share a name, and after a move the one that landed is the only copy.
//!
//! **A stopped operation's retry is the whole start again, and leaves alone what the first run brought over**
//! and nobody changed since (`brought_before.rs`): the rest is all the person asked for.
//!
//! Everything else a start does, the retry does too, because it IS a start: it
//! queues behind a busy lane like any operation, and one that waited checks its
//! sources when admitted and asks "move the rest / cancel" about any that left
//! meanwhile (`../queued_sources.rs`). One admitted at once is a fresh start the
//! person just asked for, so a source gone by then fails it with its own typed
//! error, exactly as a new copy of that file would.

use cmdr_operation_log::types::OperationId;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use super::super::Operations;
use super::super::event_sinks::OperationEventSink;
use super::super::host::EngineHost;
use super::super::manager::StartAgain;
use super::super::stayed::{Stayed, WhatStayed};
use super::super::types::{
    ExtractLanding, Headed, LandedBefore, TransferLeaves, VolumeCopyConfig, WriteOperationError,
    WriteOperationStartResult,
};
use crate::stopped_moves::{Ends, Served, StoppedMove};
use crate::transfer::volume::{TopLevel, lands_at};
use crate::wire_paths::app_below;
use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic as _};
use cmdr_fs::name_fold::fold_name;
use cmdr_fs::volume::{Presence, VolumeId};
use cmdr_operation_log::types::Initiator;

/// How many of a retry's sources are looked for at once.
const SOURCES_AT_ONCE: usize = 16;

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
    /// Where each of `source_paths` is headed, on a start [narrowed to what stayed](Self::narrowed_to).
    pub stayed: Option<Vec<Headed>>,
    /// The volumes that serve it. Filled in by [`attach`].
    pub served: Served,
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
        let (sources, gone) = match (self.start, &self.stayed) {
            // A move that failed part way already moved some sources: re-sending them
            // would fail the retry on the first one, so only what's still there goes.
            (RetryStart::Move, None) => (self.sources_by_presence(engine).await?.0, Vec::new()),
            (_, None) => (self.source_paths.clone(), Vec::new()),
            // ❗ Here the ones that are gone have to be told: they're on the list the person retried.
            (_, Some(headed)) => {
                let (left, gone) = self.sources_by_presence(engine).await?;
                let gone: HashSet<AppPathBuf> = gone.into_iter().collect();
                let listed = headed.iter().filter(|headed| gone.contains(&headed.item));
                (left, listed.cloned().collect())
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
        // ❗ The one that reads them, which for what's in an archive isn't its drive's.
        let volume = engine.one_source_volume(&self.source_volume_id, &self.source_paths);
        let Ok((volume, _)) = volume.await else {
            // The route says what's wrong with the volume.
            return Ok((self.source_paths.clone(), Vec::new()));
        };
        let (mut left, mut gone) = (Vec::with_capacity(self.source_paths.len()), Vec::new());
        // Some at once: the person waits for this with no row to look at, and each is a trip to the server.
        for some in self.source_paths.chunks(SOURCES_AT_ONCE) {
            let looks = some.iter().map(|source| volume.presence(source));
            let looks = futures_util::future::join_all(looks).await;
            for (source, presence) in some.iter().zip(looks) {
                // Gone only when the volume SAYS so: a refusal or a dropped session is
                // `Unknown`, and the retry keeps that source for its own start to answer.
                match presence {
                    Presence::Absent => gone.push(source.clone()),
                    _ => left.push(source.clone()),
                }
            }
        }
        match (left.is_empty(), self.source_paths.first()) {
            (true, Some(first)) => Err(WriteOperationError::SourceNotFound {
                path: crate::transfer::volume::failed_path_text(first),
            }),
            _ => Ok((left, gone)),
        }
    }
}

/// Hands `recipe` to `engine`'s manager as `operation_id`'s way to start again.
pub(crate) fn attach(engine: &Operations, operation_id: &OperationId, mut recipe: RetryRecipe) {
    recipe.served = Served::now(engine, &recipe.ends());
    engine.manager().attach_retry(operation_id, Arc::new(recipe));
}

impl RetryRecipe {
    /// This start narrowed to `stayed`: those items as its sources, each headed for the place it had. An
    /// extract's are entries of its archive, so what takes them is a copy out of it. `None` when they
    /// aren't all this start's.
    fn narrowed_to(&self, stayed: &WhatStayed) -> Option<Self> {
        let Stayed::Items(items) = &stayed.items else {
            return None;
        };
        let own = Own::of(self);
        let headed = items
            .iter()
            .map(|headed| self.headed_again(headed, &stayed.lands_in, &own));
        let headed: Vec<(Headed, String)> = headed.collect::<Option<_>>()?;
        let wanted: Vec<AppPathBuf> = headed.iter().map(|(headed, _)| headed.place.clone()).collect();
        let places = headed
            .iter()
            .map(|(headed, below)| (headed.item.clone(), below.clone(), headed.may_make));
        Some(Self {
            start: match self.start {
                RetryStart::Extract(_) => RetryStart::Copy,
                start => start,
            },
            source_paths: headed.iter().map(|(headed, _)| headed.item.clone()).collect(),
            config: VolumeCopyConfig {
                leaves: TransferLeaves::headed(places),
                source_kinds: None,
                already_gone: Vec::new(),
                landed_before: LandedBefore {
                    is_another_run: true,
                    never_replaced: stayed.landed.at_or_in(&wanted),
                    all: None,
                    by: None,
                },
                is_extract: false,
                ..self.config.clone()
            },
            stayed: Some(headed.into_iter().map(|(headed, _)| headed).collect()),
            ..self.clone()
        })
    }

    /// The places this whole start may meet what the first run landed at: the ones the items that stayed are
    /// headed for, and ❗ for a move, whose landed files have no original left, those that several of its
    /// sources share, one it never got to included.
    fn may_meet_its_own(&self, stayed: &WhatStayed) -> Vec<AppPathBuf> {
        let mut places = match &stayed.items {
            Stayed::Unknown => return vec![stayed.lands_in.clone()],
            Stayed::Nothing => Vec::new(),
            Stayed::Items(items) => {
                let own = Own::of(self);
                let place = |headed: &Headed| match self.headed_again(headed, &stayed.lands_in, &own) {
                    Some((again, _)) => again.place,
                    None => headed.place.clone(),
                };
                items.iter().map(place).collect()
            }
        };
        if self.start != RetryStart::Move {
            return places;
        }
        let leaves = &self.config.leaves;
        let mut by_name: HashMap<String, Vec<AppPathBuf>> = HashMap::new();
        for source in &self.source_paths {
            if let TopLevel::At(place) = lands_at(&stayed.lands_in, source, leaves, None) {
                by_name
                    .entry(fold_name(&place.wire()).into_owned())
                    .or_default()
                    .push(place);
            }
        }
        // A Retry's may also lie in one another.
        let shared = by_name
            .into_values()
            .filter(|same| same.len() > 1 || leaves.is_headed());
        places.extend(shared.flatten());
        places
    }

    /// Where `headed` goes this time, and that place below the destination: into the folder it was headed
    /// for, by the name it was to have there. ❗ Its own or the one chosen for it, ❌ not one a clash gave
    /// it: this run meets the clash afresh. `None` when it isn't this start's.
    fn headed_again(&self, headed: &Headed, lands_in: &AppPath, items: &Own<'_>) -> Option<(Headed, String)> {
        // One that was gone when this start was asked for is no source of it, and may be back.
        let was_gone = items.gone.contains(&*headed.item);
        if !was_gone && !items.holds(&headed.item) {
            return None;
        }
        let below = headed.place.strip_prefix(lands_in)?;
        let mut names: Vec<&str> = below.names().collect();
        let had = names.pop()?;
        let own = headed.item.file_name().map(|name| name.wire());
        let chosen = match items.sources.contains(&*headed.item) {
            // A Retry's is a whole path, whose last name it is.
            true => self.config.leaves.chosen_name_at(&headed.item),
            // What's in a picked folder keeps its name.
            false => None,
        };
        // An extract picks the names at its top itself, and nobody is left to say the one of an item that
        // was gone.
        let keeps_its_place = was_gone || matches!(self.start, RetryStart::Extract(_));
        names.push(match (keeps_its_place, chosen, own.as_deref()) {
            (false, Some(chosen), _) => chosen.rsplit('/').next()?,
            (false, None, Some(own)) => own,
            _ => had,
        });
        let below = names.join("/");
        let place = app_below(lands_in, &below).ok()?;
        Some((
            Headed {
                place,
                ..headed.clone()
            },
            below,
        ))
    }
}

/// A start's own items, to look each up among thousands.
struct Own<'a> {
    sources: HashSet<&'a AppPath>,
    gone: HashSet<&'a AppPath>,
}

impl<'a> Own<'a> {
    fn of(recipe: &'a RetryRecipe) -> Self {
        Self {
            sources: recipe.source_paths.iter().map(|source| &**source).collect(),
            gone: recipe.config.already_gone.iter().map(|gone| &*gone.item).collect(),
        }
    }

    /// Whether `item` is a source or in one.
    fn holds(&self, item: &AppPath) -> bool {
        std::iter::successors(Some(item), |at| at.parent()).any(|at| self.sources.contains(at))
    }
}

impl RetryRecipe {
    fn ends(&self) -> Ends {
        Ends {
            source: self.source_volume_id.clone(),
            destination: self.dest_volume_id.clone(),
            folder: self.dest_path.clone(),
        }
    }

    /// What this run landed, for the one that goes on from there.
    fn landed_before(&self, stayed: &WhatStayed) -> LandedBefore {
        // An extract started again lands in a folder of its own, or meets its own files as any copy does.
        let mut never_replaced = match self.start {
            RetryStart::Extract(_) => Vec::new(),
            RetryStart::Copy | RetryStart::Move => stayed.landed.at_or_in(&self.may_meet_its_own(stayed)),
        };
        // ❗ And what the runs before this one handed on: a moved file's own source is gone, so nothing in this
        // start tells any more that two items had shared its place.
        for earlier in &self.config.landed_before.never_replaced {
            if !never_replaced.contains(earlier) {
                never_replaced.push(earlier.clone());
            }
        }
        LandedBefore {
            is_another_run: true,
            never_replaced,
            all: stayed.landed_whole.then(|| stayed.landed.all_so_far()),
            by: None,
        }
    }
}

impl StartAgain for RetryRecipe {
    fn of_what_stayed(&self, stayed: &WhatStayed) -> Option<Arc<dyn StartAgain>> {
        let narrowed = self.narrowed_to(stayed)?;
        Some(Arc::new(narrowed))
    }

    fn sparing_what_landed(&self, stayed: &WhatStayed) -> Option<Arc<dyn StartAgain>> {
        let config = VolumeCopyConfig {
            landed_before: self.landed_before(stayed),
            ..self.config.clone()
        };
        Some(Arc::new(Self { config, ..self.clone() }))
    }

    fn stopped_with(&self, stayed: &WhatStayed) -> Option<StoppedMove> {
        // An extract started again lands in a folder of its own, beside what the first one landed.
        if matches!(self.start, RetryStart::Extract(_)) {
            return None;
        }
        let landed = self.landed_before(stayed);
        let config = VolumeCopyConfig {
            landed_before: landed.clone(),
            ..self.config.clone()
        };
        Some(StoppedMove {
            ends: self.ends(),
            served: self.served.clone(),
            landed,
            rest: Arc::new(Self { config, ..self.clone() }),
        })
    }

    fn is_an_agents(&self) -> bool {
        self.retry_config().first_started_by_agent
    }

    fn is_served_as_before(&self, host: &EngineHost) -> bool {
        self.served.still(host, &self.ends())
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
            stayed: None,
            served: Served::default(),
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
            stayed: None,
            served: Served::default(),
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
            stayed: None,
            served: Served::default(),
        }
    }

    /// `(item, the place it was headed for)` in a job that put everything in `/to`.
    fn stayed(items: &[(&str, &str)]) -> WhatStayed {
        let headed = |(item, place): &(&str, &str)| Headed {
            item: app_path_buf(item),
            place: app_path_buf(place),
            may_make: 0,
        };
        WhatStayed {
            lands_in: app_path_buf("/to"),
            items: Stayed::Items(items.iter().map(headed).collect()),
            landed: Arc::default(),
            landed_whole: true,
        }
    }

    fn below(recipe: &RetryRecipe, item: &str) -> Option<String> {
        let place = recipe.config.leaves.headed_below(&app_path_buf(item));
        place.map(|(below, _)| below.to_owned())
    }

    #[test]
    fn a_start_narrowed_to_what_stayed_keeps_what_the_person_chose() {
        let recipe = recipe_of(RetryStart::Move, &["/photos"], TransferLeaves::single("pics"));

        let narrowed = recipe
            .narrowed_to(&stayed(&[
                ("/photos/a.jpg", "/to/pics/a.jpg"),
                ("/photos/deep/b.jpg", "/to/pics/deep/b.jpg"),
            ]))
            .expect("one start does it");

        assert_eq!(narrowed.start, RetryStart::Move);
        assert_eq!(
            narrowed.source_paths,
            ["/photos/a.jpg", "/photos/deep/b.jpg"].map(app_path_buf)
        );
        assert_eq!(narrowed.dest_path, "/to");
        assert_eq!(narrowed.config.conflict_resolution, ConflictResolution::Skip);
        assert_eq!(narrowed.config.only_files, recipe.config.only_files);
        assert_eq!(below(&narrowed, "/photos/a.jpg").as_deref(), Some("pics/a.jpg"));
        assert_eq!(
            below(&narrowed, "/photos/deep/b.jpg").as_deref(),
            Some("pics/deep/b.jpg")
        );
        let whole = recipe
            .narrowed_to(&stayed(&[("/photos", "/to/pics")]))
            .expect("one start does it");
        assert_eq!(below(&whole, "/photos").as_deref(), Some("pics"));
    }

    /// ❗ By the name it was to have, ❌ not the one a clash gave it, in the folder a clash gave its folder.
    #[test]
    fn a_clash_named_only_the_folders_above_an_item() {
        let recipe = recipe_of(RetryStart::Copy, &["/photos", "/x"], TransferLeaves::default());
        let narrowed = recipe
            .narrowed_to(&stayed(&[
                ("/photos/a.jpg", "/to/photos (1)/a (1).jpg"),
                ("/x", "/to/x (1)"),
            ]))
            .expect("one start does it");
        assert_eq!(below(&narrowed, "/photos/a.jpg").as_deref(), Some("photos (1)/a.jpg"));
        assert_eq!(below(&narrowed, "/x").as_deref(), Some("x"));
    }

    /// A name chosen for an item holds through a Retry of its Retry, and one that comes back keeps its own.
    #[test]
    fn a_chosen_name_holds_through_a_second_retry() {
        let leaves = TransferLeaves::per_source([
            (app_path_buf("/a"), "one".to_owned()),
            (app_path_buf("/b"), "two".to_owned()),
        ]);
        let recipe = recipe_of(RetryStart::Copy, &["/a", "/b", "/c"], leaves);
        let left = stayed(&[("/b", "/to/two (1)"), ("/c", "/to/c")]);
        let mut second = recipe.narrowed_to(&left).expect("one start does it");
        assert_eq!(below(&second, "/b").as_deref(), Some("two"));
        assert_eq!(below(&second, "/a"), None, "it isn't one of these");

        let third = second.narrowed_to(&left).expect("one start does it");
        assert_eq!(below(&third, "/b").as_deref(), Some("two"));

        second.source_paths = vec![app_path_buf("/c")];
        second.config.leaves = second.config.leaves.clone().only_for(&second.source_paths);
        let left = stayed(&[("/b", "/to/two"), ("/c", "/to/c")]);
        let Stayed::Items(items) = &left.items else {
            unreachable!("two stayed")
        };
        second.config.already_gone = items[..1].to_vec();
        let third = second.narrowed_to(&left).expect("❗ the gone one is still its own");
        assert_eq!(below(&third, "/b").as_deref(), Some("two"));
        assert!(third.config.already_gone.is_empty(), "it's looked for again");
    }

    #[test]
    fn what_no_one_start_does_isnt_narrowed() {
        let copy = recipe_of(RetryStart::Copy, &["/photos"], TransferLeaves::default());
        let not_its_own = stayed(&[("/other/a.jpg", "/to/a.jpg")]);
        assert!(copy.narrowed_to(&not_its_own).is_none());
        let elsewhere = stayed(&[("/photos/a.jpg", "/elsewhere/a.jpg")]);
        assert!(copy.narrowed_to(&elsewhere).is_none());
    }

    /// ❗ Never the whole archive again: what landed would land a second time, beside itself.
    #[test]
    fn an_extract_is_narrowed_to_a_copy_of_the_entries_that_stayed() {
        let extract = RetryStart::Extract(ExtractLanding::OwnFolder);
        let mut extract = recipe_of(extract, &["/a.zip"], TransferLeaves::default());
        extract.config.is_extract = true;
        let narrowed = extract
            .narrowed_to(&stayed(&[("/a.zip/b", "/to/a (1)/b")]))
            .expect("one start does it");
        assert_eq!(narrowed.start, RetryStart::Copy);
        assert!(
            !narrowed.config.is_extract,
            "its queue row says the copy its dialog does"
        );
        assert_eq!(narrowed.source_paths, [app_path_buf("/a.zip/b")]);
        assert_eq!(below(&narrowed, "/a.zip/b").as_deref(), Some("a (1)/b"));
    }
}
