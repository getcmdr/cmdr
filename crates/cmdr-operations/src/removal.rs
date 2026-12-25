//! Questions asked right before a person's own entry goes. `replace.rs`: whether an Overwrite would
//! destroy the very thing the incoming link leads to. `placeholder.rs`: whether the file at a name
//! held for "Keep both" is still Cmdr's own empty one. `stamp.rs`: whether a file is still the one
//! somebody looked at before. `listing_age.rs`: how long a listing may speak for its files.

mod listing_age;
pub(crate) mod placeholder;
mod replace;
mod stamp;

pub(crate) use listing_age::{LISTING_STAYS_FRESH, ListingAge};
pub(crate) use replace::{Replacing, landing_locally, landing_on_volume, replacing_locally, replacing_on_one_volume};
#[cfg(test)]
pub(crate) use stamp::SidecarStamp;
pub(crate) use stamp::{LocalStamp, Stamp, StillThe};
