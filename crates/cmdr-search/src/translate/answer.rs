//! Why a model isn't asked: the policy's refusal. The app judges the request (`managed_policy/`).

use serde::{Deserialize, Serialize};

/// Why the policy refused an AI request. Produced only by the app's `ManagedPolicy::ai_destination`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ManagedAiRefusal {
    /// `DisableAI`: no AI at all, local included.
    AiOff,
    /// `DisableCloudAI`, or an empty `AllowedCloudAIHosts`: on-device only.
    CloudAiOff,
    /// The request's host isn't in `AllowedCloudAIHosts`.
    HostNotAllowed,
}
