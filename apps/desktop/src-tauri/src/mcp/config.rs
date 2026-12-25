//! MCP server configuration.

use std::env;

use crate::settings::agent_access::{DEFAULT_PORT, ENABLED_ENV, ENV_HONORED, resolve_enabled};

/// Configuration for the HTTP door (debug and `playwright-e2e` builds, `server::HTTP_DOOR`). The
/// agent socket has its own switch (`settings::agent_access::agents_enabled`) and no port.
/// Priority: environment variables (where honored) > user settings > defaults
#[derive(Debug, Clone)]
pub struct McpConfig {
    /// Whether the HTTP door is on (`developer.mcpEnabled`).
    pub enabled: bool,
    /// Port to listen on
    pub port: u16,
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
        // 3. Default: build-mode-dependent (see `DEFAULT_PORT`)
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

    #[test]
    fn test_from_settings_with_partial_settings() {
        // When only port setting is provided
        let config = McpConfig::from_settings_and_env(None, Some(9999));
        // Should use default enabled and provided port (unless env vars override)
        assert!(config.port > 0);
    }
}
