//! The write tools: what changes files by path, planned from places and run through the engine.
//!
//! - `create_folder` / `create_file`: one new entry in a folder, an instant managed op the
//!   engine's own create journals.
//! - `tag_items`: Finder color tags on files, written and journaled through the host's `Tags`.
//! - `copy_items` / `move_items`: copies of items, or the items themselves, into a folder, over the
//!   transfer layer (`transfer.rs`).
//! - `trash_items`: items to the Trash where there is one, over the layer's gate for sources that
//!   leave their place (`trash.rs`).
//! - `extract_archive`: an archive's entries into a folder, as a copy over the same layer (`extract.rs`).
//! - `rename_items` and `compress_items`: new names in place, and a new archive, over the same
//!   layer's gate and consent (`gate.rs`, `start_from.rs`).
//!
//! Every write is planned as a [`WriteIntent`](crate::WriteIntent) first (`intent.rs`), so
//! `dryRun` answers the plan and the real call runs from the same one. The verdict on whether
//! undo can reverse a write comes from the engine's `plan_reversibility`, ❌ never a table here.
//! Every write passes the call's initiator.

mod carried;
mod compress;
mod copy;
mod create;
#[cfg(test)]
mod credit_tests;
mod extract;
mod gate;
#[cfg(test)]
mod host_tests;
mod intent;
mod light;
mod move_items;
mod place;
mod rename;
#[cfg(test)]
mod rollback_tests;
mod start_from;
mod tag;
mod terms;
mod transfer;
mod transfer_answer;
mod transfer_kind;
mod transfer_refusal;
mod trash;

pub(crate) use compress::CompressRequest;
pub use compress::{compress_items, plan_compress};
pub use copy::copy_items;
pub(crate) use create::{CreateFileRequest, CreateFolderRequest, CreateRefusal};
pub use create::{create_file, create_folder};
pub(crate) use extract::{ExtractRefusal, ExtractRequest};
pub use extract::{extract_archive, plan_extract};
pub use light::{LightWrite, plan_light_write};
pub use move_items::move_items;
pub(crate) use rename::RenameRequest;
pub use rename::{plan_rename, rename_items};
pub use tag::tag_items;
pub(crate) use tag::{TagItemsRequest, TagRefusal};
pub(crate) use transfer::TransferRequest;
pub use transfer::{plan_transfer, start_transfer};
pub use transfer_kind::TransferKind;
pub(crate) use transfer_refusal::TransferRefusal;
pub(crate) use trash::TrashRequest;
pub use trash::{plan_trash, trash_items};
