//! What a [`VolumeCopyConfig`] says when nobody said it, and one read off a local start's config.

use super::*;

impl Default for VolumeCopyConfig {
    fn default() -> Self {
        Self {
            progress_interval_ms: DEFAULT_PROGRESS_INTERVAL_MS,
            conflict_resolution: ConflictResolution::Stop,
            max_conflicts_to_show: 100,
            preview_id: None,
            pre_known_conflicts: Vec::new(),
            leaves: TransferLeaves::default(),
            compression_level: None,
            space_shortfall: SpaceShortfall::Refuse,
            source_kinds: None,
            os_junk_files: cmdr_fs::os_junk_files::OsJunkFiles::Include,
            only_files: NameFilter::default(),
            remember_originals: false,
            warned_of_lost_streams: false,
            accept_hidden_links: false,
            first_started_by_agent: false,
            pastes_cut: false,
            answers: None,
            already_gone: Vec::new(),
            landed_before: LandedBefore::default(),
            is_extract: false,
            archive_links_left_out: 0,
            swaps_left_out: 0,
        }
    }
}

impl From<&WriteOperationConfig> for VolumeCopyConfig {
    fn from(config: &WriteOperationConfig) -> Self {
        Self {
            progress_interval_ms: config.progress_interval_ms,
            conflict_resolution: config.conflict_resolution,
            max_conflicts_to_show: config.max_conflicts_to_show,
            preview_id: config.preview_id.clone(),
            pre_known_conflicts: config.pre_known_conflicts.clone(),
            leaves: config.leaves.clone(),
            // `WriteOperationConfig` is the legacy local-only path (no archive
            // routing rides it), so the level has no source here.
            compression_level: None,
            space_shortfall: config.space_shortfall,
            source_kinds: config.source_kinds,
            os_junk_files: config.os_junk_files,
            only_files: config.only_files.clone(),
            remember_originals: false,
            warned_of_lost_streams: config.warned_of_lost_streams,
            accept_hidden_links: false,
            first_started_by_agent: false,
            pastes_cut: false,
            answers: config.answers.clone(),
            already_gone: config.already_gone.clone(),
            landed_before: config.landed_before.clone(),
            is_extract: false,
            archive_links_left_out: 0,
            swaps_left_out: 0,
        }
    }
}
