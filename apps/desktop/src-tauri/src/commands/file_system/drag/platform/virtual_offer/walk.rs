//! The walk that turns a drag's items into the flat entry list a file group descriptor carries:
//! each item, and for a folder everything under it, parents before children, with paths
//! relative to the folder the drop lands in.
//!
//! Heap-held (the folders it's inside live on a `Vec`, ❌ never a future per level) and
//! link-guarded through `cmdr_fs::volume::link_walk`, as the macOS promise walk is
//! (`crate::native_drag::fulfillment`): a listing's `is_directory` follows links on some
//! backends, and a folder leading back up would offer the same tree again and again.

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, ListedFolder, Namer, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::link_walk::{Descending, RootLinks, WalkPath, descend_into, walk_root};

use super::{OfferPlan, OfferedEntry, Resolve, descriptor_path};
use crate::file_system::volume::{Volume, VolumeError};

/// Why a dragged item was left out of the offer.
#[derive(Debug)]
enum LeftOut {
    /// Its volume went away since the drag started.
    VolumeGone,
    /// Reading its tree failed.
    Read(VolumeError),
    /// A name in it isn't one a descriptor carries (a `\`, a character Windows can't store),
    /// or a path in it is past `MAX_PATH`.
    Unofferable,
    /// It's a link in an archive, which has no bytes and which no descriptor carries.
    Link,
}

impl std::fmt::Display for LeftOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::VolumeGone => f.write_str("its volume is gone"),
            Self::Read(error) => write!(f, "reading it failed: {}", cmdr_fs::log_error::LogError(error)),
            Self::Unofferable => f.write_str("a name or path in it doesn't fit a file descriptor"),
            Self::Link => f.write_str("it's a link in an archive"),
        }
    }
}

impl From<VolumeError> for LeftOut {
    fn from(error: VolumeError) -> Self {
        Self::Read(error)
    }
}

/// The offer for `items`: each walked whole, or left out whole (named in `left_out`) when any
/// part of it can't be offered, so the drop never quietly lands part of a folder.
pub(in crate::commands::file_system::drag::platform) async fn plan_offer(
    resolve: &Resolve,
    items: &[AppPathBuf],
) -> OfferPlan {
    let mut plan = OfferPlan::default();
    for (index, item) in items.iter().enumerate() {
        let start = plan.entries.len();
        let links = plan.links_left_out.len();
        if let Err(why) = walk_item(resolve, item, index, &mut plan).await {
            log::info!(
                target: "drag_out",
                "leaving a dragged item out of the offer ({why}): {}",
                LogPrivate::path(item)
            );
            plan.entries.truncate(start);
            plan.links_left_out.truncate(links);
            plan.left_out.push(index);
        }
    }
    plan
}

/// The descriptor units of the app name `name`, or `Unofferable`. Spelled in UTF-16's own
/// alphabet first: a server's or a zip's differs (#1244).
fn native_units(name: &AppName) -> Result<Vec<u16>, LeftOut> {
    let name = name.respelled_for(Namer::Units);
    name.to_native_windows().map_err(|_| LeftOut::Unofferable)
}

/// One folder the walk is inside: what's left of its listing, and where it sits.
struct OpenFolder {
    source: AppPathBuf,
    relative: Vec<u16>,
    path: WalkPath,
    entries: std::vec::IntoIter<FileEntry>,
}

/// Appends `item`'s entries to `plan`, and the names of the links it comes without.
///
/// ❗ An archive's link is never offered: read as a file it has no bytes, and one failed read
/// would end the whole drop (`Volume::links_land_last`).
async fn walk_item(resolve: &Resolve, item: &AppPath, index: usize, plan: &mut OfferPlan) -> Result<(), LeftOut> {
    let OfferPlan {
        entries,
        links_left_out,
        ..
    } = plan;
    let volume = resolve(item).ok_or(LeftOut::VolumeGone)?;
    let volume: &dyn Volume = volume.as_ref();
    let leaf = item.file_name().ok_or(LeftOut::Unofferable)?;
    let relative = descriptor_path(&[], &native_units(leaf)?).ok_or(LeftOut::Unofferable)?;
    let meta = volume.get_metadata(item).await?;
    let links_stay_out = volume.links_land_last();
    if links_stay_out && meta.is_symlink {
        return Err(LeftOut::Link);
    }
    entries.push(OfferedEntry {
        relative: relative.clone(),
        is_dir: meta.is_directory,
        size: meta.size,
        modified_unix: meta.modified_at,
        source: item.to_owned(),
        item: index,
    });
    if !meta.is_directory {
        return Ok(());
    }

    let mut root_links = RootLinks::default();
    let mut inside = vec![OpenFolder {
        source: item.to_owned(),
        relative,
        path: walk_root(volume, item).await,
        entries: volume.list_directory(item, None).await?.into_iter(),
    }];
    while let Some(folder) = inside.last_mut() {
        let Some(child) = folder.entries.next() else {
            inside.pop();
            continue;
        };
        // The listing already checked the phone or server's name as one name (`FileEntry.name` is typed).
        let name: &AppName = &child.name;
        if links_stay_out && child.is_symlink {
            links_left_out.push(name.shown().into_owned());
            continue;
        }
        let source = ListedFolder::new(&folder.source)
            .join(name)
            .map_err(|_| LeftOut::Unofferable)?;
        let relative = descriptor_path(&folder.relative, &native_units(name)?).ok_or(LeftOut::Unofferable)?;
        if !child.is_directory {
            entries.push(OfferedEntry {
                relative,
                is_dir: false,
                size: child.size,
                modified_unix: child.modified_at,
                source,
                item: index,
            });
            continue;
        }
        let descending = descend_into(
            volume,
            &source,
            child.is_symlink,
            child.node_id,
            &folder.path,
            item,
            &mut root_links,
        )
        .await?;
        let path = match descending {
            Descending::Into(path) => path,
            Descending::LoopsBack => {
                log::info!(
                    target: "drag_out",
                    "leaving out {}, a link back to a folder this drag is already inside",
                    LogPrivate::path(&source)
                );
                continue;
            }
        };
        entries.push(OfferedEntry {
            relative: relative.clone(),
            is_dir: true,
            size: None,
            modified_unix: child.modified_at,
            source: source.clone(),
            item: index,
        });
        let listed = volume.list_directory(&source, None).await?;
        inside.push(OpenFolder {
            source,
            relative,
            path,
            entries: listed.into_iter(),
        });
    }
    Ok(())
}
