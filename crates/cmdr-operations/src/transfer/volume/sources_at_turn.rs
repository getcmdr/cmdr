//! What a cross-volume copy copies, settled when its turn comes rather than when it was
//! asked for: it can wait behind a long transfer, and the world goes on meanwhile.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::Volume;
use cmdr_operation_log::types::OperationId;

use super::super::super::event_sinks::OperationEventSink;
use super::super::super::source_binding::{ExpectedSources, retain_bound_sources_on};
use super::super::super::state::WriteOperationState;
use super::super::super::types::{VolumeCopyConfig, WriteOperationError, WriteOperationType};

/// How a copy finds out what it copies once it's admitted.
pub(crate) enum SourcesAtTurn {
    /// The sources it was started with, held to what their caller was promised
    /// (`../../source_binding.rs`), or asked about when some left meanwhile.
    AsAsked(Option<ExpectedSources>),
    /// Its one source is an archive's root, and what's in the archive decides
    /// (`../../extract/plan.rs`).
    Planned(Box<dyn PlansAtTurn>),
}

/// Settles a copy when its turn comes. A trait object, so the copy never names the module
/// that starts on it.
pub(crate) trait PlansAtTurn: Send {
    /// What to copy, and with which config. `None` when the operation is over with nothing to
    /// copy, its terminal event out.
    fn plan<'a>(
        self: Box<Self>,
        turn: Turn<'a>,
        config: VolumeCopyConfig,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Planned>, WriteOperationError>> + Send + 'a>>;
}

/// What a copy copies, settled.
pub(crate) struct Planned {
    pub(crate) sources: Vec<AppPathBuf>,
    pub(crate) config: VolumeCopyConfig,
}

/// What a copy has in hand when its turn comes.
pub(crate) struct Turn<'a> {
    pub(crate) events: &'a dyn OperationEventSink,
    pub(crate) operation_id: &'a OperationId,
    pub(crate) state: &'a Arc<WriteOperationState>,
    pub(crate) source_volume: &'a Arc<dyn Volume>,
    pub(crate) dest_volume: &'a Arc<dyn Volume>,
    pub(crate) dest_path: &'a AppPath,
}

impl SourcesAtTurn {
    /// The binding, for the native engine, which no archive reaches.
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn binding(self) -> Option<ExpectedSources> {
        match self {
            Self::AsAsked(expected) => expected,
            Self::Planned(_) => None,
        }
    }

    /// The sources to copy and the config to copy them with. `None` when the check ended the
    /// operation with nothing left to do, its terminal event out.
    pub(super) async fn settle(
        self,
        turn: Turn<'_>,
        sources: Vec<AppPathBuf>,
        config: VolumeCopyConfig,
    ) -> Result<Option<Planned>, WriteOperationError> {
        let expected = match self {
            Self::AsAsked(expected) => expected,
            Self::Planned(plans) => return plans.plan(turn, config).await,
        };
        let kept = retain_bound_sources_on(
            turn.source_volume.as_ref(),
            turn.events,
            turn.operation_id,
            WriteOperationType::Copy,
            turn.state,
            expected.as_ref(),
            sources,
        )
        .await;
        match kept {
            Ok(sources) => Ok(Some(Planned { sources, config })),
            // The check that ended it already sent its terminal event.
            Err(ended) => ended.outcome().map(|()| None),
        }
    }
}
