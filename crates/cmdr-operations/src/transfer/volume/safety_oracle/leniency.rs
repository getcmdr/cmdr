//! What the harness set up that excuses a step from part of a clause.

use super::super::snapshot::is_at_or_under;

/// What the person may lose without it counting against the engine, beyond
/// what the step authorized: a volume that refuses every delete, or whose
/// session went away mid-step and stayed away, keeps Cmdr's scratch files
/// with no way to take them off (`transfer/CLAUDE.md`: a stop's cleanup never
/// waits on the share).
// DEFAULT-OK: no leniency is the strict oracle, the honest starting point.
#[derive(Clone, Debug, Default)]
pub(crate) struct Leniency {
    /// The names of the volumes that refuse every delete.
    pub(crate) deletes_refused: Vec<String>,
    /// The names of the volumes whose session went away during the step and
    /// didn't come back before it settled.
    pub(crate) sessions_gone: Vec<String>,
    /// `(volume, path)` of each delete the volume turned down once during the
    /// step: what sits at or under that path may stay.
    pub(crate) deletes_refused_at: Vec<(String, String)>,
    /// `(volume, path)` of each stat the volume answered with an error during
    /// the step: a move can't tell whether that original changed, so it may
    /// keep it, as long as it says so.
    pub(crate) looks_refused_at: Vec<(String, String)>,
}

impl Leniency {
    /// Whether scratch Cmdr left at `path` on `volume` may stay there unreported.
    pub(super) fn keeps_scratch(&self, volume: &str, path: &str) -> bool {
        self.deletes_refused
            .iter()
            .chain(&self.sessions_gone)
            .any(|lenient| lenient == volume)
            || self
                .deletes_refused_at
                .iter()
                .any(|(refusing, refused)| refusing == volume && is_at_or_under(path, refused))
    }

    /// Whether the volume turned down a look at the file at `path`.
    pub(super) fn look_was_refused(&self, volume: &str, path: &str) -> bool {
        self.looks_refused_at
            .iter()
            .any(|(refusing, refused)| refusing == volume && refused == path)
    }
}
