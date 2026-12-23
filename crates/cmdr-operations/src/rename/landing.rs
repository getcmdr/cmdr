//! Where a rename lands: whether it may take a name that's already taken, and where a
//! confirmed replace (`force`) goes (#2100, `../../DETAILS.md` § "Renames that run as moves").

use cmdr_fs::app_path::AppPath;

use super::same_local_file;
use super::validity;
use crate::host::EngineHost;

/// What an instant rename may do to an entry at its target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Landing {
    /// It refuses anything there: the target was free, or nobody confirmed a
    /// replace. A file created in the meantime is refused, ❌ never destroyed.
    Exclusive,
    /// It lands on its own entry: the same path, or a case-only respell the
    /// filesystem folds onto one entry. Nothing else is replaced.
    OntoItself,
    /// A confirmed replace of a folder, or of a target nothing could read. The
    /// rename refuses a folder that holds anything, and what it does replace is
    /// gone, so the journal says it `Overwrote`.
    MayReplace,
}

impl Landing {
    /// Whether the rename is allowed onto a name that's taken.
    pub(super) fn may_land_on_an_entry(self) -> bool {
        !matches!(self, Self::Exclusive)
    }
}

/// Where a confirmed replace (`force`) goes.
pub(super) enum ForcedLanding {
    /// An instant rename, landing as the [`Landing`] says.
    Instant(Landing),
    /// A move under Overwrite (`start_rename_as_move`): a FILE holds the name,
    /// and only the move sets it aside and journals what replacing it cost.
    ReplaceByMove,
}

/// What a confirmed replace of `to` by `from` meets, read once before it runs.
///
/// A file (or link) at the target → [`ForcedLanding::ReplaceByMove`]. A folder
/// stays an instant rename that may replace it: a move would MERGE into it, and
/// a folder that holds something is refused everywhere (`Volume::rename`). The
/// entry itself (a case-only respell) stays an instant self-rename, and a free
/// name an exclusive one.
pub(super) async fn forced_landing(
    host: &EngineHost,
    volume_id: &str,
    natives: Option<&(std::path::PathBuf, std::path::PathBuf)>,
    from: &AppPath,
    to: &AppPath,
) -> ForcedLanding {
    if let Some((from_native, to_native)) = natives {
        if from_native == to_native {
            return ForcedLanding::Instant(Landing::OntoItself);
        }
        // On the blocking pool: a "local" path can be a network mount (smbfs, NFS), where a
        // stat can block for minutes and would stall a runtime worker. A probe task that didn't
        // finish answers as an unreadable target does (`MayReplace`).
        let (from_native, to_native) = (from_native.clone(), to_native.clone());
        return host
            .runtime()
            .spawn_blocking(move || local_forced_landing(&from_native, &to_native))
            .await
            .unwrap_or(ForcedLanding::Instant(Landing::MayReplace));
    }
    if from == to {
        return ForcedLanding::Instant(Landing::OntoItself);
    }
    // The rename itself refuses an unregistered volume in its own words.
    let Some(volume) = host.volumes().get(volume_id) else {
        return ForcedLanding::Instant(Landing::Exclusive);
    };
    match volume.get_metadata(to).await {
        Err(cmdr_fs::volume::VolumeError::NotFound(_)) => ForcedLanding::Instant(Landing::Exclusive),
        Err(_) => ForcedLanding::Instant(Landing::MayReplace),
        Ok(_) if validity::lands_on_itself(host, volume.as_ref(), volume_id, from, to).await => {
            ForcedLanding::Instant(Landing::OntoItself)
        }
        Ok(target) if target.is_directory => ForcedLanding::Instant(Landing::MayReplace),
        Ok(_) => ForcedLanding::ReplaceByMove,
    }
}

/// [`forced_landing`]'s local probe: two `lstat`s, run on the blocking pool.
fn local_forced_landing(from: &std::path::Path, to: &std::path::Path) -> ForcedLanding {
    match cmdr_fs::disk::symlink_metadata(to) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ForcedLanding::Instant(Landing::Exclusive),
        Err(_) => ForcedLanding::Instant(Landing::MayReplace),
        Ok(target)
            if cmdr_fs::disk::symlink_metadata(from)
                .is_ok_and(|source| same_local_file((from, &source), (to, &target))) =>
        {
            ForcedLanding::Instant(Landing::OntoItself)
        }
        Ok(target) if target.is_dir() => ForcedLanding::Instant(Landing::MayReplace),
        Ok(_) => ForcedLanding::ReplaceByMove,
    }
}
