//! What a host hands every handler: plain values as fields, and (as later tools need
//! them) one seam trait per file in this folder, each reporting facts. Built once by
//! [`HostBuilder`], like the write engine's `EngineHost`.
//!
//! **Adding a seam** (append-only, so parallel work never edits the same line): one
//! field at the end of [`Host`]'s seam block, one builder method at the end of `impl
//! HostBuilder`, one `mod` line at the end of this file's module list, and the trait in
//! its own new file. A seam the host didn't supply answers a typed "unavailable",
//! ❌ never a panic.

use std::sync::{Arc, OnceLock};

use cmdr_collation::NameCollator;
use cmdr_fs::rt::Runtime;
use cmdr_operations::Operations;
use cmdr_operations::host::NameOrder;
use cmdr_search::translate::LocalDays;
use cmdr_sort::DirectorySortMode;

mod about;
mod content_gate;
mod disk_access;
mod granted_ground;
mod index_reads;
mod live_listing;
mod live_search;
mod log_reads;
mod operation_credit;
mod settled_ops;
mod space;
mod tags;
mod volume_facts;

pub use about::{About, AboutLookup};
pub use content_gate::{ContentGate, PlaceIdentity, WriteTargetRefusal, leave_out_hook};
pub use disk_access::{DiskAccess, DiskAccessFact};
pub use granted_ground::GrantedGround;
pub use index_reads::{IndexReads, IndexVolumeFact};
pub use live_listing::LiveListing;
pub use live_search::{LiveSearch, LiveSearchError};
pub use log_reads::OperationLogReads;
pub(crate) use operation_credit::Credited;
pub use operation_credit::OperationCredit;
pub use settled_ops::{SettledEnding, SettledOp, SettledOps, SkipList};
pub use space::Space;
pub use tags::{TagAction, TagChange, TagColor, TagSkip, TagSkipReason, Tags, TagsWritten};
pub use volume_facts::VolumeFactsSource;

/// The values and seams a host answers for the tools.
pub struct Host {
    engine: Option<Operations>,
    runtime: Runtime,
    max_result_tokens: usize,
    days: Arc<dyn LocalDays + Send + Sync>,
    name_order: Option<Arc<dyn NameOrder>>,
    directory_sort_mode: Option<Arc<dyn Fn() -> DirectorySortMode + Send + Sync>>,
    english: OnceLock<Arc<NameCollator>>,
    // ── Seams (append new ones at the end) ──
    volume_facts: Option<Arc<dyn VolumeFactsSource>>,
    disk_access: Option<Arc<dyn DiskAccess>>,
    log_reads: Option<Arc<dyn OperationLogReads>>,
    settled_ops: Option<Arc<dyn SettledOps>>,
    about: Option<Arc<dyn About>>,
    tags: Option<Arc<dyn Tags>>,
    live_search: Option<Arc<dyn LiveSearch>>,
    index_reads: Option<Arc<dyn IndexReads>>,
    live_listing: Option<Arc<dyn LiveListing>>,
    space: Option<Arc<dyn Space>>,
    content_gate: Option<Arc<dyn ContentGate>>,
    operation_credit: Option<Arc<dyn OperationCredit>>,
}

impl Host {
    /// A builder over the two values every host has: the runtime handlers spawn and wait
    /// on, and the most a tool result may cost the model, in estimated tokens.
    pub fn builder(runtime: Runtime, max_result_tokens: usize) -> HostBuilder {
        HostBuilder {
            host: Host {
                engine: None,
                runtime,
                max_result_tokens,
                days: Arc::new(UtcDays),
                name_order: None,
                directory_sort_mode: None,
                english: OnceLock::new(),
                volume_facts: None,
                disk_access: None,
                log_reads: None,
                settled_ops: None,
                about: None,
                tags: None,
                live_search: None,
                index_reads: None,
                live_listing: None,
                space: None,
                content_gate: None,
                operation_credit: None,
            },
        }
    }

    /// The write engine, or `None` before the host installed one, where a job tool
    /// answers what an engine with nothing running would.
    pub fn engine(&self) -> Option<&Operations> {
        self.engine.as_ref()
    }

    /// The runtime a handler spawns and waits on. ❌ Never an ambient spawn.
    pub fn runtime(&self) -> &Runtime {
        &self.runtime
    }

    /// The most one tool result may cost the model, in estimated tokens: what
    /// [`fit_to_result_budget`](crate::fit_to_result_budget) cuts a list to.
    pub fn max_result_tokens(&self) -> usize {
        self.max_result_tokens
    }

    /// The calendar every date a person or the model reads is spoken in (`format_date`), the
    /// user's own zone on the app's host and UTC on one that supplied none.
    pub fn days(&self) -> &(dyn LocalDays + Send + Sync) {
        self.days.as_ref()
    }

    /// The same calendar as a shared handle, for a value that outlives the borrow.
    pub fn days_arc(&self) -> Arc<dyn LocalDays + Send + Sync> {
        Arc::clone(&self.days)
    }

    /// The collator the panes sort names with, for the language the person reads now: what a
    /// listing orders a folder by, so "the third file" is the same file to an agent and to the
    /// person looking at the pane. Asked once per call, ❌ never per name (building one loads ICU
    /// data). A host that supplied none collates in English.
    pub fn name_collator(&self) -> Arc<NameCollator> {
        match &self.name_order {
            Some(order) => order.collator(),
            None => Arc::clone(self.english.get_or_init(|| Arc::new(NameCollator::new("en")))),
        }
    }

    /// Where the panes put folders (the user's "folders first" setting), read per call so a change
    /// applies at once. A host that supplied none places them like files, the setting's default;
    /// under `name` that's the same folders-first order.
    pub fn directory_sort_mode(&self) -> DirectorySortMode {
        self.directory_sort_mode
            .as_ref()
            .map_or_else(DirectorySortMode::default, |read| read())
    }

    /// Every volume the host knows right now, for [`resolve`](crate::place::resolve), or
    /// `None` when this host supplies no volume facts: nothing can be placed then.
    pub async fn volume_facts(&self) -> Option<crate::place::VolumeFacts> {
        match &self.volume_facts {
            Some(source) => Some(source.now().await),
            None => None,
        }
    }

    /// The Full Disk Access facts, or `None` when the host supplied none: the caller answers
    /// "unavailable" rather than touch a place it can't vouch for.
    pub fn disk_access(&self) -> Option<&Arc<dyn DiskAccess>> {
        self.disk_access.as_ref()
    }

    /// The operation log's journal, or `None` when this host didn't supply one.
    pub fn log_reads(&self) -> Option<&Arc<dyn OperationLogReads>> {
        self.log_reads.as_ref()
    }

    /// The record of settled operations and its change signal, or `None` when this host didn't
    /// supply one.
    pub fn settled_ops(&self) -> Option<&Arc<dyn SettledOps>> {
        self.settled_ops.as_ref()
    }

    /// The card lookup `about_item` reads, or `None` when this host didn't supply one.
    pub fn about(&self) -> Option<&Arc<dyn About>> {
        self.about.as_ref()
    }

    /// The tag writer `tag_items` calls, or `None` when this host has no Finder tags.
    pub fn tags(&self) -> Option<&Arc<dyn Tags>> {
        self.tags.as_ref()
    }

    /// The live search `search` runs, or `None` when this host didn't supply one.
    pub fn live_search(&self) -> Option<&Arc<dyn LiveSearch>> {
        self.live_search.as_ref()
    }

    /// The drive index's reads, or `None` when this host didn't supply one.
    pub fn index_reads(&self) -> Option<&Arc<dyn IndexReads>> {
        self.index_reads.as_ref()
    }

    /// The volumes a live read goes through, or `None` when this host didn't supply them.
    pub fn live_listing(&self) -> Option<&Arc<dyn LiveListing>> {
        self.live_listing.as_ref()
    }

    /// The space readings, or `None` when this host didn't supply any: a listing then names its
    /// volume with no capacity, never a zero.
    pub fn space(&self) -> Option<&Arc<dyn Space>> {
        self.space.as_ref()
    }

    /// The host's write-target rules, or `None` when this host supplied none: a write answers
    /// "unavailable" rather than land somewhere nobody vouched for.
    pub fn content_gate(&self) -> Option<&Arc<dyn ContentGate>> {
        self.content_gate.as_ref()
    }

    /// Where an agent's operations are credited to it, or `None` when this host keeps no such record: the
    /// operation runs all the same.
    pub(crate) fn operation_credit(&self) -> Option<&Arc<dyn OperationCredit>> {
        self.operation_credit.as_ref()
    }
}

/// The calendar of a host that supplied none: UTC. It has no "today" to give (nothing a tool
/// speaks reads it), only the zone `format_date` and `format_datetime` render in.
struct UtcDays;

impl LocalDays for UtcDays {
    fn today(&self) -> time::Date {
        time::Date::MIN
    }

    fn midnight(&self, date: time::Date) -> u64 {
        date.midnight().assume_utc().unix_timestamp().max(0) as u64
    }

    fn offset_at(&self, _at: u64) -> i64 {
        0
    }
}

/// Builds a [`Host`]: from [`Host::builder`].
pub struct HostBuilder {
    host: Host,
}

impl HostBuilder {
    /// The write engine the job tools steer. Operations started through it show in the
    /// window's queue like a person's, through the engine's own sink factory.
    pub fn engine(mut self, engine: Operations) -> Self {
        self.host.engine = Some(engine);
        self
    }

    /// The calendar dates are spoken in. A host that supplies none speaks UTC.
    pub fn days(mut self, days: Arc<dyn LocalDays + Send + Sync>) -> Self {
        self.host.days = days;
        self
    }

    /// The panes' name order (the write engine's `NameOrder`). A host that supplies none
    /// collates in English.
    pub fn name_order(mut self, name_order: Arc<dyn NameOrder>) -> Self {
        self.host.name_order = Some(name_order);
        self
    }

    /// How the host reads the panes' folder-placement setting, asked per call.
    pub fn directory_sort_mode(mut self, read: Arc<dyn Fn() -> DirectorySortMode + Send + Sync>) -> Self {
        self.host.directory_sort_mode = Some(read);
        self
    }

    /// The finished host.
    pub fn build(self) -> Host {
        self.host
    }

    // ── Seams (append new ones at the end) ──

    /// The volume facts the resolver reads ([`VolumeFactsSource`]).
    pub fn volume_facts(mut self, source: Arc<dyn VolumeFactsSource>) -> Self {
        self.host.volume_facts = Some(source);
        self
    }

    /// The Full Disk Access facts a read asks before and after it touches a place.
    pub fn disk_access(mut self, disk_access: Arc<dyn DiskAccess>) -> Self {
        self.host.disk_access = Some(disk_access);
        self
    }

    /// The journal the job tools read history from.
    pub fn log_reads(mut self, log_reads: Arc<dyn OperationLogReads>) -> Self {
        self.host.log_reads = Some(log_reads);
        self
    }

    /// The record of settled operations `operation_status` reads, and waits on.
    pub fn settled_ops(mut self, settled_ops: Arc<dyn SettledOps>) -> Self {
        self.host.settled_ops = Some(settled_ops);
        self
    }

    /// The card lookup `about_item` reads ([`About`]).
    pub fn about(mut self, about: Arc<dyn About>) -> Self {
        self.host.about = Some(about);
        self
    }

    /// The tag writer `tag_items` calls ([`Tags`]).
    pub fn tags(mut self, tags: Arc<dyn Tags>) -> Self {
        self.host.tags = Some(tags);
        self
    }

    /// The live search the `search` tool runs.
    pub fn live_search(mut self, live_search: Arc<dyn LiveSearch>) -> Self {
        self.host.live_search = Some(live_search);
        self
    }

    /// The drive index the listing reads.
    pub fn index_reads(mut self, index_reads: Arc<dyn IndexReads>) -> Self {
        self.host.index_reads = Some(index_reads);
        self
    }

    /// The volumes a live read goes through.
    pub fn live_listing(mut self, live_listing: Arc<dyn LiveListing>) -> Self {
        self.host.live_listing = Some(live_listing);
        self
    }

    /// The space readings a listing names its volume with.
    pub fn space(mut self, space: Arc<dyn Space>) -> Self {
        self.host.space = Some(space);
        self
    }

    /// The host's write-target rules ([`ContentGate`]).
    pub fn content_gate(mut self, content_gate: Arc<dyn ContentGate>) -> Self {
        self.host.content_gate = Some(content_gate);
        self
    }

    /// Where an agent's operations are credited to it ([`OperationCredit`]).
    pub fn operation_credit(mut self, operation_credit: Arc<dyn OperationCredit>) -> Self {
        self.host.operation_credit = Some(operation_credit);
        self
    }
}
