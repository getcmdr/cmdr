//! Every tool's JSON input schema, one function per tool named after it. The host's table
//! entry says `schema: cmdr_agent_tools::schemas::<tool>()`.
//!
//! Derived, never authored: each schema comes from its tool's request type (`json::schema_of`),
//! so a field the tool never reads is a compiler warning and the schema can't drift from the
//! code. The wire bytes are pinned by the app's tools-list fixture; its diff is reviewed when a
//! request type changes. Every schema closes itself (`additionalProperties: false`), and every
//! property has a `type`.

use serde_json::Value;

use crate::jobs::{
    OperationStatusRequest, OperationsGetRequest, OperationsListRequest, QueueMoveLockedRequest, QueueRequest,
    RollbackRequest,
};
use crate::json;
use crate::read::AboutItemRequest;
use crate::read::FolderSizesRequest;
use crate::read::SearchRequest;
use crate::write::{
    CompressRequest, CreateFileRequest, CreateFolderRequest, ExtractRequest, RenameRequest, TagItemsRequest,
    TransferRequest, TrashRequest,
};

/// `queue`: pause, resume, or cancel operations, or answer what they wait on.
pub fn queue() -> Value {
    json::schema_of::<QueueRequest>()
}

/// `queue_move_locked`: answer a move's Locked-items question by unlocking them for the move.
pub fn queue_move_locked() -> Value {
    json::schema_of::<QueueMoveLockedRequest>()
}

/// `operations_list`: past operations from the journal, filtered and paged.
pub fn operations_list() -> Value {
    json::schema_of::<OperationsListRequest>()
}

/// `operations_get`: one past operation's header and a page of its items.
pub fn operations_get() -> Value {
    json::schema_of::<OperationsGetRequest>()
}

/// `operations_rollback`: take a finished operation back.
pub fn operations_rollback() -> Value {
    json::schema_of::<RollbackRequest>()
}

/// `search`: find files and folders across one drive by name, size, date, or type.
pub fn search() -> Value {
    json::schema_of::<SearchRequest>()
}

/// `list_dir`: a folder's children, from the drive index or one live read, sortable by size.
pub fn list_dir() -> Value {
    crate::read::list_dir_schema()
}

/// `folder_sizes`: how big each of several files and folders is, with the coverage each size earned.
pub fn folder_sizes() -> Value {
    json::schema_of::<FolderSizesRequest>()
}

/// `operation_status`: one operation's state by id, optionally waiting until it settles.
pub fn operation_status() -> Value {
    json::schema_of::<OperationStatusRequest>()
}

/// `about_item`: what one file or folder is, where it came from, what owns it, what removing it
/// costs.
pub fn about_item() -> Value {
    json::schema_of::<AboutItemRequest>()
}

/// `create_folder`: a new, empty folder in a folder, by path.
pub fn create_folder() -> Value {
    json::schema_of::<CreateFolderRequest>()
}

/// `create_file`: a new, empty file in a folder, by path.
pub fn create_file() -> Value {
    json::schema_of::<CreateFileRequest>()
}

/// `tag`: Finder color tags on files, by path.
pub fn tag_items() -> Value {
    json::schema_of::<TagItemsRequest>()
}

/// `copy`: copies of items into a folder, by path.
pub fn copy_items() -> Value {
    json::schema_of::<TransferRequest>()
}

/// `rename`: new names for items in their own folders, by path.
pub fn rename_items() -> Value {
    json::schema_of::<RenameRequest>()
}

/// `compress`: a new zip or 7z archive of items, by path.
pub fn compress_items() -> Value {
    json::schema_of::<CompressRequest>()
}

/// `move`: items into a folder, by path.
pub fn move_items() -> Value {
    json::schema_of::<TransferRequest>()
}

/// `trash`: items to the Trash, by path.
pub fn trash_items() -> Value {
    json::schema_of::<TrashRequest>()
}

/// `extract_archive`: an archive's entries into a folder, by path.
pub fn extract_archive() -> Value {
    json::schema_of::<ExtractRequest>()
}

#[cfg(test)]
mod tests;
