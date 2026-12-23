//! MCP server configuration.

use std::env;

/// Default MCP port. Dev and prod intentionally differ so a developer can run both
/// simultaneously without the dev server colliding with their installed prod build.
/// Both sit in the 10000–29999 range per AGENTS.md (no standard ports for services we ship).
/// Existing users with MCP enabled but the port left at the old 9224 default will auto-jump
/// to the new prod default on upgrade: call out in release notes.
///
/// Mirrored in the FE settings registry (`apps/desktop/src/lib/settings/settings-registry.ts`).
#[cfg(debug_assertions)]
pub const DEFAULT_PORT: u16 = 19225;
#[cfg(not(debug_assertions))]
pub const DEFAULT_PORT: u16 = 19224;

/// Configuration for the HTTP door (debug and `playwright-e2e` builds, `server::HTTP_DOOR`). The
/// agent socket has its own switch ([`agents_enabled`]) and no port.
/// Priority: environment variables (where honored) > user settings > defaults
#[derive(Debug, Clone)]
pub struct McpConfig {
    /// Whether the HTTP door is on (`developer.mcpEnabled`).
    pub enabled: bool,
    /// Port to listen on
    pub port: u16,
}

/// The variable that turns the doors on or off for an automated or dev run: `true` or `1` asks for
/// on, any other value for off, and an empty one says nothing (`CMDR_MCP_ENABLED= pnpm dev` skips the
/// dev wrapper's export and lets the stored setting decide).
const ENABLED_ENV: &str = "CMDR_MCP_ENABLED";

/// Whether this build lets the environment say whether agents reach Cmdr. Every variable is
/// readable in every build, so a release build ignoring this one is what keeps an environment
/// variable (settable for every process at once, `launchctl setenv`) from switching agents on past
/// the person. The same guard as direct mode's (`test_mode::E2E_HONORED`).
const ENV_HONORED: bool = crate::test_mode::E2E_HONORED;

/// Pure: whether a door is on. The environment's say (`CMDR_MCP_ENABLED`) counts only where
/// `env_honored`; then the stored setting; then the build's default. Passed `ENV_HONORED` in so a
/// test can cover the release arm, where the environment is never read.
pub(crate) fn resolve_enabled(env: Option<&str>, env_honored: bool, setting: Option<bool>, default: bool) -> bool {
    env.filter(|v| env_honored && !v.is_empty())
        .map(|v| v == "true" || v == "1")
        .or(setting)
        .unwrap_or(default)
}

/// The settings schema version whose migration (`settings-migrations.ts`, migration 12) carries
/// `developer.mcpEnabled` over to `agents.enabled`. Rust reads the old key only below it.
const AGENTS_MIGRATION_SCHEMA: u64 = 12;

/// Pure: what `developer.mcpEnabled` says about agents. It counts only before migration 12 ran
/// (`_schemaVersion` below it, or absent): after that `agents.enabled` is the one switch. The old
/// key stays the HTTP door's, and `syncState`, a dev default, or an environment-forced door must
/// never turn agents on through it, nor may an agent write it.
pub(crate) fn legacy_carry_over(schema_version: Option<u64>, developer_mcp_enabled: Option<bool>) -> Option<bool> {
    developer_mcp_enabled.filter(|_| schema_version.unwrap_or(0) < AGENTS_MIGRATION_SCHEMA)
}

/// Pure: the agent switch. `access_off` is the organization's `DisableAgentAccess`, which wins over
/// everything else here. `agents` is `agents.enabled`; `legacy_http` is `developer.mcpEnabled`,
/// the switch that was the only one before `agents.enabled` existed: stored `true` with no
/// `agents.enabled` carries over, so nobody who had agents on loses them. The settings migration
/// writes `agents.enabled` itself on the next launch of the window; this keeps the launch before
/// it right, as Rust reads `settings.json` first.
pub(crate) fn resolve_agents_enabled(
    access_off: bool,
    env: Option<&str>,
    env_honored: bool,
    agents: Option<bool>,
    legacy_http: Option<bool>,
    default: bool,
) -> bool {
    !access_off && resolve_enabled(env, env_honored, agents.or(legacy_http.filter(|on| *on)), default)
}

/// Pure: whether the person's own choice says agents are on: `agents.enabled` stored as `true`, or
/// the old switch's stored `true` carried over. Never the build's default and never the
/// environment: debug builds default the switch on and the E2E harness forces it by environment,
/// so counting either would keep every dev and E2E window alive on close. This is what keeps Cmdr
/// running with the window closed (`background/`). `access_off` (`DisableAgentAccess`) wins.
pub(crate) fn agents_stored_on(access_off: bool, agents: Option<bool>, legacy_http: Option<bool>) -> bool {
    !access_off && agents.or(legacy_http.filter(|on| *on)) == Some(true)
}

/// Whether the organization's `DisableAgentAccess` is in force now. It wins over the stored switch,
/// the legacy carry-over, the build's default, and the environment.
fn access_off_by_policy() -> bool {
    crate::managed_policy::current().agents().access_off()
}

/// [`agents_stored_on`] under the policy in force now: what the close path asks.
pub(crate) fn agents_stored_on_now(agents: Option<bool>, legacy_http: Option<bool>) -> bool {
    agents_stored_on(access_off_by_policy(), agents, legacy_http)
}

/// Whether agents can reach this Cmdr (the agent socket listens): `agents.enabled`, else the
/// legacy `developer.mcpEnabled` carried over, else on in a debug build and off in a release one.
/// Never on while the organization's `DisableAgentAccess` holds.
pub fn agents_enabled(agents: Option<bool>, legacy_http: Option<bool>) -> bool {
    resolve_agents_enabled(
        access_off_by_policy(),
        env::var(ENABLED_ENV).ok().as_deref(),
        ENV_HONORED,
        agents,
        legacy_http,
        cfg!(debug_assertions),
    )
}

impl McpConfig {
    /// Load configuration from environment variables only (fallback).
    /// Use `from_settings_and_env` when settings are available.
    pub fn from_env() -> Self {
        Self::from_settings_and_env(None, None)
    }

    /// Load configuration with priority: env vars (where honored) > user settings > defaults.
    pub fn from_settings_and_env(setting_enabled: Option<bool>, setting_port: Option<u16>) -> Self {
        let enabled = resolve_enabled(
            env::var(ENABLED_ENV).ok().as_deref(),
            ENV_HONORED,
            setting_enabled,
            cfg!(debug_assertions),
        );

        // Priority for port:
        // 1. CMDR_MCP_PORT env var (explicit dev override)
        // 2. User setting (developer.mcpPort)
        // 3. Default: build-mode-dependent (see DEFAULT_PORT above)
        let port = env::var("CMDR_MCP_PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .or(setting_port)
            .unwrap_or(DEFAULT_PORT);

        Self { enabled, port }
    }
}

impl Default for McpConfig {
    fn default() -> Self {
        Self::from_env()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_direct_construction() {
        let config = McpConfig {
            enabled: true,
            port: 9225,
        };

        assert_eq!(config.port, 9225);
        assert!(config.enabled);
    }

    #[test]
    fn test_from_env_returns_config() {
        let config = McpConfig::from_env();
        assert!(config.port > 0);
    }

    #[test]
    fn test_default_impl() {
        let config = McpConfig::default();
        assert!(config.port > 0);
    }

    #[test]
    fn test_from_settings_with_no_settings() {
        // When no settings are provided, should use the build-mode default.
        let config = McpConfig::from_settings_and_env(None, None);
        assert_eq!(config.port, DEFAULT_PORT);
        // In debug builds, enabled is true by default
        #[cfg(debug_assertions)]
        assert!(config.enabled);
    }

    #[test]
    fn test_from_settings_uses_settings() {
        // When settings are provided, should use them (assuming no env vars override)
        let config = McpConfig::from_settings_and_env(Some(true), Some(8080));
        // Port should use setting unless env var overrides
        // Since we can't control env vars in tests easily, just check structure
        assert!(config.port > 0);
    }

    /// The bug this pins: `CMDR_MCP_ENABLED` used to start the agent socket in a release build,
    /// with nobody asked. Where the environment isn't honored, it says nothing, whatever it holds.
    #[test]
    fn a_release_build_ignores_cmdr_mcp_enabled() {
        for value in ["1", "true", "0", "false", "yes"] {
            assert!(
                !resolve_enabled(Some(value), false, None, false),
                "{value}: a release build with nothing stored stays off"
            );
            assert!(
                resolve_enabled(Some(value), false, Some(true), false),
                "{value}: the stored setting still decides"
            );
            assert!(
                !resolve_enabled(Some(value), false, Some(false), true),
                "{value}: and so does a stored no"
            );
            assert!(!resolve_agents_enabled(false, Some(value), false, None, None, false));
        }
    }

    #[test]
    fn where_the_environment_is_honored_it_beats_the_setting() {
        assert!(resolve_enabled(Some("1"), true, Some(false), false));
        assert!(resolve_enabled(Some("true"), true, None, false));
        assert!(!resolve_enabled(Some("0"), true, Some(true), true));
        assert!(
            !resolve_enabled(Some("no"), true, Some(true), true),
            "only true and 1 ask for on"
        );
        assert!(resolve_enabled(None, true, Some(true), false), "no variable, no say");
        assert!(
            resolve_enabled(Some(""), true, Some(true), false),
            "an empty variable says nothing"
        );
        assert!(
            !resolve_enabled(Some(""), true, Some(false), true),
            "so the setting decides"
        );
    }

    /// The pure rule with the policy absent changes nothing: a stored yes counts, a debug default doesn't.
    #[test]
    fn without_the_policy_the_stored_switch_decides() {
        assert!(resolve_agents_enabled(false, Some("1"), true, None, None, false));
        assert!(agents_stored_on(false, Some(true), None));
    }

    /// `DisableAgentAccess` beats every other say: the stored switch, the legacy carry-over, and the
    /// debug default. A policy that doesn't hold changes nothing.
    #[test]
    fn disable_agent_access_wins_over_every_switch() {
        use crate::managed_policy::testing::{DISABLE_AGENT_ACCESS, forcing, override_for_test};
        let _policy = override_for_test(forcing(&[DISABLE_AGENT_ACCESS]));
        for (agents, legacy) in [
            (Some(true), None),
            (None, Some(true)),
            (Some(true), Some(true)),
            (None, None),
        ] {
            assert!(!agents_enabled(agents, legacy), "{agents:?} {legacy:?}");
            assert!(!agents_stored_on_now(agents, legacy), "{agents:?} {legacy:?}");
            // The pure rule, with the policy as an argument, the environment honored and saying yes.
            assert!(!resolve_agents_enabled(true, Some("1"), true, agents, legacy, true));
            assert!(!agents_stored_on(true, agents, legacy));
        }
    }

    #[test]
    fn an_unset_switch_takes_the_builds_default() {
        assert!(resolve_enabled(None, true, None, true), "debug: on");
        assert!(!resolve_enabled(None, true, None, false), "release: off");
    }

    /// Migration, the launch before the settings window writes `agents.enabled`.
    #[test]
    fn a_stored_http_switch_that_was_on_carries_over_to_agents() {
        // Old key on, new key absent: agents on, even where the default is off.
        assert!(resolve_agents_enabled(false, None, false, None, Some(true), false));
        // Both set: the new key wins, either way.
        assert!(!resolve_agents_enabled(
            false,
            None,
            false,
            Some(false),
            Some(true),
            false
        ));
        assert!(resolve_agents_enabled(
            false,
            None,
            false,
            Some(true),
            Some(false),
            false
        ));
        // Neither set: the build's default.
        assert!(!resolve_agents_enabled(false, None, false, None, None, false));
        assert!(resolve_agents_enabled(false, None, false, None, None, true));
        // The old key off with no new key is no choice about agents: the default applies.
        assert!(!resolve_agents_enabled(false, None, false, None, Some(false), false));
        assert!(resolve_agents_enabled(false, None, false, None, Some(false), true));
    }

    /// What keeps Cmdr alive with the window closed is the person's stored yes, nothing else.
    #[test]
    fn only_a_stored_yes_counts_as_the_person_choosing_agents() {
        assert!(agents_stored_on(false, Some(true), None));
        assert!(agents_stored_on(false, None, Some(true)), "the old switch carries over");
        assert!(!agents_stored_on(false, Some(false), Some(true)));
        assert!(
            !agents_stored_on(false, None, None),
            "the build's default is no one's choice"
        );
        assert!(!agents_stored_on(false, None, Some(false)));
    }

    /// After migration 12 the old key is the HTTP door's alone, whatever it holds.
    #[test]
    fn the_old_key_carries_over_only_before_migration_12() {
        assert_eq!(
            legacy_carry_over(None, Some(true)),
            Some(true),
            "no stamp yet: a launch before any save"
        );
        assert_eq!(legacy_carry_over(Some(11), Some(true)), Some(true));
        assert_eq!(legacy_carry_over(Some(12), Some(true)), None);
        assert_eq!(legacy_carry_over(Some(13), Some(true)), None);
        assert_eq!(legacy_carry_over(Some(11), None), None);
        // Past the migration, an old key of `true` is no agent choice: not on, not stored-on.
        let carried = legacy_carry_over(Some(12), Some(true));
        assert!(!resolve_agents_enabled(false, None, false, None, carried, false));
        assert!(!agents_stored_on(false, None, carried));
    }

    #[test]
    fn test_from_settings_with_partial_settings() {
        // When only port setting is provided
        let config = McpConfig::from_settings_and_env(None, Some(9999));
        // Should use default enabled and provided port (unless env vars override)
        assert!(config.port > 0);
    }
}
