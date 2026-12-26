//! What the tools need of the work the app runs: quitting, drive indexing, comparing two folders, renaming by a
//! mask, and the model behind `ai_search`.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::{Volume, VolumeError, VolumeId};
use cmdr_index::{EnableIndexingOutcome, MediaIndexVolumeState};
use cmdr_multi_rename::media::{Loader, SessionMedia};
use cmdr_operation_log::types::Initiator;
use cmdr_operations::{QuitAnswer, QuitOutcome};
use cmdr_search::translate::{AiTranslateError, AiTranslateErrorKind, TranslateResult};
use cmdr_sync::model::{CompareOptions, SyncMode, SyncPairs, SyncSide, SyncTree};
use cmdr_sync::presets::SyncLocation;
use futures_util::future::{BoxFuture, FutureExt};
use tokio_util::sync::CancellationToken;

/// The gate every quit goes through.
pub(crate) struct Quit {
    /// Asks to quit.
    pub(crate) request: Box<dyn Fn() -> QuitOutcome + Send + Sync>,
    /// Answers a held quit: quit now.
    pub(crate) confirm: fn() -> QuitAnswer,
    /// Answers a held quit: keep working.
    pub(crate) keep_working: fn() -> QuitAnswer,
}

/// Indexing one drive, by its volume id.
pub(crate) struct Indexing {
    pub(crate) enable: fn(String) -> BoxFuture<'static, Result<EnableIndexingOutcome, String>>,
    pub(crate) rescan: fn(String) -> BoxFuture<'static, Result<EnableIndexingOutcome, String>>,
    pub(crate) disable: fn(String) -> BoxFuture<'static, Result<(), String>>,
    pub(crate) forget: fn(String) -> BoxFuture<'static, Result<(), String>>,
    /// How much of a volume's images are indexed.
    pub(crate) photos: PhotoState,
}

/// Answers a volume's photo index state.
pub(crate) type PhotoState =
    Box<dyn Fn(VolumeId) -> BoxFuture<'static, Result<MediaIndexVolumeState, String>> + Send + Sync>;

/// Comparing and synchronizing two folders.
pub(crate) struct Syncs {
    /// Compares two folders once, keeping nothing.
    pub(crate) compare: fn(CompareAsk) -> BoxFuture<'static, Result<Comparison, CompareEnd>>,
    /// Records what a tool proposed, and answers the id its dialog carries.
    pub(crate) propose: fn(SyncProposal) -> String,
}

/// One comparison.
pub(crate) struct CompareAsk {
    pub(crate) left: SyncLocation,
    pub(crate) right: SyncLocation,
    pub(crate) options: CompareOptions,
    pub(crate) cancel: CancellationToken,
    /// How long it may walk.
    pub(crate) budget: Duration,
}

/// A finished comparison: both trees, and the classified pairs over them.
pub(crate) struct Comparison {
    pub(crate) left: SyncTree,
    pub(crate) right: SyncTree,
    pub(crate) pairs: SyncPairs,
}

/// Why a comparison has no answer.
#[derive(Debug)]
pub(crate) enum CompareEnd {
    /// It ran past its budget and was cancelled.
    TimedOut,
    Cancelled,
    /// That side's folder can't be listed.
    RootUnreadable {
        side: SyncSide,
        error: VolumeError,
    },
    /// No volume answers for that side.
    VolumeNotFound {
        side: SyncSide,
    },
    /// That side's path isn't a folder path Cmdr can read.
    InvalidPath {
        side: SyncSide,
    },
    /// That side holds more than one comparison can.
    TooLarge {
        side: SyncSide,
    },
    /// Anything else, in words.
    Other(String),
}

/// A sync a tool proposes for a person to review.
pub(crate) struct SyncProposal {
    pub(crate) proposer: Initiator,
    /// Each side's volume id and folder.
    pub(crate) left: (String, AppPathBuf),
    pub(crate) right: (String, AppPathBuf),
    pub(crate) mode: SyncMode,
    pub(crate) options: CompareOptions,
    pub(crate) named: NamedOptions,
}

/// The options the proposer named; the rest come from the person's remembered settings.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NamedOptions {
    pub(crate) by: bool,
    pub(crate) subfolders: bool,
    pub(crate) include_hidden: bool,
    pub(crate) filter: bool,
}

/// Renaming many files.
pub(crate) struct Renames {
    /// What the open Multi-Rename sheets over a folder already read, by its volume id.
    pub(crate) media_over: fn(&str, &AppPath) -> Vec<Arc<SessionMedia>>,
    /// Reads media fields off a volume's files.
    pub(crate) loader: fn(LoaderAsk) -> Loader,
    /// A staged plan came from a listing that was cut: counted as a usage event, in ranges.
    pub(crate) note_plan_from_cut_listing: fn(PlanFromCutListing),
}

/// Whose files to read, and through what.
pub(crate) struct LoaderAsk {
    /// Reads each file through this instead of the volume, for a caller held to the files a grant holds.
    pub(crate) disk: Option<Arc<dyn Volume>>,
    pub(crate) volume_id: String,
    pub(crate) runtime: Runtime,
}

/// A rename plan and the cut listing it was built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlanFromCutListing {
    /// Rows of the plan in the listed folder.
    pub(crate) rows: usize,
    /// How many items the listing showed.
    pub(crate) listing_returned: usize,
    /// How many the folder holds.
    pub(crate) listing_total: usize,
    /// How `rows` compares with the two.
    pub(crate) coverage: &'static str,
}

/// Turns a person's sentence into search filters with the configured model.
pub(crate) type Translate =
    Box<dyn Fn(String) -> BoxFuture<'static, Result<TranslateResult, AiTranslateError>> + Send + Sync>;

impl Quit {
    /// No gate, so nothing may quit past it.
    pub(super) fn unconnected() -> Self {
        Self {
            request: Box::new(|| QuitOutcome::Held {
                operations: Vec::new(),
                countdown_ms: 0,
            }),
            confirm: || QuitAnswer::NoQuitPending,
            keep_working: || QuitAnswer::NoQuitPending,
        }
    }
}

impl Indexing {
    /// No drive to index.
    pub(super) fn unconnected() -> Self {
        fn no_index<T>() -> BoxFuture<'static, Result<T, String>>
        where
            T: Send + 'static,
        {
            async { Err("nothing indexes drives yet".to_string()) }.boxed()
        }
        Self {
            enable: |_| no_index(),
            rescan: |_| no_index(),
            disable: |_| no_index(),
            forget: |_| no_index(),
            photos: Box::new(|_| no_index()),
        }
    }
}

impl Syncs {
    /// Nothing to compare with, and no proposal kept.
    pub(super) fn unconnected() -> Self {
        Self {
            compare: |_| async { Err(CompareEnd::Other("nothing compares folders yet".to_string())) }.boxed(),
            // An id nobody holds: a run under it credits the outside client, never the person.
            propose: |_| String::new(),
        }
    }
}

impl Renames {
    /// No sheet open, and no file readable.
    pub(super) fn unconnected() -> Self {
        Self {
            media_over: |_, _| Vec::new(),
            loader: |_| Loader {
                reader: Arc::new(|_| {
                    Err(cmdr_media_meta::ReadError::Io(
                        "nothing reads files before the app is connected".to_string(),
                    ))
                }),
                emit: Arc::new(|_| {}),
                parallel: 1,
                volume_gone: Arc::new(|| true),
            },
            note_plan_from_cut_listing: |_| (),
        }
    }
}

/// No model to ask.
pub(super) fn no_translation() -> Translate {
    Box::new(|_| {
        async {
            Err(AiTranslateError::new(
                AiTranslateErrorKind::NotConfigured,
                "nothing connected the AI yet",
            ))
        }
        .boxed()
    })
}
