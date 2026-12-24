//! Questions asked right before a person's own entry goes. `replace.rs` holds the first: whether an
//! Overwrite would destroy the very thing the incoming link leads to.

mod replace;

pub(crate) use replace::{Replacing, landing_locally, landing_on_volume, replacing_locally, replacing_on_one_volume};
