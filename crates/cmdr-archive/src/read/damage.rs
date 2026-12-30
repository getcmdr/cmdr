//! Telling a damaged stream from a live I/O fault by where an error came from,
//! never by what it says.
//!
//! A decoder, or the `tar` parser, reports a stream that ends early or doesn't
//! decode under whichever `io::ErrorKind` its author picked (brotli says
//! `InvalidData`, `ruzstd` wraps an `UnexpectedEof` in its own error, `tar` says
//! `Other` for "unexpected EOF during skip"), and passes its input's real faults
//! up beside them. So the seam taps the layer's INPUT ([`InputFaults::tap`]): an
//! error out of the layer while its input never failed is the layer refusing
//! bytes it was handed, which is damage, marked [`DamagedStream`]
//! ([`InputFaults::classify`]); an error after the input failed is that fault,
//! passed up as it is. `ArchiveError::from` types a marked error `Corrupt`.

use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Marks an `io::Error` as the stream being damaged: the layer that raised it
/// refused bytes its input delivered without fault. Found by downcast.
///
/// ❗ `{0}` plus `#[source]`, ❌ not `#[error(transparent)]`: transparent would answer the inner
/// error's own source, skipping the `io::Error` this mark wraps.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(super) struct DamagedStream(#[source] io::Error);

impl DamagedStream {
    /// The error of a reader that found the damage itself, `what` it is.
    pub(super) fn error(what: &'static str) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, Self(io::Error::other(what)))
    }

    /// Whether `err` carries the mark.
    pub(super) fn marks(err: &io::Error) -> bool {
        err.get_ref().is_some_and(|inner| inner.is::<DamagedStream>())
    }
}

/// Whether one layer's input has failed: shared between the tap on the input
/// and the classifier on the layer's output.
#[derive(Clone, Default)]
pub(super) struct InputFaults(Arc<AtomicBool>);

impl InputFaults {
    /// Wraps the layer's input so its failures are recorded. A failure the input
    /// itself marked as damage isn't a fault: damage below is damage here too.
    pub(super) fn tap<R: Read>(&self, inner: R) -> Tapped<R> {
        Tapped {
            inner,
            faults: self.clone(),
        }
    }

    /// Wraps the layer's OUTPUT so every read failure passes [`Self::classify`].
    pub(super) fn guard<R: Read>(&self, layer: R) -> Guarded<R> {
        Guarded {
            layer,
            faults: self.clone(),
        }
    }

    /// `err`, raised by the layer, marked as damage unless the layer's input
    /// failed (then it's that fault, or the layer's account of it) or it's
    /// already marked. The kind stays, so a decoder's `OutOfMemory` refusal is
    /// still `TooLarge`.
    pub(super) fn classify(&self, err: io::Error) -> io::Error {
        if err.kind() == io::ErrorKind::Interrupted || self.0.load(Ordering::Relaxed) || DamagedStream::marks(&err) {
            err
        } else {
            io::Error::new(err.kind(), DamagedStream(err))
        }
    }
}

/// A layer's input, recording whether it failed ([`InputFaults::tap`]).
pub(super) struct Tapped<R> {
    inner: R,
    faults: InputFaults,
}

impl<R: Read> Read for Tapped<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf).inspect_err(|err| {
            if err.kind() != io::ErrorKind::Interrupted && !DamagedStream::marks(err) {
                self.faults.0.store(true, Ordering::Relaxed);
            }
        })
    }
}

/// A layer's output, its failures classified ([`InputFaults::guard`]).
pub(super) struct Guarded<R> {
    layer: R,
    faults: InputFaults,
}

impl<R: Read> Read for Guarded<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.layer.read(buf).map_err(|err| self.faults.classify(err))
    }
}
