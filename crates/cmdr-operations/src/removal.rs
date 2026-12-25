//! Questions asked right before a person's own entry goes. `replace.rs`: whether an Overwrite would
//! destroy the very thing the incoming link leads to. `placeholder.rs`: whether the file at a name
//! held for "Keep both" is still Cmdr's own empty one.

pub(crate) mod placeholder;
mod replace;

pub(crate) use replace::{Replacing, landing_locally, landing_on_volume, replacing_locally, replacing_on_one_volume};
