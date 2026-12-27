//! Trees for the pure half's tests: a nested spec (`d("docs", [f("a.txt", 1, 100)])`)
//! built into a `SyncTree`, and the rows read back as paths.

use crate::model::{ItemId, NodeId, NodeKind, PlanAction, SyncNode, SyncPairs, SyncTree, SyncTreeBuilder, Verdict};

/// One entry of a test tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Spec {
    Entry(SyncNode),
    Dir(String, Vec<Spec>),
    /// A folder whose listing failed.
    Locked(String),
    /// A folder the walk listed but left some entries of out (hidden ones, junk).
    Hiding(String, Vec<Spec>),
    /// A folder the walk didn't open (Subfolders is off).
    Unopened(String),
    /// An item its folder lists and no path reaches.
    Unreached(SyncNode),
}

pub(crate) fn f(name: &str, size: u64, mtime: u64) -> Spec {
    entry(name, NodeKind::File, Some(size), Some(mtime))
}

pub(crate) fn link(name: &str, size: u64, mtime: u64) -> Spec {
    entry(name, NodeKind::Symlink, Some(size), Some(mtime))
}

pub(crate) fn entry(name: &str, kind: NodeKind, size: Option<u64>, mtime: Option<u64>) -> Spec {
    Spec::Entry(SyncNode {
        name: name.to_string(),
        kind,
        size,
        mtime,
    })
}

pub(crate) fn d(name: &str, children: Vec<Spec>) -> Spec {
    Spec::Dir(name.to_string(), children)
}

/// A folder holding `children` plus entries the walk left out of the tree.
pub(crate) fn hiding(name: &str, children: Vec<Spec>) -> Spec {
    Spec::Hiding(name.to_string(), children)
}

/// `spec`'s file, as a row no path reaches.
pub(crate) fn unreached(spec: Spec) -> Spec {
    match spec {
        Spec::Entry(node) => Spec::Unreached(node),
        other => other,
    }
}

pub(crate) fn locked(name: &str) -> Spec {
    Spec::Locked(name.to_string())
}

pub(crate) fn unopened(name: &str) -> Spec {
    Spec::Unopened(name.to_string())
}

fn dir_node(name: &str) -> SyncNode {
    SyncNode {
        name: name.to_string(),
        kind: NodeKind::Dir,
        size: None,
        mtime: None,
    }
}

/// A tree whose root holds `children`.
pub(crate) fn tree(children: Vec<Spec>) -> SyncTree {
    let mut builder = SyncTreeBuilder::new();
    let root = builder.tree().root();
    add(&mut builder, root, children);
    builder.build()
}

/// A side that lists `children` and was cut off after them.
pub(crate) fn cut_off(children: Vec<Spec>) -> SyncTree {
    let mut builder = SyncTreeBuilder::new();
    let root = builder.tree().root();
    add(&mut builder, root, children);
    builder.mark_may_hold_more();
    builder.build()
}

/// A tree whose root couldn't be read.
pub(crate) fn unreadable_root() -> SyncTree {
    let mut builder = SyncTreeBuilder::new();
    let root = builder.tree().root();
    builder.mark_unreadable(root).expect("the root is a folder");
    builder.build()
}

fn add(builder: &mut SyncTreeBuilder, parent: NodeId, children: Vec<Spec>) {
    let nodes: Vec<SyncNode> = children
        .iter()
        .map(|spec| match spec {
            Spec::Entry(node) | Spec::Unreached(node) => node.clone(),
            Spec::Dir(name, _) | Spec::Hiding(name, _) | Spec::Locked(name) | Spec::Unopened(name) => dir_node(name),
        })
        .collect();
    let ids: Vec<NodeId> = builder
        .add_children(parent, nodes)
        .expect("a test tree lists each folder once")
        .collect();
    for (id, spec) in ids.into_iter().zip(children) {
        match spec {
            Spec::Entry(_) | Spec::Unopened(_) => {}
            Spec::Dir(_, grandchildren) => add(builder, id, grandchildren),
            Spec::Hiding(_, grandchildren) => {
                add(builder, id, grandchildren);
                builder.mark_left_out(id);
            }
            Spec::Unreached(_) => builder.mark_unreached(id),
            Spec::Locked(_) => builder.mark_unreadable(id).expect("a folder"),
        }
    }
}

/// A row's path, its folders' names joined by `/`, spelled as the left side has
/// it where it has one.
pub(crate) fn path(pairs: &SyncPairs, left: &SyncTree, right: &SyncTree, item: ItemId) -> String {
    let mut names = Vec::new();
    let mut next = Some(item);
    while let Some(id) = next {
        let row = pairs.get(id);
        let name = match (row.left, row.right) {
            (Some(l), _) => &left.node(l).name,
            (None, Some(r)) => &right.node(r).name,
            (None, None) => "?",
        };
        names.push(name.to_string());
        next = row.parent;
    }
    names.reverse();
    names.join("/")
}

/// Every row as `(path, verdict)`, in order.
pub(crate) fn verdicts(pairs: &SyncPairs, left: &SyncTree, right: &SyncTree) -> Vec<(String, Verdict)> {
    pairs
        .iter()
        .map(|(id, row)| (path(pairs, left, right, id), row.verdict))
        .collect()
}

/// Every row as `(path, action)`, in order.
pub(crate) fn actions(pairs: &SyncPairs, left: &SyncTree, right: &SyncTree) -> Vec<(String, PlanAction)> {
    pairs
        .iter()
        .map(|(id, row)| (path(pairs, left, right, id), row.action))
        .collect()
}

/// The row at `path`.
pub(crate) fn row_at(pairs: &SyncPairs, left: &SyncTree, right: &SyncTree, at: &str) -> ItemId {
    pairs
        .iter()
        .map(|(id, _)| id)
        .find(|&id| path(pairs, left, right, id) == at)
        .unwrap_or_else(|| panic!("no row at {at}"))
}
