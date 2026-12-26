//! The security log in the activity view's words: which of its events are about AI or an outside client, and whom.

use crate::agent::activity::wire::{
    ActivityContentTool, ActivityMcpRejection, ActivityMcpSwitchedBy, ActivityProtectedContent, ActivitySource,
    SecurityActivity,
};
use crate::agent::from_app::SecurityLine;
use crate::security_log::{
    self, ContentTool, Heard, Initiator as SecurityInitiator, LogLine, McpRejection, ProtectedContent, SecurityEvent,
};

/// A stored line about AI or an outside client. `None` for any other, and for one that doesn't read.
pub(super) fn read_line(line: &str) -> Option<SecurityLine> {
    let parsed = serde_json::from_str::<LogLine>(line).ok()?;
    let (source, event) = security_activity(&parsed.event)?;
    let at_ms = crate::timestamps::parse_rfc3339(&parsed.at)?.as_millisecond();
    Some(SecurityLine { at_ms, source, event })
}

/// Calls `written` for each such event that reaches the file.
pub(super) fn on_line(written: fn()) {
    security_log::subscribe(std::sync::Arc::new(move |event, heard| {
        if heard == Heard::Recorded && security_activity(event).is_some() {
            written();
        }
    }));
}

/// The view's word for a security event, and who it was about; `None` for events that aren't about
/// AI or outside clients (updates, SMB, policy, state files).
fn security_activity(event: &SecurityEvent) -> Option<(ActivitySource, SecurityActivity)> {
    let outside = ActivitySource::OutsideClient { client_name: None };
    Some(match event {
        SecurityEvent::CloudAiConsentGiven => (ActivitySource::Person, SecurityActivity::CloudAiConsentGiven),
        SecurityEvent::CloudAiConsentWithdrawn => (ActivitySource::Person, SecurityActivity::CloudAiConsentWithdrawn),
        SecurityEvent::McpServerTurnedOn { by } => (
            ActivitySource::Person,
            SecurityActivity::McpServerTurnedOn { by: switched_by(*by) },
        ),
        SecurityEvent::McpServerTurnedOff { by } => (
            ActivitySource::Person,
            SecurityActivity::McpServerTurnedOff { by: switched_by(*by) },
        ),
        SecurityEvent::McpContentRead { tool } => (
            outside,
            SecurityActivity::McpContentRead {
                tool: content_tool(*tool),
            },
        ),
        SecurityEvent::McpRejectionsStarted { reason } => (
            outside,
            SecurityActivity::McpRejectionsStarted {
                reason: rejection(*reason),
            },
        ),
        SecurityEvent::McpRejectionsEnded { reason, count } => (
            outside,
            SecurityActivity::McpRejectionsEnded {
                reason: rejection(*reason),
                count: *count,
            },
        ),
        SecurityEvent::ContentRefusalsStarted { tool, reason } => (
            ActivitySource::Unattributed,
            SecurityActivity::ContentRefusalsStarted {
                tool: content_tool(*tool),
                reason: protected(*reason),
            },
        ),
        SecurityEvent::ContentRefusalsEnded { tool, reason, count } => (
            ActivitySource::Unattributed,
            SecurityActivity::ContentRefusalsEnded {
                tool: content_tool(*tool),
                reason: protected(*reason),
                count: *count,
            },
        ),
        SecurityEvent::ManagedPolicyApplied { .. }
        | SecurityEvent::UpdateInstalled { .. }
        | SecurityEvent::UpdateRefusedByPolicy { .. }
        | SecurityEvent::UpdateSignatureInvalid { .. }
        | SecurityEvent::SmbSignatureRejectionsStarted { .. }
        | SecurityEvent::SmbSignatureRejectionsEnded { .. }
        | SecurityEvent::SmbNegotiationRejectionsStarted { .. }
        | SecurityEvent::SmbNegotiationRejectionsEnded { .. }
        | SecurityEvent::RecordingTurnedOn { .. }
        | SecurityEvent::RecordingTurnedOff { .. }
        | SecurityEvent::StateFileRecovered { .. }
        | SecurityEvent::AgentGrantsSetAside { .. } => return None,
    })
}

fn switched_by(by: SecurityInitiator) -> ActivityMcpSwitchedBy {
    match by {
        SecurityInitiator::User => ActivityMcpSwitchedBy::Person,
        SecurityInitiator::Launch => ActivityMcpSwitchedBy::Launch,
    }
}

fn content_tool(tool: ContentTool) -> ActivityContentTool {
    match tool {
        ContentTool::InspectFile => ActivityContentTool::InspectFile,
        ContentTool::ImageFacts => ActivityContentTool::ImageFacts,
        ContentTool::SearchPhotos => ActivityContentTool::SearchPhotos,
        ContentTool::MultiRename => ActivityContentTool::MultiRename,
        ContentTool::CmdrLogs => ActivityContentTool::CmdrLogs,
        ContentTool::AboutItem => ActivityContentTool::AboutItem,
        ContentTool::FindCopies => ActivityContentTool::FindCopies,
        ContentTool::AboutVerdict => ActivityContentTool::AboutVerdict,
    }
}

fn rejection(reason: McpRejection) -> ActivityMcpRejection {
    match reason {
        McpRejection::MissingToken => ActivityMcpRejection::MissingToken,
        McpRejection::WrongToken => ActivityMcpRejection::WrongToken,
        McpRejection::NoTokenConfigured => ActivityMcpRejection::NoTokenConfigured,
        McpRejection::ForeignOrigin => ActivityMcpRejection::ForeignOrigin,
    }
}

fn protected(reason: ProtectedContent) -> ActivityProtectedContent {
    match reason {
        ProtectedContent::Credentials => ActivityProtectedContent::Credentials,
        ProtectedContent::BrowserData => ActivityProtectedContent::BrowserData,
        ProtectedContent::MessageStore => ActivityProtectedContent::MessageStore,
        ProtectedContent::CmdrData => ActivityProtectedContent::CmdrData,
        ProtectedContent::PrivateKey => ActivityProtectedContent::PrivateKey,
    }
}
