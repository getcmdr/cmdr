//! The path-addressed reads: a question over explicit places, answered from what the host's
//! indexes and walks hold, never from a pane.
//!
//! - `about_item`: what one file or folder is, where it came from, what owns it, what removing
//!   it would mean.
//! - `list_dir`: a folder's children with honest coverage, from the index or one live read.
//! - `folder_sizes`: how big each of several files and folders is, from the index, with the coverage each size earned.
//! - `search`: the live and indexed search over explicit places.

mod about;
mod inside;
pub(crate) mod listing;
mod missed;
mod search;
mod sizes;

pub(crate) use about::AboutItemRequest;
pub use about::about_item;
pub(crate) use listing::{ListDirRefusal, list_dir_schema};
pub use listing::{human_size, list_dir};
pub(crate) use search::{SearchRefusal, SearchRequest};
pub use search::{row_limit, run_search, search, shape_ai_search, wait_budget};
pub(crate) use sizes::FolderSizesRequest;
pub use sizes::folder_sizes;
