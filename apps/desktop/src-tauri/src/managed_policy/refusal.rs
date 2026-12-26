//! The one AI refusal type: every surface that says "your organization said no" to an AI request
//! carries a `ManagedAiRefusal`, so the frontend has one copy map and a new surface can't spell
//! the reason differently.

pub use cmdr_search::translate::ManagedAiRefusal;

/// Where an AI request goes, which is all the policy needs to judge it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiDestination {
    /// Cmdr's own `llama-server` on this Mac.
    LocalServer,
    /// Any other endpoint, loopback included: `localhost` can be a tunnel to anywhere, so only the
    /// Cmdr-managed server counts as on-device.
    Remote(url::Url),
}
