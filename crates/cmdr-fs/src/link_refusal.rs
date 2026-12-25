//! The refusal of a call that would act on what a link leads to, as an `io::Error`: the calls that
//! make it (`dir_read::hidden_loops::refuse_acting_through`) speak `io`, and whoever words the error
//! needs it typed.

use std::fmt;
use std::io;

/// Inside the `io::Error`, so nobody has to read a message.
#[derive(Debug)]
struct ActsOnTarget;

impl fmt::Display for ActsOnTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the item is a link, and its mount would act on what it leads to")
    }
}

// Manual: one fixed sentence.
impl std::error::Error for ActsOnTarget {}

pub(crate) fn acts_on_target() -> io::Error {
    io::Error::other(ActsOnTarget)
}

/// Whether `error` says that the item is a link its mount acts through, so nothing was done.
pub fn is_acts_on_target(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<ActsOnTarget>())
}
