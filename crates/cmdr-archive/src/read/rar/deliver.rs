//! Where the members a run decodes to go: one entry's reader, or a one-pass
//! extract that wants several. `read.rs` drives a run into a [`RunOut`], which also
//! says when nobody wants the rest.

use std::collections::BTreeMap;

use super::super::extract::{Delivery, SubtreeMember, SubtreeTx};

/// Where a run's decoded members go.
pub(super) trait RunOut {
    /// Announces the member at entry `index` and says whether its bytes are
    /// wanted: `Some(true)` to deliver them, `Some(false)` when the consumer
    /// left, `None` to discard them.
    fn begin(&mut self, index: usize) -> Option<bool>;
    /// One chunk of the member being delivered.
    fn chunk(&mut self, chunk: Vec<u8>) -> Sent;
    /// The delivered member is whole and its checksum passed; `false` when the
    /// consumer left. A single read's stream ends with the producer, so only
    /// the one-pass extract says anything here.
    fn end(&mut self) -> bool {
        true
    }
    /// One chunk decoded and dropped; `false` when the consumer left.
    /// Discarding sends no data, so no failed send would tell.
    fn dropped(&self) -> bool;
}

/// What [`RunOut::chunk`] did with a chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sent {
    Taken,
    /// The consumer let the member go (a one-pass extract moving past it): its
    /// rest is skipped, decoded only where the solid run needs it.
    Released,
    /// The consumer left.
    Gone,
}

/// Delivers one entry's bytes (the run's last) and discards the rest.
pub(super) struct Deliver<S, C> {
    pub(super) target: usize,
    pub(super) send: S,
    pub(super) closed: C,
}

impl<S: FnMut(Vec<u8>) -> bool, C: Fn() -> bool> RunOut for Deliver<S, C> {
    fn begin(&mut self, index: usize) -> Option<bool> {
        (index == self.target).then_some(true)
    }

    fn chunk(&mut self, chunk: Vec<u8>) -> Sent {
        if (self.send)(chunk) { Sent::Taken } else { Sent::Gone }
    }

    fn dropped(&self) -> bool {
        !(self.closed)()
    }
}

/// Delivers every wanted member of a run to a one-pass extract, each announced
/// with its tree member, pulsing per dropped chunk so the consumer can stop or
/// park mid-drain.
pub(super) struct ToSubtree<'t> {
    pub(super) tx: &'t SubtreeTx,
    pub(super) wanted: BTreeMap<usize, SubtreeMember>,
}

impl RunOut for ToSubtree<'_> {
    fn begin(&mut self, index: usize) -> Option<bool> {
        self.wanted.remove(&index).map(|member| self.tx.send_member(member))
    }

    fn chunk(&mut self, chunk: Vec<u8>) -> Sent {
        if self.tx.send_chunk(chunk) {
            return Sent::Taken;
        }
        match self.tx.delivery() {
            Delivery::Released => Sent::Released,
            Delivery::Whole | Delivery::Gone => Sent::Gone,
        }
    }

    fn end(&mut self) -> bool {
        self.tx.send_end()
    }

    fn dropped(&self) -> bool {
        self.tx.pulse()
    }
}
