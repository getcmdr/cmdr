//! What `multi_rename` has to go by for an agent working under a grant: links that are links, entries outside with a
//! name and a kind alone, a selection in an order that tells nothing, and the media fields of the files that were
//! judged. Why each: `../../DETAILS.md` § Scopes.

use std::collections::HashSet;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::FileEntry;

use crate::tools::from_app::{LoaderAsk, from_app};
use crate::tools::read::inspect::Held;
use cmdr_multi_rename::media::Loader;

/// The folder's entries as a caller that doesn't read through links may know them: a link is a link, whether
/// a folder is behind it or nothing.
pub(super) fn without_what_links_lead_to(mut siblings: Vec<FileEntry>) -> Vec<FileEntry> {
    for entry in siblings.iter_mut().filter(|entry| entry.is_symlink) {
        entry.is_directory = false;
    }
    siblings
}

/// The volume's own reads, or for a caller with a grant (`held`) the reads of the files that are in `folder` where the
/// grant holds it. On a server links are the server's, and its volume reads the file.
pub(super) fn loader_for(
    held: Option<&Held>,
    folder: &AppPath,
    volume_id: String,
    runtime: &tokio::runtime::Handle,
) -> Loader {
    let disk = held.and_then(|held| {
        let native = cmdr_fs::app_path::app_text::native(&folder.wire())?;
        held.covers(&native).then(|| held.disk(folder.to_owned()))
    });
    (from_app().renames.loader)(LoaderAsk {
        disk,
        volume_id,
        runtime: runtime.clone(),
    })
}

/// The folder's entries as a caller with a grant may know them: one outside is a name and a kind, with no date for a
/// mask to say.
pub(super) fn without_facts_outside(siblings: &[FileEntry], is_inside: impl Fn(&str) -> bool) -> Vec<FileEntry> {
    let mut shown = siblings.to_vec();
    for entry in shown.iter_mut().filter(|entry| !is_inside(&entry.listed_name())) {
        (entry.size, entry.modified_at) = (None, None);
    }
    shown
}

/// The selection in the order `list_pane_files` gives a pane whose own order would tell (`[C]` counts by it): the
/// links and the entries with facts left out after all the others, by name.
pub(super) fn in_an_order_that_tells_nothing(
    names: Vec<String>,
    siblings: &[FileEntry],
    leaves_out_facts: impl Fn(&str) -> bool,
) -> Vec<String> {
    let links: HashSet<_> = siblings
        .iter()
        .filter(|entry| entry.is_symlink)
        .map(FileEntry::listed_name)
        .collect();
    let (mut last, mut first): (Vec<_>, Vec<_>) = names
        .into_iter()
        .partition(|name| links.contains(name.as_str()) || leaves_out_facts(name));
    last.sort_unstable();
    first.append(&mut last);
    first
}
