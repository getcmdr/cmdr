//! The `OperationLogReads` seam: the operation log's journal, read-only, on demand.

/// Opens the journal for a read. The host knows where its data lives; the tools only read.
pub trait OperationLogReads: Send + Sync {
    /// A fresh read-only connection to the journal, or `Ok(None)` when there's no journal yet
    /// (it never opened), which the tools answer as "no history". `Err` carries the reason a
    /// journal that exists couldn't be opened.
    ///
    /// Blocking: a handler calls it on the host runtime's blocking pool. The connection is the
    /// caller's for one read and closes when dropped, so a read never contends with the
    /// journal's one writer.
    fn open_read(&self) -> Result<Option<rusqlite::Connection>, String>;
}
