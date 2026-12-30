//! What `get_memory_diagnostics` answers with. How to read it: `../diagnostics.rs`.
//!
//! `cmdr-fs` can't carry `specta` derives for these (they'd be the only ones in
//! `process_memory`, and the crate has no reason to know about IPC), so they're mirrored
//! here the way `smb_diagnostics.rs` mirrors `smb2`'s types.
//!
//! Types and nothing else: test builds on the other OSes compile this file too, for the
//! `bindings.ts` export (`ipc_stand_ins_test.rs`), so it can't name anything only macOS has.

/// A snapshot of the whole process's memory, from every accountant at once.
#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MemoryDiagnostics {
    /// The honest total: what Activity Monitor's "Memory" column shows and what jetsam
    /// keys on. `0` if the kernel query failed.
    pub phys_footprint_bytes: u64,
    /// The high-water mark of `physFootprintBytes` over the process's life, when the
    /// kernel reports it.
    pub phys_footprint_peak_bytes: Option<u64>,
    /// Resident set size. Counts graphics and shared mappings that aren't real memory
    /// pressure, so prefer the footprint.
    pub resident_bytes: u64,
    /// The Rust heap, tagged by the global allocator that holds it (`allocator`). Read its
    /// numbers only in that allocator's terms.
    pub rust_heap: RustHeapDiagnostics,
    /// What the malloc zones BEYOND the Rust heap report as handed out: WebKit,
    /// Objective-C, and C-library allocations. Under mimalloc that's every registered
    /// zone; under the system allocator every zone but the default one, which is
    /// `rustHeap`'s. ❌ Never overlaps `rustHeap`.
    pub system_zones_in_use_bytes: u64,
    /// What those zones hold from the OS, in use or not.
    pub system_zones_reserved_bytes: u64,
    /// How many zones those two fields count.
    pub system_zone_count: u32,
    /// The biggest of those zones by in-use bytes.
    pub largest_system_zone: Option<SystemZone>,
    /// SQLite's process-wide page memory, which no allocator reading names: the slab
    /// is a leaked Rust allocation, so it's a fixed 64 MiB sitting INSIDE `rustHeap`.
    pub sqlite_page_cache: SqlitePageCache,
    /// The kernel's VM map folded by tag, biggest dirty total first. Empty if the walk
    /// failed or timed out.
    pub tags: Vec<MemoryTag>,
    /// Dirty bytes across every region the walk saw.
    pub total_dirty_bytes: u64,
    /// How many map entries the walk saw.
    pub total_region_count: u32,
    /// True when the walk stopped at its ceiling, so `tags` is a floor rather than a
    /// total. A runaway is exactly when a diagnostic must not quietly under-report.
    pub truncated: bool,
}

/// The biggest registered malloc zone.
#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SystemZone {
    /// The zone's own name, for example `DefaultMallocZone` or `WebKit Malloc`.
    pub name: String,
    /// Bytes it reports as handed out.
    pub in_use_bytes: u64,
}

/// SQLite's page memory: the one process-wide slab every store's cached database
/// pages come out of, plus the read-connection count that decides whether it can
/// stay a cap.
///
/// `usedBytes` pegged at `slabBytes` with `liveReadConnections` past the budget
/// it was sized for is the treadmill `cmdr_fs::sqlite_util` describes, not a
/// healthy cache.
#[derive(Debug, Clone, Copy, Default, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SqlitePageCache {
    /// The slab's size, or `0` if it failed to install (which the `sqlite` log
    /// target would have warned about at startup).
    pub slab_bytes: u64,
    /// Slab bytes currently holding database pages. The slab is handed to SQLite
    /// zeroed, so this is roughly the part of it that's dirty.
    pub used_bytes: u64,
    /// The high-water mark of `usedBytes`. At `slabBytes` it means the slab ran
    /// full at least once, even if it isn't now.
    pub peak_used_bytes: u64,
    /// Page-cache bytes SQLite took from the heap because the slab couldn't
    /// serve them. Expected to be `0`.
    pub overflow_bytes: u64,
    /// The high-water mark of `overflowBytes`.
    pub peak_overflow_bytes: u64,
    /// Read connections open across every thread. They're thread-local and live
    /// as long as their thread, so this tracks tokio's blocking pool; each one
    /// adds its `cache_size` to SQLite's global ceiling on retained pages.
    pub live_read_connections: u32,
}

/// The Rust heap, as its global allocator accounts for it. `allocator` says which one.
#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(tag = "allocator", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RustHeapDiagnostics {
    /// mimalloc: its own committed total, plus a census of its pages.
    Mimalloc {
        /// What mimalloc has committed from the OS: live data plus its slack.
        committed_bytes: u64,
        /// The high-water mark of `committedBytes`.
        peak_committed_bytes: u64,
        /// How much of the heap is live data, and how much is allocator slack. The one
        /// field that can tell "the program holds this" from "mimalloc holds this".
        census: RustHeapCensus,
    },
    /// The system allocator: the default malloc zone, which the Rust heap shares with
    /// Objective-C and C code. No page census exists for it: nothing in the zone tells a
    /// Rust block from theirs, so the live/slack split below spans every zone.
    System {
        /// Bytes in live blocks in the default zone: the Rust heap plus Objective-C and C.
        in_use_bytes: u64,
        /// What the default zone holds from the OS, in use or free. The zone keeps no
        /// high-water mark.
        reserved_bytes: u64,
        /// Dirty plus swapped bytes under every `MALLOC_*` VM tag, across every zone: what
        /// malloc costs resident. `0` when the VM walk failed.
        malloc_resident_bytes: u64,
        /// `mallocResidentBytes` minus every zone's live bytes, floored at zero: what malloc
        /// holds beyond live data, in every zone together.
        malloc_slack_bytes: u64,
    },
}

/// The mimalloc heap split into live data and allocator slack.
///
/// `liveBytes` is what the program holds; `residentBytes` is what the heap costs (its VM
/// tag's dirty plus swapped bytes). The gap, `slackBytes`, is memory mimalloc keeps that
/// no live allocation uses: free blocks inside pages (`blockSpaceBytes - liveBytes`) plus
/// retained memory outside any page's blocks (`residentBytes - blockSpaceBytes`). What the
/// census can't see, and why `liveBytes` leans high: `cmdr_fs::process_memory` §
/// `heap_census`.
#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RustHeapCensus {
    /// Bytes in allocated blocks across every mimalloc page.
    pub live_bytes: u64,
    /// Bytes of block space those pages have set up, live or free.
    pub block_space_bytes: u64,
    /// The heap's resident size: dirty plus swapped bytes under mimalloc's VM tag
    /// (`IOAccelerator`, tag 100). `0` when the VM walk failed.
    pub resident_bytes: u64,
    /// `residentBytes - liveBytes`, floored at zero: what the allocator holds beyond the
    /// program's data.
    pub slack_bytes: u64,
    /// How many pages the census visited.
    pub page_count: u64,
    /// The biggest live allocations of 1 MiB or more, biggest first. A repeated exact
    /// size is a fingerprint (the SQLite page slab is one 64 MiB block).
    pub largest_live_blocks: Vec<u64>,
    /// False when the census stopped at its page ceiling, so the totals are a floor.
    pub complete: bool,
}

/// One VM tag's share of the address space: the rows `vmmap -summary` prints.
#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MemoryTag {
    /// The raw `user_tag` from the map entry.
    pub tag: u32,
    /// Its `vmmap`-style name, or `tag-<n>` for one we don't carry a name for.
    pub name: String,
    /// Dirty pages in this process's mappings, and the column to read. Private memory is
    /// what the process pays for; a shared object's pages (`IOSurface`) count in every
    /// process that maps them and are paid by the one that owns them.
    pub dirty_bytes: u64,
    /// Dirty pages since compressed or swapped out.
    pub swapped_bytes: u64,
    /// Resident bytes, clean pages (mapped files, shared text) included.
    pub resident_bytes: u64,
    /// Address space reserved, most of which is typically untouched.
    pub virtual_bytes: u64,
    /// How many map entries carry this tag.
    pub region_count: u32,
    /// The tag's distinct region sizes, biggest dirty total first. The fingerprint
    /// field: see the module docs.
    pub sizes: Vec<MemoryRegionSize>,
}

/// One distinct region size under a tag.
#[derive(Debug, Clone, Copy, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MemoryRegionSize {
    /// The size every region in this group has, in bytes.
    pub region_bytes: u64,
    /// How many regions are exactly this size.
    pub count: u32,
    /// Dirty bytes across the group.
    pub dirty_bytes: u64,
}
