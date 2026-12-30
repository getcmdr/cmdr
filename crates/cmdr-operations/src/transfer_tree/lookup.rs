//! Finding the row a failure names, by the path its error carries
//! (`WriteOperationError::item_path`), read in the tree's space (`keys.rs`):
//! its source's row (by the source's own path, or by where it lands), then
//! down one name per component.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::path::Path;

use cmdr_fs::app_path::AppPath;

use super::keys::{TreePath, TreeSources};
use super::model::{NodeId, TreeModel};

impl TreeModel {
    /// The row a failure's path names (its wire text), a source-side or a
    /// destination-side one, read in the tree's space: its source's row (by the
    /// source's own path, or by where it lands), then down one name per
    /// component. `None` for a path the tree never held (an operation-wide
    /// refusal, a landing renamed on a clash). O(sources + depth × siblings), for the rare
    /// caller with nothing but a path (a failure), ❌ never per file.
    pub(crate) fn node_at_failure(&self, text: &str) -> Option<NodeId> {
        match &self.sources {
            TreeSources::Native(sources) => self.node_at(sources, &*Path::of_failure(text)?),
            TreeSources::App(sources) => self.node_at(sources, &*AppPath::of_failure(text)?),
        }
    }

    fn node_at<P: TreePath + ?Sized>(&self, sources: &HashMap<P::Key, NodeId>, path: &P) -> Option<NodeId> {
        let (node, below) = under_a_source(sources, path).or_else(|| self.under_a_landing(sources, path))?;
        below.iter().try_fold(node, |at, name| self.child_named(at, name))
    }

    /// The source whose landing `path` sits under, and the names below it. Two
    /// sources with one name can't both land under it, so that name answers
    /// neither rather than a guess.
    fn under_a_landing<P: TreePath + ?Sized>(
        &self,
        sources: &HashMap<P::Key, NodeId>,
        path: &P,
    ) -> Option<(NodeId, Vec<String>)> {
        // Every folder, not the first that holds the path: a cross-FS move's
        // staging folder sits inside its destination.
        P::folders_in(&self.landing.folders)
            .iter()
            .filter_map(|folder| path.names_below(folder.borrow()))
            .find_map(|below| self.landed_source::<P>(sources, below))
    }

    /// The source that landed as `below`'s first name (a Retry's, as its first few), and the rest.
    fn landed_source<P: TreePath + ?Sized>(
        &self,
        sources: &HashMap<P::Key, NodeId>,
        below: Vec<String>,
    ) -> Option<(NodeId, Vec<String>)> {
        let first = below.first()?;
        // The source that lands under that name, else the one whose own name it
        // is (a path that names where a source would have landed unrenamed).
        let leaves = &self.landing.leaves;
        let landed = |source: &P| source.landed_as(leaves).filter(|names| below.starts_with(names));
        let node = only_source::<P>(sources, |source| landed(source).is_some())
            .or_else(|| only_source::<P>(sources, |source| source.own_name().as_deref() == Some(first.as_str())))?;
        let took = sources.keys().find_map(|source| landed(source.borrow()));
        let rest = below[took.map_or(1, |names| names.len())..].to_vec();
        Some((node, rest))
    }
}

/// The source `path` sits under (the deepest), and the names below it.
fn under_a_source<P: TreePath + ?Sized>(sources: &HashMap<P::Key, NodeId>, path: &P) -> Option<(NodeId, Vec<String>)> {
    let (source, node) = sources
        .iter()
        .filter(|(source, _)| path.is_under((*source).borrow()))
        .max_by_key(|(source, _)| (*source).borrow().text_len())?;
    Some((*node, path.names_below(source.borrow())?))
}

/// The one source `matches` picks, or `None` when none or several do.
fn only_source<P: TreePath + ?Sized>(
    sources: &HashMap<P::Key, NodeId>,
    matches: impl Fn(&P) -> bool,
) -> Option<NodeId> {
    let mut picked = sources
        .iter()
        .filter(|(source, _)| matches((*source).borrow()))
        .map(|(_, node)| *node);
    let node = picked.next()?;
    picked.next().is_none().then_some(node)
}
