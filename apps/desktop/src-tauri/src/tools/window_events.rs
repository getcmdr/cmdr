//! What the `dialog` tool tells a window: open this, raise it, close it. Each goes to one window through
//! `Event::emit_to`, and the frontend listens by the wire name, so a struct's kebab-cased name is a contract.
//! Registered in the app's `ipc.rs` (`collect_events!`).

use serde::{Deserialize, Serialize};
use tauri_specta::Event;

/// `open-settings`: open the settings window deep-linked to `section` (MCP
/// `dialog open settings --section …`). Emitted to the main window.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct OpenSettings {
    pub section: String,
}

/// `open-file-viewer`: open a viewer window. `path` present → open that file;
/// absent → open the file under the cursor (MCP `dialog open file-viewer`).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct OpenFileViewer {
    pub path: Option<String>,
}

/// `focus-file-viewer`: focus a viewer. `path` present → that file's viewer;
/// absent → the most recently opened viewer (MCP `dialog focus`).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct FocusFileViewer {
    pub path: Option<String>,
}

/// `focus-about`: ensure the (soft, main-window-overlay) about dialog is visible.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
pub struct FocusAbout;

/// `focus-confirmation`: focus the main window so an open confirmation overlay is
/// visible (MCP `dialog focus <confirmation>`).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
pub struct FocusConfirmation;

/// `close-file-viewer`: close one viewer. `path` present → that file's viewer;
/// absent matches the FE's optional-path close path (MCP `dialog close
/// file-viewer`).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct CloseFileViewer {
    pub path: Option<String>,
}

/// `close-all-file-viewers`: close every open viewer (MCP `dialog close
/// file-viewer` with no path).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
pub struct CloseAllFileViewers;

/// `close-about`: dismiss the about dialog overlay (MCP `dialog close about`).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
pub struct CloseAbout;

/// `close-confirmation`: cancel the open confirmation overlay (MCP `dialog close
/// <confirmation>`).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
pub struct CloseConfirmation;

/// `mcp-settings-close`: ask the settings window to close itself. Emitted via a
/// distinct static `emit_to("settings", …)` (NOT through the generic `mcp-*`
/// runtime relay), so it's cleanly typeable. The settings window's `+page.svelte`
/// listens and closes (MCP `dialog close settings`).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
pub struct McpSettingsClose;
