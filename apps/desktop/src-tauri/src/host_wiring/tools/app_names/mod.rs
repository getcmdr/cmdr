//! What a person calls the app a file opens in, for the question a tool puts to them.

mod platform;

pub(super) use platform::{default_for, display_name};
