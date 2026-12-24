//! Which folders are inside which, asked of many at once.
//!
//! A read that was stopped can leave tens of thousands of folders to the next one, so nothing here may go
//! through all of them per folder or per entry.

use std::collections::HashSet;

/// Whether `path` is `root` or in it.
pub(in crate::search) fn is_under(path: &str, root: &str) -> bool {
    path.strip_prefix(root)
        .is_some_and(|rest| rest.is_empty() || root.ends_with('/') || rest.starts_with('/'))
}

/// `path` and every folder above it, nearest first.
fn with_folders_above(path: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(path), |path| {
        let (parent, _) = path.trim_end_matches('/').rsplit_once('/')?;
        // A volume's own root can end in a `/`, and `/` is the whole of its name.
        Some(if parent.is_empty() { "/" } else { parent }).filter(|parent| parent.len() < path.len())
    })
}

/// A set of folders, by absolute path.
#[derive(Default)]
pub(crate) struct Folders {
    /// Without the `/` at the end that a volume's own root can have.
    names: HashSet<String>,
    /// As they were given, in byte order, so the ones in one folder are neighbors.
    sorted: Vec<String>,
}

impl Folders {
    pub(in crate::search) fn of(folders: &[String]) -> Self {
        let mut all = Self {
            names: folders.iter().map(|folder| bare(folder).to_string()).collect(),
            sorted: folders.to_vec(),
        };
        all.sorted.sort_unstable();
        all
    }

    /// Whether `path` is one of them, or in one.
    pub(in crate::search) fn hold(&self, path: &str) -> bool {
        !self.names.is_empty() && with_folders_above(path).any(|folder| self.names.contains(bare(folder)))
    }

    /// Whether the folder at `path` is one of them.
    pub(super) fn contain(&self, path: &str) -> bool {
        self.names.contains(bare(path))
    }

    /// The ones inside the folder at `path`, itself left out.
    pub(in crate::search) fn inside<'a>(&'a self, path: &str) -> impl Iterator<Item = &'a String> + use<'a> {
        let within = format!("{}/", bare(path));
        let first = self.sorted.partition_point(|folder| *folder <= within);
        self.sorted[first..]
            .iter()
            .take_while(move |folder| folder.starts_with(&within))
    }

    #[cfg(test)]
    pub(super) fn all(&self) -> &[String] {
        &self.sorted
    }
}

/// `folder` without the `/` at its end. Empty for `/`.
fn bare(folder: &str) -> &str {
    folder.strip_suffix('/').unwrap_or(folder)
}

/// `roots` without the ones inside another: reading the outer one reads them.
pub(super) fn outermost(roots: &[String]) -> Vec<String> {
    let mut sorted: Vec<&String> = roots.iter().collect();
    // Shortest first, so an outer folder is always met before what's in it.
    sorted.sort_unstable_by_key(|root| root.len());
    let mut kept: HashSet<&str> = HashSet::new();
    let mut outer = Vec::new();
    for root in sorted {
        if !with_folders_above(root).any(|folder| kept.contains(bare(folder))) {
            kept.insert(bare(root));
            outer.push(root.clone());
        }
    }
    outer.sort_unstable();
    outer
}
