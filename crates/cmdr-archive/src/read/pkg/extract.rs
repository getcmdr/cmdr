//! The one-pass extract: the files that sit in the package on their own, each by a seek, then
//! each payload unpacked once, its files in the order they come.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::sync::Arc;

use super::super::error::ArchiveError;
use super::super::extract::{Delivery, SubtreeMember, SubtreeTx};
use super::super::reader::{discard, pump_chunks};
use super::super::source::ArchiveByteSource;
use super::cpio::Slice;
use super::xar::Stored;
use super::{Contents, Packed, PkgStore, Place, Unpacked, content};

/// The producer's share of the store.
pub(in crate::read) struct SubtreeJob {
    contents: Contents,
    on_their_own: BTreeMap<u64, (SubtreeMember, Stored)>,
    /// By payload, then by where they start in it.
    in_payloads: BTreeMap<usize, BTreeMap<u64, (SubtreeMember, Packed)>>,
}

impl PkgStore {
    /// What [`stream_subtree`] owns on its blocking thread. A wanted path with no handle (never
    /// a file this store holds) is left out.
    pub(in crate::read) fn subtree_job(&self, wanted: HashMap<String, SubtreeMember>) -> SubtreeJob {
        let mut job = SubtreeJob {
            contents: self.contents.clone(),
            on_their_own: BTreeMap::new(),
            in_payloads: BTreeMap::new(),
        };
        for (path, member) in wanted {
            match self.members.get(path.as_str()).map(|member| &member.0) {
                Some(Place::OnItsOwn { stored, order }) => {
                    job.on_their_own.insert(*order, (member, stored.clone()));
                }
                Some(Place::InPayload(packed)) => {
                    let files = job.in_payloads.entry(packed.payload).or_default();
                    files.insert(packed.at, (member, *packed));
                }
                Some(Place::Nothing) | None => {}
            }
        }
        job
    }
}

/// Streams every file of `job`. Stops as soon as the consumer leaves, and unpacks nothing past
/// the last file that's wanted.
pub(in crate::read) fn stream_subtree(source: &Arc<dyn ArchiveByteSource>, job: SubtreeJob, tx: &SubtreeTx) {
    if let Err(err) = stream(source, job, tx) {
        tx.send_err(err);
    }
}

/// Whether there's anybody left to go on for.
type IsGoing = Result<bool, ArchiveError>;

fn stream(source: &Arc<dyn ArchiveByteSource>, job: SubtreeJob, tx: &SubtreeTx) -> IsGoing {
    for (member, stored) in job.on_their_own.into_values() {
        let content = content(job.contents.heap, &stored, Arc::clone(source))?;
        if !tx.send_member(member) {
            return Ok(false);
        }
        pump_chunks(content, None, |chunk| tx.send_chunk(chunk), ArchiveError::from)?;
        let is_going = match tx.delivery() {
            Delivery::Gone => false,
            // The next one is a seek away.
            Delivery::Released => true,
            Delivery::Whole => tx.send_end(),
        };
        if !is_going {
            return Ok(false);
        }
    }
    for (payload, files) in job.in_payloads {
        let unpacked = job.contents.payloads[payload].open(job.contents.heap, Arc::clone(source))?;
        if !stream_payload(unpacked, files, tx)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn stream_payload(mut unpacked: Unpacked, files: BTreeMap<u64, (SubtreeMember, Packed)>, tx: &SubtreeTx) -> IsGoing {
    let mut at = 0;
    let mut files = files.into_values().peekable();
    while let Some((member, packed)) = files.next() {
        // What's in between is nobody's: dropped, pulsing per chunk.
        if !discard(unpacked.by_ref().take(packed.at - at), || !tx.pulse())? || !tx.send_member(member) {
            return Ok(false);
        }
        let mut file = Slice::new(&mut unpacked, packed.size, packed.pieces);
        pump_chunks(&mut file, None, |chunk| tx.send_chunk(chunk), ArchiveError::from)?;
        let is_going = match tx.delivery() {
            Delivery::Gone => false,
            Delivery::Released if files.peek().is_none() => true,
            // One packed stream can't seek: unpack the file's rest and drop it.
            Delivery::Released => discard(&mut file, || !tx.pulse())?,
            Delivery::Whole => tx.send_end(),
        };
        if !is_going {
            return Ok(false);
        }
        at = packed.at + packed.len_in_stream();
    }
    Ok(true)
}
