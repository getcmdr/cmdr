//! The `AgentLlm` seam: the provider-agnostic boundary the entire chat runtime
//! and UI test against.
//!
//! [`AgentLlm::respond`] makes one cold, self-contained streaming call;
//! [`AgentLlm::refresh_cache`] keeps its cached prompt alive where the provider documents how. Provider types never cross this boundary — the genai coupling is sealed
//! inside [`genai_impl`], and the deterministic [`fake`] lets the whole runtime run
//! with zero network. The typed message-part model lives in [`types`]; its
//! non-negotiable shape (opaque provider state rides on the part that owns it) is
//! documented there and in `CLAUDE.md`.

pub mod cache_refresh;
pub mod fake;
pub mod genai_impl;
pub mod types;

#[cfg(test)]
mod leak_test;
#[cfg(test)]
mod live_smoke_test;

use futures_util::future::{BoxFuture, FutureExt};
use futures_util::stream::BoxStream;
use tokio_util::sync::CancellationToken;

pub use cache_refresh::{CacheRefresh, RefreshAsk};
pub use types::{AgentDelta, AgentLlmError, AgentMessage, AgentUsage, CallSettings, ReasoningEffort};

use crate::tools::ToolDeclaration;

/// The stream of increments a single [`AgentLlm::respond`] call produces. Always
/// `'static` (it owns its data), so it survives the borrow of the call arguments.
pub type AgentDeltaStream = BoxStream<'static, Result<AgentDelta, AgentLlmError>>;

/// A provider-agnostic streaming LLM the chat runtime drives.
///
/// [`respond`](Self::respond) makes a single cold call: `messages` is the fully-assembled
/// prompt (stable prefix + elided history + the envelope on the latest user turn —
/// context assembly is the runtime's job). The returned stream yields
/// [`AgentDelta`]s and, on `End`, the fully-assembled final [`AgentMessage`]
/// carrying any opaque provider state for persistence and replay.
///
/// `call` is how hard the model thinks on this call ([`ReasoningEffort`]) and the output ceiling
/// that thinking shares with the reply ([`CallSettings`]); whatever the level, the reasoning the provider hands back rides on the `End` message and replays on the
/// next call, which is what keeps a reasoning-on tool loop coherent.
///
/// Cancellation: fire `cancel` to drop the stream (the reqwest body closes, billing
/// stops — the genai impl reuses `crate::ai`'s stream-cancel model).
///
/// Written as a boxed-future return rather than `async fn` so the trait stays
/// object-safe (`Box<dyn AgentLlm>`) without pulling in `async-trait`.
pub trait AgentLlm: Send + Sync {
    fn respond<'a>(
        &'a self,
        system: &'a str,
        tools: &'a [ToolDeclaration],
        messages: &'a [AgentMessage],
        call: CallSettings,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<AgentDeltaStream, AgentLlmError>>;

    /// How the slot's prompt cache can be kept alive, or `None` when its provider documents no
    /// way to ([`cache_refresh`]), which means it never is.
    fn cache_refresh(&self) -> BoxFuture<'_, Option<CacheRefresh>> {
        std::future::ready(None).boxed()
    }

    /// Read the prompt of an earlier [`respond`](Self::respond) call back from the provider's
    /// cache, asking for no output, which restarts the cache's lifetime. Hand it that call's exact
    /// arguments: any other byte (or effort) is a cache miss, billed as a full write. Only for an
    /// `ask` that [`cache_refresh`](Self::cache_refresh) answered. Dropping the future drops the
    /// request.
    fn refresh_cache<'a>(
        &'a self,
        _system: &'a str,
        _tools: &'a [ToolDeclaration],
        _messages: &'a [AgentMessage],
        _call: CallSettings,
        _ask: RefreshAsk,
    ) -> BoxFuture<'a, Result<AgentUsage, AgentLlmError>> {
        std::future::ready(Err(AgentLlmError::Unavailable)).boxed()
    }
}
