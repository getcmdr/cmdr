//! Reading RAR entries: what a read can serve ([`plan`]), the reader
//! ([`serve`]: stored data, or compressed data through `decode.rs`, decrypted
//! through `crypto.rs` on the way), and the one-pass subtree producer
//! ([`stream_subtree`]).
//!
//! A read serves stored or compressed data, encrypted or not, solid groups
//! included (a solid member decodes from its group's start, the members before
//! it discarded through the same decoder), and across a multi-volume set's
//! parts (`volumes::Parts`, each part opened by name as a segment needs it: a
//! part gone since the listing is `MissingVolume`). Everything else is refused
//! typed before a byte moves: a file split into a part the set never reaches
//! and an entry of unknown size are `Unsupported`, and so is a solid member
//! whose group holds one before it; so are a cipher we can't
//! decrypt, an encrypted entry with nothing to check its password against,
//! and the algorithms `decode.rs` refuses by name, and the caps are
//! `TooLarge`. An encrypted entry with no password is `Encrypted`. A hard link
//! with no earlier regular file to point at, a solid member with no group to
//! continue, and an entry whose sizes disagree are `Corrupt`.

use std::collections::{BTreeMap, HashMap};

use zeroize::Zeroizing;

use super::super::error::ArchiveError;
use super::super::extract::{Delivery, SubtreeMember, SubtreeTx};
use super::super::format::rar_unknown_size_limit;
use super::super::reader::{CHUNK_SIZE, ChunkTx};
use super::checksum::Verifier;
use super::crypto::{self, BLOCK, CipherKey, KeyRing};
use super::decode::{self, Codec, Unpacker};
use super::entry::{Encryption, Entry, Kind, Method};
use super::packed::Packed;
use super::v5::ENCRYPTION_TWEAKED;
use super::vint::corrupt;
use super::volumes::Parts;

/// What reading one entry streams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Plan {
    /// A link, which has no bytes: the index refuses to open one before this.
    Nothing,
    /// The data of the LAST entry in `run` (the entry itself, or a hard link's
    /// target). `run` is what one decoder unpacks to get there, in archive
    /// order: that entry alone, or its solid group's members from the group's
    /// start through it. Stored when `codec` is `None` (always a run of one).
    Data { run: Vec<usize>, codec: Option<Codec> },
}

/// What reading the entry at `index` would stream, or the typed reason it
/// can't. `has_password` says whether a password came with the read: an
/// encrypted entry without one is `Encrypted` (the prompt), but only for a
/// cipher this reader can decrypt.
pub(super) fn plan(entries: &[Entry], index: usize, has_password: bool) -> Result<Plan, ArchiveError> {
    let entry = entry_at(entries, index)?;
    match entry.kind {
        Kind::Symlink => Ok(Plan::Nothing),
        Kind::Dir => Err(ArchiveError::IsADirectory(entry.name.clone())),
        Kind::HardLink(None) => Err(corrupt("a hard link whose target isn't an earlier regular file")),
        // The walk resolved it to an earlier regular file, so this can't chain.
        Kind::HardLink(Some(target)) => data_plan(entries, target, has_password),
        Kind::File => data_plan(entries, index, has_password),
    }
}

fn entry_at(entries: &[Entry], index: usize) -> Result<&Entry, ArchiveError> {
    entries.get(index).ok_or_else(|| corrupt("an entry index out of range"))
}

/// What reading the target of the RAR 4 link at `index` streams: its own stored data.
pub(super) fn link_plan(entries: &[Entry], index: usize, has_password: bool) -> Result<Plan, ArchiveError> {
    let entry = entry_at(entries, index)?;
    if entry.method != Method::Stored {
        return Err(ArchiveError::Unsupported("a compressed RAR link".to_string()));
    }
    servable_size(entry, true, has_password)?;
    stored_fits(entry)?;
    let run = vec![index];
    Ok(Plan::Data { run, codec: None })
}

fn data_plan(entries: &[Entry], index: usize, has_password: bool) -> Result<Plan, ArchiveError> {
    let entry = entry_at(entries, index)?;
    let start = entry
        .group_start
        .ok_or_else(|| corrupt("a solid member with no earlier member to continue"))?;
    // Every regular file from the group's start through this one is a member
    // (the walk opens a new group at each file without the solid bit).
    let run: Vec<usize> = (start..=index)
        .filter(|at| entries.get(*at).is_some_and(|e| e.kind == Kind::File))
        .collect();
    let mut members = Vec::with_capacity(run.len());
    let mut total = Some(0u64);
    for &at in &run {
        let member = &entries[at];
        let size = servable_size(member, at == index, has_password)?;
        total = match (total, size) {
            (Some(total), Some(size)) => Some(
                total
                    .checked_add(size)
                    .ok_or_else(|| corrupt("a solid group whose sizes overflow"))?,
            ),
            _ => None,
        };
        members.push(member.method);
    }
    // An entry of unknown size reads only alone: its stream runs to its
    // last-block flag, so a run through it would lose the next member's start.
    if total.is_none() && run.len() > 1 {
        return Err(ArchiveError::Unsupported(
            "a RAR solid member of unknown size".to_string(),
        ));
    }
    // Unknown, the window serves whatever the stream holds: the dictionary.
    let codec = decode::codec_for_run(&members, total.unwrap_or(u64::MAX))?;
    // A stored entry's packed bytes ARE the file (plus, encrypted, the padding
    // to a whole AES block), so a size that disagrees is a lie in the header;
    // refusing it keeps a read from delivering more (or less) than the listing
    // promised. Of unknown size, plain stored data is its packed bytes;
    // encrypted, the padding past the file can't be told apart.
    if codec.is_none() {
        stored_fits(entry)?;
    }
    Ok(Plan::Data { run, codec })
}

/// Refuses a stored entry whose packed bytes can't be the file its size promises.
fn stored_fits(entry: &Entry) -> Result<(), ArchiveError> {
    let fits = match (entry.size, &entry.encryption) {
        (Some(size), None) => entry.packed_size == size,
        (Some(size), Some(_)) => entry.packed_size >= size && entry.packed_size - size < BLOCK as u64,
        (None, None) => true,
        (None, Some(_)) => {
            return Err(ArchiveError::Unsupported(
                "an encrypted stored RAR entry of unknown size".to_string(),
            ));
        }
    };
    if fits {
        Ok(())
    } else {
        Err(corrupt("a stored entry whose packed and unpacked sizes differ"))
    }
}

/// The unpacked size of a run member (`None` for the entry being read when its
/// header says the size is unknown), or why a decode can't pass through it
/// (`target` says whether it's the entry being read).
fn servable_size(entry: &Entry, target: bool, has_password: bool) -> Result<Option<u64>, ArchiveError> {
    let what = |what: &str| {
        ArchiveError::Unsupported(if target {
            format!("a RAR entry {what}")
        } else {
            format!("a RAR solid group holding an entry {what}")
        })
    };
    if entry.split_after {
        return Err(what("continuing in a part the set never reaches"));
    }
    if let Some(encryption) = &entry.encryption {
        match encryption {
            Encryption::Rar5(record) if record.version != 0 => {
                return Err(what("in a cipher this reader doesn't know"));
            }
            Encryption::Rar5(record) => crypto::check_rar5_cost(record.kdf_count)?,
            // RAR 2.0 and older wrote their own ciphers, which this reader
            // can't decrypt: never a prompt for a password it couldn't use.
            Encryption::Rar4 { unp_ver, .. } if *unp_ver < 29 => return Err(what("in RAR 2.0's cipher")),
            Encryption::Rar4 { salt: None, .. } => return Err(what("encrypted without a salt")),
            Encryption::Rar4 { .. } => {}
        }
        // AES decrypts any key to bytes, so with neither a checksum nor a
        // password check nothing could tell a wrong password's noise from the
        // file (stored data would land as it). Unencrypted, a missing checksum
        // risks only damage, which RAR always could; here it's every typo.
        if target && entry.size != Some(0) && !entry.checksums.any() && !has_password_check(encryption) {
            return Err(what("encrypted with nothing to check the password against"));
        }
        // AES-CBC data is whole blocks; anything else isn't AES output.
        if !entry.packed_size.is_multiple_of(BLOCK as u64) {
            return Err(corrupt("encrypted data that isn't whole AES blocks"));
        }
        if !has_password {
            return Err(ArchiveError::Encrypted);
        }
    }
    // An unknown size reads as the target (declared unknown, run to its end);
    // a decode can't pass THROUGH one, since the next member's start would be
    // unknown.
    match entry.size {
        Some(size) => Ok(Some(size)),
        None if target => Ok(None),
        None => Err(what("of unknown size")),
    }
}

/// Whether the header stores a value that proves the password before a byte
/// decrypts: RAR 5's check value (RAR 4 never stores one).
fn has_password_check(encryption: &Encryption) -> bool {
    matches!(encryption, Encryption::Rar5(record) if record.check.is_some())
}

/// How one encrypted member decrypts, derived before its run starts.
#[derive(Clone)]
pub(super) struct Crypt {
    key: CipherKey,
    /// RAR 5's hash key, when the header stored tweaked checksums.
    tweak: Option<Zeroizing<[u8; 32]>>,
    /// A password check already proved the password; without one, a member
    /// that fails to decode or verify had the wrong one.
    proven: bool,
}

/// The decryption for each member of `run` (`None` for an unencrypted one),
/// derived through `ring`: `WrongPassword` when a member's password check says
/// so, before anything streams. `ring` is `None` when no password came, which
/// `plan` already refused for an encrypted member.
pub(super) fn crypts_for(
    entries: &[Entry],
    run: &[usize],
    mut ring: Option<&mut KeyRing<'_>>,
) -> Result<Vec<Option<Crypt>>, ArchiveError> {
    run.iter()
        .map(|&at| {
            let entry = entry_at(entries, at)?;
            let Some(encryption) = &entry.encryption else {
                return Ok(None);
            };
            let ring = ring.as_deref_mut().ok_or(ArchiveError::Encrypted)?;
            match encryption {
                Encryption::Rar5(record) => {
                    let keys = ring.rar5(&record.salt, record.kdf_count)?;
                    let verdict = record.check.and_then(|check| crypto::rar5_check_verdict(&check, keys));
                    if verdict == Some(false) {
                        return Err(ArchiveError::WrongPassword);
                    }
                    Ok(Some(Crypt {
                        key: CipherKey::rar5(keys, record.iv),
                        tweak: (record.flags & ENCRYPTION_TWEAKED != 0).then(|| keys.hash_key.clone()),
                        proven: verdict == Some(true),
                    }))
                }
                Encryption::Rar4 { salt: Some(salt), .. } => Ok(Some(Crypt {
                    key: CipherKey::rar4(ring.rar4(salt)?),
                    tweak: None,
                    proven: false,
                })),
                Encryption::Rar4 { salt: None, .. } => Err(ArchiveError::Unsupported(
                    "a RAR entry encrypted without a salt".to_string(),
                )),
            }
        })
        .collect()
}

/// A decode or checksum failure on a member whose password nothing proved is
/// the password's fault: a wrong key feeds the decoder noise, which usually
/// fails long before the checksum would.
fn blame_the_password(err: ArchiveError, codec: Option<Codec>, crypts: &[Option<Crypt>]) -> ArchiveError {
    let unproven = crypts.iter().flatten().any(|crypt| !crypt.proven);
    match err {
        ArchiveError::Corrupt(_) if unproven => ArchiveError::WrongPassword,
        // A RAR 4 member's first bytes size its PPMd model, so one in eight wrong
        // keys asks for more than the limit, and no RAR writer does.
        ArchiveError::TooLarge(_) if unproven && codec == Some(Codec::Rar3) => ArchiveError::WrongPassword,
        other => other,
    }
}

/// Streams what `plan` says through `tx` in ≤ [`CHUNK_SIZE`] chunks, checksum
/// verified, decrypting with `password` (the key derivation stops if the
/// consumer leaves). `Ok(false)` when the consumer left.
pub(super) fn serve(
    parts: &Parts<'_>,
    entries: &[Entry],
    plan: &Plan,
    password: Option<&str>,
    tx: &ChunkTx,
) -> Result<bool, ArchiveError> {
    let Plan::Data { run, codec } = plan else {
        return Ok(true);
    };
    let target = *run.last().ok_or_else(|| corrupt("a decode of no members"))?;
    let closed = || tx.is_closed();
    let mut ring = password.map(|password| KeyRing::new(password, &closed));
    let crypts = crypts_for(entries, run, ring.as_mut())?;
    let mut out = Deliver {
        target,
        send: |chunk| tx.send(chunk),
        closed: || tx.is_closed(),
    };
    serve_run(parts, entries, run, *codec, &crypts, &closed, &mut out)
}

/// Where a run's decoded members go.
trait RunOut {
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
enum Sent {
    Taken,
    /// The consumer let the member go (a one-pass extract moving past it): its
    /// rest is skipped, decoded only where the solid run needs it.
    Released,
    /// The consumer left.
    Gone,
}

/// Delivers one entry's bytes (the run's last) and discards the rest.
struct Deliver<S, C> {
    target: usize,
    send: S,
    closed: C,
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
struct ToSubtree<'t> {
    tx: &'t SubtreeTx,
    wanted: HashMap<usize, SubtreeMember>,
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

/// An entry's checksum, checked BEFORE its last chunk goes out, so a corrupted
/// entry that fits one chunk delivers nothing, and a longer one never delivers
/// its end.
///
/// An entry of unknown size can't be checked before its end shows, so its
/// verdict comes after its last chunk ([`Self::end`]); a failure still fails
/// the read, and the copy drops what it wrote.
struct Checked {
    verifier: Option<Verifier>,
    /// The bytes still to come, `None` when the size is unknown.
    left: Option<u64>,
}

impl Checked {
    fn new(entry: &Entry, size: Option<u64>, crypt: Option<&Crypt>) -> Self {
        let tweak = crypt.and_then(|crypt| crypt.tweak.clone());
        Self {
            verifier: Some(Verifier::new(entry.checksums).tweaked(tweak)),
            left: size,
        }
    }

    /// Takes `chunk` into the checksum; the verdict once the entry is complete.
    fn pass(&mut self, chunk: &[u8]) -> Result<(), ArchiveError> {
        if let Some(left) = self.left.as_mut() {
            *left = left
                .checked_sub(chunk.len() as u64)
                .ok_or_else(|| corrupt("more data than the entry's size"))?;
        }
        if let Some(verifier) = self.verifier.as_mut() {
            verifier.update(chunk);
        }
        if self.left == Some(0) {
            self.verifier.take().map_or(Ok(()), Verifier::finish)?;
        }
        Ok(())
    }

    /// The verdict at the entry's end, for one with no bytes at all or one of
    /// unknown size (a no-op once [`Self::pass`] gave it).
    fn end(mut self) -> Result<(), ArchiveError> {
        self.verifier.take().map_or(Ok(()), Verifier::finish)
    }
}

/// Decodes `run` (entry indices in archive order, see [`Plan::Data`]) with one
/// decoder, each member decrypted per `crypts` (one per member), handing each
/// member to `out`: the ones it wants delivered checksum verified, the rest
/// decoded and dropped (they advance the solid dictionary), asking `out` per
/// dropped chunk whether anyone is still listening, and `gone` before each call
/// into the decoder, since data can unpack to nothing for as long as it likes.
/// `Ok(false)` when the consumer left.
fn serve_run(
    parts: &Parts<'_>,
    entries: &[Entry],
    run: &[usize],
    codec: Option<Codec>,
    crypts: &[Option<Crypt>],
    gone: &dyn Fn() -> bool,
    out: &mut dyn RunOut,
) -> Result<bool, ArchiveError> {
    unpack_run(parts, entries, run, codec, crypts, gone, out).map_err(|err| blame_the_password(err, codec, crypts))
}

fn unpack_run(
    parts: &Parts<'_>,
    entries: &[Entry],
    run: &[usize],
    codec: Option<Codec>,
    crypts: &[Option<Crypt>],
    gone: &dyn Fn() -> bool,
    out: &mut dyn RunOut,
) -> Result<bool, ArchiveError> {
    let members = run
        .iter()
        .map(|at| entry_at(entries, *at))
        .collect::<Result<Vec<&Entry>, ArchiveError>>()?;
    if crypts.len() != members.len() {
        return Err(corrupt("a run whose decryption doesn't match its members"));
    }
    let mut packed: Vec<Packed<'_>> = members
        .iter()
        .zip(crypts)
        .map(|(entry, crypt)| Packed::new(parts, entry, crypt.as_ref().map(|crypt| crypt.key.decryptor())))
        .collect();
    let Some(codec) = codec else {
        // Stored data is a run of one, and nothing to discard. Of unknown size
        // (`plan` let only unencrypted data through), it's its packed bytes.
        let (Some(&index), [entry], [packed], [crypt]) = (run.first(), &members[..], &mut packed[..], crypts) else {
            return Err(corrupt("a stored entry in a solid group"));
        };
        let size = entry.size.unwrap_or(entry.packed_size);
        return match out.begin(index) {
            None => Ok(true),
            Some(false) => Ok(false),
            Some(true) => Ok(
                match copy_stored(packed, size, Checked::new(entry, Some(size), crypt.as_ref()), out)? {
                    Sent::Taken => out.end(),
                    // Let go of: reading stops here, and the next run seeks.
                    Sent::Released => true,
                    Sent::Gone => false,
                },
            ),
        };
    };
    // Encrypted members are padded to whole AES blocks, which a decoder
    // reading the run as one stream must not see.
    let padded: Vec<bool> = crypts.iter().map(Option::is_some).collect();
    let mut read = |member: usize, buf: &mut [u8]| match packed.get_mut(member) {
        Some(packed) => packed.read(buf),
        None => Ok(0),
    };
    if let ([index], [entry], [crypt], [padded]) = (run, &members[..], crypts, &padded[..])
        && entry.size.is_none()
    {
        // `plan` let an unknown size through only as a run of one.
        let ceiling = rar_unknown_size_limit(entry.packed_size);
        let mut unpacker = Unpacker::of_unknown_size(codec, ceiling, *padded, &mut read)?.stopping_once(gone);
        return match out.begin(*index) {
            None => Ok(true),
            Some(false) => Ok(false),
            Some(true) => {
                // One chunk held back, so the checksum's verdict still comes
                // before the entry's end goes out, although only the stream's
                // end says which chunk that is.
                // Only a single read gets here (a one-pass extract refuses an
                // unknown size), so a chunk is taken or the consumer left.
                let mut checked = Checked::new(entry, None, crypt.as_ref());
                let mut held: Option<Vec<u8>> = None;
                let going = unpacker.next_member(&mut |chunk| {
                    checked.pass(&chunk)?;
                    Ok(held.replace(chunk).is_none_or(|ready| out.chunk(ready) == Sent::Taken))
                })?;
                checked.end()?;
                Ok(going && held.is_none_or(|last| out.chunk(last) == Sent::Taken) && out.end())
            }
        };
    }
    let sizes = members
        .iter()
        .map(|entry| entry.size.ok_or_else(|| corrupt("a solid member of unknown size")))
        .collect::<Result<Vec<u64>, ArchiveError>>()?;
    let mut unpacker = Unpacker::new(codec, sizes.clone(), &padded, &mut read)?.stopping_once(gone);
    for (position, (((&index, entry), &size), crypt)) in run.iter().zip(&members).zip(&sizes).zip(crypts).enumerate() {
        // The run reaches through its last wanted member, so nothing after the
        // last one is.
        let last = position + 1 == run.len();
        let going = match out.begin(index) {
            Some(false) => return Ok(false),
            Some(true) => {
                let mut checked = Checked::new(entry, Some(size), crypt.as_ref());
                let mut sent = Sent::Taken;
                let going = unpacker.next_member(&mut |chunk| {
                    if sent != Sent::Taken {
                        // Let go of mid-member: its rest still feeds the
                        // dictionary the next wanted member decodes from.
                        return Ok(out.dropped());
                    }
                    checked.pass(&chunk)?;
                    sent = out.chunk(chunk);
                    Ok(match sent {
                        Sent::Taken => true,
                        Sent::Released => !last && out.dropped(),
                        Sent::Gone => false,
                    })
                })?;
                match sent {
                    Sent::Taken => {
                        if size == 0 {
                            checked.end()?;
                        }
                        going && out.end()
                    }
                    // Nothing after it in the run is wanted: the run ends here
                    // (outside a solid group, the next run seeks).
                    Sent::Released if last => return Ok(true),
                    Sent::Released => going,
                    Sent::Gone => false,
                }
            }
            None => unpacker.next_member(&mut |_| Ok(out.dropped()))?,
        };
        if !going {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Streams `size` bytes of stored data in ≤ [`CHUNK_SIZE`] chunks (encrypted
/// data's padding past them is never read), stopping at the first chunk `out`
/// didn't take.
fn copy_stored(
    packed: &mut Packed<'_>,
    size: u64,
    mut checked: Checked,
    out: &mut dyn RunOut,
) -> Result<Sent, ArchiveError> {
    if size == 0 {
        checked.end()?;
        return Ok(Sent::Taken);
    }
    let mut left = size;
    while left > 0 {
        let mut chunk = vec![0u8; left.min(CHUNK_SIZE as u64) as usize];
        let mut filled = 0;
        while filled < chunk.len() {
            match packed.read(&mut chunk[filled..])? {
                0 => return Err(corrupt("stored data shorter than its size")),
                n => filled += n,
            }
        }
        left -= chunk.len() as u64;
        checked.pass(&chunk)?;
        match out.chunk(chunk) {
            Sent::Taken => {}
            other => return Ok(other),
        }
    }
    Ok(Sent::Taken)
}

/// One-pass subtree extract: every member in `wanted` (each paired with the
/// entry index the tree kept for its path), in archive order, decrypted with
/// `password`.
///
/// Every member is planned, and every key derived and checked, BEFORE the first
/// one is sent, so a subtree holding one entry this reader can't serve (or one
/// a password check refuses) fails typed without writing anything, and no
/// wanted member is ever skipped. Each solid group decodes ONCE, from its start
/// through its last wanted member, delivering the wanted members and dropping
/// the rest; an entry outside a solid group is a seek and a read (plus a decode
/// of its own data), and unwanted ones cost nothing. Hard links and file copies
/// go after the pass, each re-reading its target (from its group's start, when
/// that's solid: rare, since only `rar -oh` makes them).
pub(super) fn stream_subtree(
    parts: &Parts<'_>,
    entries: &[Entry],
    wanted: Vec<(usize, SubtreeMember)>,
    password: Option<&str>,
    tx: &SubtreeTx,
) {
    let closed = || tx.is_closed();
    let mut ring = password.map(|password| KeyRing::new(password, &closed));
    if let Err(err) = plan_and_stream(parts, entries, wanted, ring.as_mut(), tx) {
        tx.send_err(err);
    }
}

fn plan_and_stream(
    parts: &Parts<'_>,
    entries: &[Entry],
    wanted: Vec<(usize, SubtreeMember)>,
    mut ring: Option<&mut KeyRing<'_>>,
    tx: &SubtreeTx,
) -> Result<(), ArchiveError> {
    let has_password = ring.is_some();
    let closed = || tx.is_closed();
    let mut passes: BTreeMap<usize, Pass> = BTreeMap::new();
    let mut links = Vec::new();
    for (index, member) in wanted {
        let plan = plan(entries, index, has_password)?;
        // A one-pass member's length is declared before its bytes, so one of
        // unknown size can't ride along (the index refuses it first).
        if let Plan::Data { run, .. } = &plan
            && run
                .last()
                .and_then(|at| entries.get(*at))
                .is_some_and(|e| e.size.is_none())
        {
            return Err(ArchiveError::Unsupported(
                "a RAR entry of unknown size in a one-pass extract".to_string(),
            ));
        }
        if matches!(entries[index].kind, Kind::HardLink(_)) {
            links.push((index, plan, member));
            continue;
        }
        match plan {
            Plan::Nothing => {
                passes.insert(index, Pass::Nothing(member));
            }
            Plan::Data { run, codec } => {
                let entry = passes.entry(run[0]).or_insert_with(|| Pass::Run {
                    run: Vec::new(),
                    codec,
                    wanted: HashMap::new(),
                });
                let Pass::Run {
                    run: longest,
                    codec: longest_codec,
                    wanted,
                } = entry
                else {
                    return Err(corrupt("a link and a solid group starting at one entry"));
                };
                // One decode through the group's last wanted member, with the
                // window that whole run needs (a later member may declare a
                // bigger dictionary than the first).
                if run.len() > longest.len() {
                    *longest = run;
                    *longest_codec = codec;
                }
                wanted.insert(index, member);
            }
        }
    }
    // Every key, before the first byte goes out (the ring derives each salt once).
    let mut runs = Vec::new();
    for pass in passes.into_values() {
        runs.push(match pass {
            Pass::Nothing(member) => (Pass::Nothing(member), Vec::new()),
            Pass::Run { run, codec, wanted } => {
                let crypts = crypts_for(entries, &run, ring.as_deref_mut())?;
                (Pass::Run { run, codec, wanted }, crypts)
            }
        });
    }
    links.sort_by_key(|(index, _, _)| *index);
    let mut link_runs = Vec::new();
    for (_, plan, member) in links {
        let crypts = match &plan {
            Plan::Data { run, .. } => crypts_for(entries, run, ring.as_deref_mut())?,
            Plan::Nothing => Vec::new(),
        };
        link_runs.push((plan, member, crypts));
    }

    for (pass, crypts) in runs {
        let going = match pass {
            Pass::Nothing(member) => tx.send_member(member) && tx.send_end(),
            Pass::Run { run, codec, wanted } => serve_run(
                parts,
                entries,
                &run,
                codec,
                &crypts,
                &closed,
                &mut ToSubtree { tx, wanted },
            )?,
        };
        if !going {
            return Ok(());
        }
    }
    for (plan, member, crypts) in link_runs {
        let going = match &plan {
            Plan::Nothing => tx.send_member(member) && tx.send_end(),
            // The link is announced as its target's member comes up, so it's
            // let go of, ended, and dropped like any member of a run.
            Plan::Data { run, codec } => {
                let wanted = HashMap::from([(run[run.len() - 1], member)]);
                serve_run(
                    parts,
                    entries,
                    run,
                    *codec,
                    &crypts,
                    &closed,
                    &mut ToSubtree { tx, wanted },
                )?
            }
        };
        if !going {
            return Ok(());
        }
    }
    Ok(())
}

/// One decode in a one-pass extract, keyed by the entry it starts at.
enum Pass {
    /// A symlink: announced, no bytes.
    Nothing(SubtreeMember),
    /// A run through its last wanted member, and the wanted members by entry.
    Run {
        run: Vec<usize>,
        codec: Option<Codec>,
        wanted: HashMap<usize, SubtreeMember>,
    },
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use jiff::tz::TimeZone;

    use super::super::super::source::BytesSource;
    use super::super::golden::fixture_bytes;
    use super::*;

    /// A consumer that wants only `want` and leaves after `patience` dropped
    /// chunks, counting what the producer did.
    struct Leaving {
        want: usize,
        patience: usize,
        asked: Cell<usize>,
        begun: Vec<usize>,
    }

    impl RunOut for Leaving {
        fn begin(&mut self, index: usize) -> Option<bool> {
            self.begun.push(index);
            (index == self.want).then_some(true)
        }

        fn chunk(&mut self, _chunk: Vec<u8>) -> Sent {
            Sent::Taken
        }

        fn dropped(&self) -> bool {
            self.asked.set(self.asked.get() + 1);
            self.asked.get() <= self.patience
        }
    }

    /// The discard loop asks after every dropped chunk and stops the moment the
    /// consumer is gone: 8 MB of solid prefix is 62 chunks, and a consumer gone
    /// after three costs four, never the rest, nor the wanted member's start.
    /// Both routes share it (a single read and the one-pass extract).
    #[test]
    fn the_discard_loop_stops_once_the_consumer_left() {
        let source = BytesSource::new(fixture_bytes("cmdr5_solid_prefix.rar"));
        let (_, parsed) = super::super::parse_in(&source, "", &TimeZone::UTC, None).expect("parse");
        let entries = &parsed.entries();
        let want = entries.iter().position(|e| e.name == "want/notes.txt").expect("member");
        let Plan::Data { run, codec } = plan(entries, want, false).expect("a plan") else {
            panic!("data");
        };
        let mut out = Leaving {
            want,
            patience: 3,
            asked: Cell::new(0),
            begun: Vec::new(),
        };
        let names = [String::new()];
        let parts = Parts::new(&source, &names);
        let going = serve_run(
            &parts,
            entries,
            &run,
            codec,
            &vec![None; run.len()],
            &|| false,
            &mut out,
        )
        .expect("no error");
        assert!(!going, "the run reports the consumer gone");
        assert_eq!(out.asked.get(), 4, "asked once per dropped chunk, then stopped");
        assert_eq!(out.begun, [run[0]], "the wanted member never started");
    }
}
