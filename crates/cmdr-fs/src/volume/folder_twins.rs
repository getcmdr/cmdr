//! Two names in one folder that lead to the same folder on the server.

/// A picked folder and the one beside it that the server lists as the same folder: one is a link to
/// the other, and nothing says which ([`Volume::undecided_folder`](super::Volume::undecided_folder)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderTwins {
    /// The picked one, by its place among the picked items.
    pub picked: usize,
    /// The other one's name, as the folder lists it. Nobody picked it.
    pub beside: String,
}
