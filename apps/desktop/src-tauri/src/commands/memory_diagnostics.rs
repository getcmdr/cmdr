//! The memory diagnostics command. The reading, and how to read it:
//! `system_memory/platform/diagnostics.rs`.

use crate::system_memory::platform::diagnostics::{self, MemoryDiagnostics};

/// Snapshot this process's memory: the footprint, the allocators' own accounting,
/// SQLite's page-cache slab, and the kernel's VM map folded by tag with a per-tag
/// region-size histogram.
///
/// `sizesPerTag` caps the histogram (0 asks for tag totals only); it's clamped to
/// 24. Runs off the IPC thread because the walk costs one syscall per
/// map entry — single-digit milliseconds for a few thousand regions, but not free.
///
/// Reading the result: `system_memory/platform/diagnostics.rs`. macOS only; the Mach queries
/// behind it don't exist elsewhere.
#[tauri::command]
#[specta::specta]
pub async fn get_memory_diagnostics(sizes_per_tag: u32) -> MemoryDiagnostics {
    diagnostics::get_memory_diagnostics(sizes_per_tag).await
}
