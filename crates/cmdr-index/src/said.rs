//! What the app says about an index, as every surface reads it (the frontend, Ask Cmdr, an outside
//! client): the app fills these in, and the tools that voice them name no app type.

use serde::{Deserialize, Serialize};

use crate::{DriveIndexRefusal, StartOutcome};

/// The remembered time left after each checklist step finishes, keyed by the
/// frontend's step kinds. The frontend adds its live estimate for the active
/// step to the entry for that step, and shows no overall figure where the entry
/// is `None` (no history for a step still ahead, or a step this run doesn't
/// have). The sum and its honesty gate are the index crate's
/// (`lifecycle/steps_ahead.rs`); this only renames the keys for the wire.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StepsAheadMs {
    /// Left once the walk (find files) is done.
    pub find_files: Option<u64>,
    /// Left once the file list is saved (or updated, on a change check).
    pub save_file_list: Option<u64>,
    /// Left once folder sizes are computed.
    pub compute_folder_sizes: Option<u64>,
    /// Left once the catch-up step is done.
    pub catch_up: Option<u64>,
}

/// The outcome of a per-drive "Turn on indexing" request.
///
/// The typed REFUSAL (an SMB volume that needs a direct-smb2 upgrade which can't
/// complete) rides the `Ok` channel as a variant the FE classifies by tag, never
/// by message substring — mirroring
/// `upgrade_to_smb_volume`'s `UpgradeResult`. A genuine internal failure (DB
/// open, manager spawn) is the command's `Err(String)` instead.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case", tag = "status")]
pub enum EnableIndexingOutcome {
    /// Indexing started (a scan is now running or resuming) for the volume.
    Started,
    /// A search is walking this drive right now, so the full walk can't run yet.
    /// The index remembers the request and runs it when the walk ends, so the FE
    /// says "soon", ❌ never "nothing happened" — this is the variant that stops
    /// "Rescan now" from looking like a dead button.
    DeferredUntilSearchEnds,
    /// The same promise with the drive held by a full walk of its own (a scan, or
    /// the journal replay a launch does). The queued walk runs when that one ends,
    /// so the FE says the drive is already being indexed and this one is next.
    DeferredUntilScanEnds,
    /// The master drive-indexing switch is off, so no drive may index. Transport-
    /// neutral (the master switch outranks every per-transport gate), so the FE
    /// gets ONE shape to recognize whichever drive was asked for.
    IndexingDisabled,
    /// An SMB volume couldn't be indexed yet; `reason` says why (upgrade failed,
    /// credentials needed, disconnected). The FE shows an honest status and, for
    /// `credentials_needed`, can route into the reconnect/login flow.
    Refused {
        /// Why the drive can't be indexed yet.
        reason: DriveIndexRefusal,
    },
    /// An unmount of the drive was under way, so no start ran: it hadn't settled
    /// when the wait for it ran out (`drive_release::UNMOUNT_PENDING_WAIT`), or it
    /// landed and the drive left the mount table. ❌ Never worded as a start.
    DriveLeaving,
}

impl From<StartOutcome> for EnableIndexingOutcome {
    /// The index's typed outcome becomes the frontend's, which is the only place
    /// the two shapes meet.
    fn from(outcome: StartOutcome) -> Self {
        match outcome {
            StartOutcome::Started => Self::Started,
            StartOutcome::DeferredUntilSearchEnds => Self::DeferredUntilSearchEnds,
            StartOutcome::DeferredUntilScanEnds => Self::DeferredUntilScanEnds,
            StartOutcome::IndexingDisabled => Self::IndexingDisabled,
            StartOutcome::Refused(reason) => Self::Refused { reason },
        }
    }
}

/// The minimal, honest per-volume enrichment state the search UI reads to voice its
/// own coverage (`media_index/DETAILS.md` § Coverage honesty). Deliberately NOT a
/// progress percentage or ETA — those are a later milestone; this only lets the UI
/// tell apart "indexing is off", "still indexing", "indexed but empty result", and
/// "not indexed yet". Crosses the IPC boundary, so it derives `Serialize` +
/// `specta::Type` (camelCase).
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MediaIndexVolumeState {
    /// Whether image indexing is enabled at all (the master toggle / gate). When
    /// `false`, no volume is enriched and the UI hints the user to turn it on.
    pub enabled: bool,
    /// Whether an enrichment pass is running for this volume right now. Drives the
    /// "still indexing images, results may be incomplete" honesty line.
    pub indexing: bool,
    /// How many images are already enriched (stored OCR rows) for this volume. `0`
    /// with `indexing == false` and `enabled == true` reads as "not indexed yet",
    /// distinct from a genuinely empty search result over a populated index.
    pub enriched_count: u64,
    /// How many images the drive index says QUALIFY for enrichment on this volume —
    /// the honest denominator behind "12,000 of 38,900 images indexed"
    /// (`media_index/DETAILS.md` § Coverage honesty). `None` when there's no honest number
    /// YET: the volume's index
    /// isn't ready (offline / still scanning), OR nothing has computed the counts (this
    /// command reads the coverage cache and never builds it — a cold build is a
    /// whole-index walk). Either way the UI voices the wait rather than a fabricated
    /// total. ETA math lives UI-side off `(enriched_count, qualifying_count)`.
    pub qualifying_count: Option<u64>,
    /// Whether this volume is opted into background network (SMB) enrichment. Only
    /// meaningful for network volumes; a local volume enriches by default when
    /// `enabled`, so the UI shows the opt-in toggle only for network volumes (network-enrichment UI).
    pub network_opt_in: bool,
    /// Whether this volume is marked "always index" (enrich regardless of the
    /// importance threshold). The per-folder overrides aren't summarized here.
    pub always_indexed: bool,
    /// Whether enrichment is paused because the volume disconnected mid-pass. Its
    /// coverage is intact and resumes on reconnect (never GC'd, never marked failed).
    pub paused: bool,
    /// Whether image indexing is DEFERRED on this volume because importance hasn't
    /// scored its folders yet: the master toggle is on, the drive index is ready, but
    /// importance has no data (fresh or a recompute still running). The scheduler
    /// enriches only override-covered folders until importance lands, then the
    /// unscored → scored bridge kicks the rest. The settings UI voices this honestly
    /// ("Working out which folders matter — image indexing starts right after")
    /// instead of the generic covered-count spinner, so a persistently-failing
    /// importance recompute surfaces as a visible wait rather than a silent "0 of N"
    /// (defer-until-scored: the residual risk must be VISIBLE, never silent).
    pub waiting_for_importance: bool,
    /// How many drive-index qualifying images fall in the folders COVERED at the
    /// current slider threshold — the honest denominator for the settings progress line
    /// "N of M in your covered folders", which can reach done at any slider position
    /// (unlike `qualifying_count`, the full volume total). `None` when importance hasn't
    /// scored the volume yet or image indexing is off (the same `stored_coverage` single
    /// source as the reclaim numbers, so they never disagree).
    pub covered_qualifying_count: Option<u64>,
    /// How many STORED rows fall OUTSIDE current coverage — indexed under a broader past
    /// setting and kept searchable (the slider is forward-only). Drives the quiet
    /// kept-rows line "K more indexed from broader settings — still searchable", which
    /// composes with the reclaim line as one narrative. `None` when importance is
    /// unscored or image indexing is off.
    pub kept_count: Option<u64>,
    /// How many of the covered images have no entry because their bytes are only in the cloud:
    /// the index leaves them out rather than download them. Not work that's left, so progress
    /// counts them out, and ❌ never "all indexed" while there are any. `None` until a pass has
    /// asked where the bytes are, and while image indexing is off.
    pub online_only_count: Option<u64>,
}
