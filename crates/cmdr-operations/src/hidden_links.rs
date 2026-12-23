//! A listing's word on a link, on a backend whose listings can't be trusted to
//! mark one ([`BackendKind::listings_mark_links`]).
//!
//! A Samba share lists a Unix symlink as the folder it points to, with no
//! `is_symlink`, so a walk that merges or descends on the listing alone acts
//! through the link: on its target's files, a folder the user never picked
//! (#613). There, a listed folder is a folder only once `Volume::entry_kind`
//! says so, one round trip per folder. Everywhere else the listing is the
//! answer and these cost nothing.
//!
//! [`BackendKind::listings_mark_links`]: cmdr_fs::volume::BackendKind::listings_mark_links

use std::borrow::Cow;

use cmdr_fs::app_path::AppPath;

use crate::transfer::volume::listed_path;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};

/// Whether `volume`'s listing may call a link the plain folder `entry`, so
/// nothing that reads the listing alone (a pane's cached copy included) may
/// take it as a real folder.
pub(crate) fn listed_folder_may_be_a_link(volume: &dyn Volume, entry: &FileEntry) -> bool {
    entry.is_directory && !entry.is_symlink && !volume.backend_kind().listings_mark_links()
}

/// `volume.list_directory(dir)`, with `is_symlink` set on every entry that
/// `entry_kind` names a link where the listing may have called one a folder.
/// `is_directory` stays, as every backend's listing keeps it for a link to a
/// folder, so the entries read exactly as a link-marking backend lists them.
/// One `entry_kind` per listed folder there, none anywhere else.
pub(crate) async fn list_marking_hidden_links(
    volume: &dyn Volume,
    dir: &AppPath,
) -> Result<Vec<FileEntry>, VolumeError> {
    let mut entries = volume.list_directory(dir, None).await?;
    for entry in entries.iter_mut() {
        if listed_folder_may_be_a_link(volume, entry)
            && volume.entry_kind(&listed_path(entry)?).await? == EntryKind::Symlink
        {
            entry.is_symlink = true;
        }
    }
    Ok(entries)
}

/// `entry`, listed at `path`, as it is where it meets an entry of its name: a share the OS
/// mounted is a volume over a local path, whose listing calls a link a folder, and `entry_kind`
/// proves one that leads back up its own path (#2224). Marked `is_symlink`, it's settled as the
/// leaf it is, ❌ never merged through. Asked only of a folder at a clash, and of a folder selected
/// for a move (`transfer/volume/move_hints.rs`), so a listing costs nothing more there; none on a
/// backend with no local path, whose listing marked its links.
pub(crate) async fn as_met_at_a_clash<'e>(
    volume: &dyn Volume,
    path: &AppPath,
    entry: &'e FileEntry,
) -> Result<Cow<'e, FileEntry>, VolumeError> {
    if !entry.is_directory || entry.is_symlink || volume.local_path().is_none() {
        return Ok(Cow::Borrowed(entry));
    }
    if volume.entry_kind(path).await? != EntryKind::Symlink {
        return Ok(Cow::Borrowed(entry));
    }
    let mut link = entry.clone();
    link.is_symlink = true;
    Ok(Cow::Owned(link))
}

/// Marks `is_symlink` on every entry of `entries` (listed by `volume`) whose own stat names a link,
/// files included, where the volume's listings may hide one. An agent's walk asks it of each level
/// (`transfer/volume/merge.rs`), so a Samba link to a FILE is a link too: one `entry_kind` per
/// listed entry there, none on a backend whose listings mark links: one round trip per entry, so
/// an agent's copy off an SMB share pays about one extra stat per file (unmeasured; a person's copy
/// pays nothing). Samba older than 4.22 answers the stat through the link, so nothing marks its
/// links (an accepted limit, `docs/threat-model.md`).
pub(crate) async fn mark_every_hidden_link(volume: &dyn Volume, entries: &mut [FileEntry]) -> Result<(), VolumeError> {
    if volume.backend_kind().listings_mark_links() {
        return Ok(());
    }
    for entry in entries.iter_mut().filter(|entry| !entry.is_symlink) {
        // An entry whose stat won't answer can't be told from a link, so it's marked one and left
        // out (counted `link`), ❌ never failing its whole folder. A dropped connection isn't that
        // entry's answer: it fails the level, which the outage wait takes from there.
        match volume.entry_kind(&listed_path(entry)?).await {
            Ok(EntryKind::Symlink) => entry.is_symlink = true,
            Ok(_) => {}
            Err(e) if e.transport_fault().is_some() => return Err(e),
            Err(_) => entry.is_symlink = true,
        }
    }
    Ok(())
}
