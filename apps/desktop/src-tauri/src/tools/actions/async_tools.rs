//! Async tool handlers: network and settings.

use crate::tools::from_app::from_app;
use serde_json::{Value, json};
use tauri::{AppHandle, Runtime};

use super::{ToolError, ToolResult, mcp_round_trip};
use crate::tools::agent_path::scoped::outside_grant;
use crate::tools::resources::granted::GrantedViews;
use crate::tools::{ToolCtx, refusal_tokens};

// ── Network tools ────────────────────────────────────────────────────

/// Execute `connect_to_server`: parse address, TCP check, persist, inject.
pub async fn execute_connect_to_server<R: Runtime>(app: &AppHandle<R>, params: &Value) -> ToolResult {
    let address = params
        .get("address")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::invalid_params("Missing 'address' parameter"))?;

    use crate::network::manual_servers::{Reachability, add_manual_server};
    match add_manual_server(address, &Default::default(), Reachability::Check, app).await {
        Ok(result) => Ok(json!(format!(
            "OK: Connected to {} (host ID: {})",
            result.host.name, result.host.id
        ))),
        Err(e) => Err(ToolError::internal(e.to_string())),
    }
}

/// Execute `remove_manual_server`: remove from storage and discovery state.
pub fn execute_remove_manual_server<R: Runtime>(app: &AppHandle<R>, params: &Value) -> ToolResult {
    let host_id = params
        .get("hostId")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::invalid_params("Missing 'hostId' parameter"))?;

    match crate::network::manual_servers::remove_manual_server(host_id, app) {
        Ok(()) => Ok(json!(format!("OK: Removed server {}", host_id))),
        Err(e) => Err(ToolError::internal(e)),
    }
}

/// Execute `upgrade_smb_to_direct`: upgrade an OS-mounted SMB volume to a direct
/// smb2 session through `network::smb_connect_directly::connect_directly_unless_switched_off`,
/// the code behind the "Connect directly" button, so agents get what users get: stored
/// Keychain credentials, and the same typed answer. ❗ Except over a switch: a share a person
/// keeps off the direct connection is refused, since only their click may override it. On `CredentialsNeeded`, agents
/// are out of luck for now: credential prompts are interactive, and a future tool
/// could take credentials inline through `connect_directly_with_credentials`. A
/// volume that's gone or isn't an SMB mount means the `volumeId` is wrong, so both
/// come back as invalid params.
pub async fn execute_upgrade_smb_to_direct<R: Runtime>(
    app: &AppHandle<R>,
    ctx: &ToolCtx,
    params: &Value,
) -> ToolResult {
    let volume_id = params
        .get("volumeId")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::invalid_params("Missing 'volumeId' parameter"))?;
    if let Some(scope) = ctx.scope()
        && !GrantedViews::open(app, ctx, scope).await?.lists_volume(volume_id, None)
    {
        return Err(outside_grant("/volumeId", volume_id));
    }

    use crate::network::smb_connect_directly::{
        DirectConnectionOff, UpgradeResult, connect_directly_unless_switched_off,
    };
    use crate::network::smb_connect_failure::CredentialsNeededReason;
    // The upgrade takes no `AppHandle`, which is what lets this generic executor
    // call it. What it can't do is kick mDNS (that needs a concrete handle), so
    // hostname-keyed Keychain creds need mDNS already running; the
    // `CredentialsNeeded` answer below says so.
    let switched_off = || {
        ToolError::refused(
            refusal_tokens::DIRECT_CONNECTION_OFF,
            format!(
                "Direct connections are switched off for {volume_id}, so it stays on its OS mount, which still \
                 works. Only a person can change that: 'Connect directly' in the share's menu in Cmdr."
            ),
        )
    };
    let answer = connect_directly_unless_switched_off(volume_id)
        .await
        .map_err(|DirectConnectionOff| switched_off())?;
    match answer {
        UpgradeResult::SwitchedOff => Err(switched_off()),
        UpgradeResult::Success => Ok(json!(format!("OK: Upgraded {} to direct smb2", volume_id))),
        UpgradeResult::CredentialsNeeded {
            server,
            share,
            display_name,
            reason,
            ..
        } => {
            let server_label = if display_name.is_empty() { server } else { display_name };
            let why = match reason {
                CredentialsNeededReason::NoCredential => {
                    "Cmdr's Keychain has no password for this share. (If mDNS isn't running, hostname-keyed creds \
                     also won't be found; trigger any network UI action first.)"
                }
                CredentialsNeededReason::CredentialRejected => "The server didn't accept the saved password.",
                CredentialsNeededReason::AccountNotPermitted => {
                    "The saved account signed in, but this share doesn't let it open; a different account is needed."
                }
            };
            Ok(json!(format!(
                "Needs credentials: share={} on {}. {} Agents can't prompt; the user has to enter credentials via \
                 the UI's 'Connect directly' button.",
                share, server_label, why
            )))
        }
        UpgradeResult::NetworkError { reason, display_name } => Err(ToolError::internal(format!(
            "Couldn't reach {} while upgrading {} ({:?}). The share is still usable over its OS mount.",
            display_name, volume_id, reason
        ))),
        UpgradeResult::VolumeGone => Err(ToolError::invalid_params(format!(
            "Volume {volume_id} isn't mounted anymore (unmounted or ejected), so there's nothing to upgrade. \
             See cmdr://state volumes for the current ids."
        ))),
        UpgradeResult::MountNotResponding => Err(ToolError::internal(format!(
            "Volume {volume_id}'s mount didn't answer a status read in time, so nothing was dialed. The server \
             behind it may be asleep or unreachable; try again later."
        ))),
        UpgradeResult::NotSmbMount => Err(ToolError::invalid_params(format!(
            "Volume {volume_id} isn't an SMB mount, so there's nothing to upgrade. Pick a volume whose kind is \
             smb and connectionState is os_mount in cmdr://state volumes."
        ))),
    }
}

// ── Settings ─────────────────────────────────────────────────────────

/// Execute set_setting command via round-trip to the frontend.
pub async fn execute_set_setting<R: Runtime>(app: &AppHandle<R>, params: &Value) -> ToolResult {
    let id = params
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::invalid_params("Missing 'id' parameter"))?;

    let value = params
        .get("value")
        .ok_or_else(|| ToolError::invalid_params("Missing 'value' parameter"))?;

    if let Some(refusal) = managed_write_refusal(id, value) {
        return Err(refusal);
    }

    mcp_round_trip(
        app,
        "mcp-set-setting",
        json!({"settingId": id, "value": value}),
        format!("OK: Set '{id}' to {value}"),
    )
    .await
}

/// The organization's policy refuses this write: checked here, before the round trip, so the
/// frontend's own refusal is the backstop rather than the gate. `data.refusal` is the contract.
pub(in crate::tools) fn managed_write_refusal(id: &str, value: &Value) -> Option<ToolError> {
    (from_app().policy_refuses_setting)(id, value).then(|| {
        ToolError::refused(
            refusal_tokens::MANAGED_BY_ORGANIZATION,
            format!(
                "'{id}' is managed by the organization's policy on this computer, so it can't be changed here, not even in Cmdr itself."
            ),
        )
    })
}

#[cfg(test)]
mod set_setting_tests {
    use super::*;
    use crate::managed_policy::testing::{DISABLE_CLOUD_AI, DISABLE_USAGE_STATS, forcing, override_for_test};

    /// A setting the organization manages never reaches the frontend: the client gets a typed
    /// reason it can relay, not a sentence to parse.
    #[test]
    fn a_managed_setting_is_refused_with_a_typed_reason() {
        let _policy = override_for_test(forcing(&[DISABLE_USAGE_STATS]));
        let err = managed_write_refusal("analytics.enabled", &json!(true)).expect("refused");
        assert_eq!(err.code, ToolError::invalid_params("").code);
        assert_eq!(err.data, Some(json!({ "refusal": "managedByOrganization" })));
    }

    #[test]
    fn only_the_disallowed_value_of_a_narrowed_setting_is_refused() {
        let _policy = override_for_test(forcing(&[DISABLE_CLOUD_AI]));
        assert!(managed_write_refusal("ai.provider", &json!("cloud")).is_some());
        assert!(managed_write_refusal("ai.provider", &json!("local")).is_none());
        assert!(managed_write_refusal("analytics.enabled", &json!(true)).is_none());
    }
}
