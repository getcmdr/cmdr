//! `copy`: copies of items land in a folder, by path, with no pane or dialog.
//!
//! A thin tool over the transfer layer (`transfer.rs`): the layer places every end, runs the
//! sensitive gate, holds the destination and the sources to what was planned, and starts the
//! engine from what a person agreed to. Nothing here decides what's safe, so no copy can run
//! around the gate or around a person's yes.

use serde_json::Value;

use super::transfer::{TransferRequest, start};
use super::transfer_answer::{TransferAnswer, shape};
use super::transfer_kind::TransferKind;
use super::transfer_refusal::TransferRefusal;
use crate::ctx::{CallCtx, ToolAnswer};
use crate::host::Host;
use crate::json;
use crate::tool::{Failure, Tool};

/// The tool: a copy over the transfer layer.
struct CopyItems;

impl Tool for CopyItems {
    type Request = TransferRequest;
    type Answer = TransferAnswer;
    type Refusal = TransferRefusal;

    async fn run(
        host: &Host,
        call: &CallCtx,
        request: TransferRequest,
    ) -> Result<TransferAnswer, Failure<TransferRefusal>> {
        start(host, call, TransferKind::Copy, &request).await
    }

    fn shape(answer: TransferAnswer, _budget: usize) -> Value {
        shape(answer)
    }
}

/// `copy`: copy items into a folder, planned and gated first, credited to the caller.
pub async fn copy_items(host: &Host, ctx: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<CopyItems>(host, ctx, params).await
}

#[cfg(test)]
mod tests;
