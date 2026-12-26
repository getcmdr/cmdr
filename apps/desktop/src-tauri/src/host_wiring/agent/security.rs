//! The security log in the activity view's words: which of its events are about AI or an outside client, and whom.

use crate::security_log::{
    self, ContentTool, Heard, Initiator as SecurityInitiator, LogLine, McpRejection, ProtectedContent, SecurityEvent,
};
use cmdr_agent::activity::wire::{
    ActivityContentTool, ActivityMcpRejection, ActivityMcpSwitchedBy, ActivityProtectedContent, ActivitySource,
    SecurityActivity,
};
use cmdr_agent::from_app::SecurityLine;

/// A stored line about AI or an outside client. `None` for any other, and for one that doesn't read.
pub(super) fn read_line(line: &str) -> Option<SecurityLine> {
    let parsed = serde_json::from_str::<LogLine>(line).ok()?;
    let (source, event) = security_activity(&parsed.event)?;
    let at_ms = cmdr_fs::timestamps::parse_rfc3339(&parsed.at)?.as_millisecond();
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

#[cfg(test)]
mod tests {
    use super::*;

    fn line(event: SecurityEvent) -> String {
        let line = LogLine {
            v: 3,
            at: "1970-01-01T00:00:04.000Z".to_string(),
            event,
        };
        serde_json::to_string(&line).expect("line")
    }

    #[test]
    fn a_line_about_ai_says_who_what_and_when() {
        let consent = read_line(&line(SecurityEvent::CloudAiConsentGiven)).expect("a line about AI");
        assert_eq!(consent.at_ms, 4_000);
        assert_eq!(consent.source, ActivitySource::Person);
        assert!(matches!(consent.event, SecurityActivity::CloudAiConsentGiven));

        let read = SecurityEvent::McpContentRead {
            tool: ContentTool::InspectFile,
        };
        let read = read_line(&line(read)).expect("a line about an outside client");
        assert_eq!(read.source, ActivitySource::OutsideClient { client_name: None });
        assert!(matches!(
            read.event,
            SecurityActivity::McpContentRead {
                tool: ActivityContentTool::InspectFile
            }
        ));
    }

    /// An update is no agent's activity, and a line nothing can read is skipped.
    #[test]
    fn any_other_line_is_left_out() {
        let update = SecurityEvent::UpdateInstalled {
            from_version: "1".to_string(),
            to_version: "2".to_string(),
        };
        assert!(read_line(&line(update)).is_none());
        assert!(read_line("not json").is_none());
    }
}
