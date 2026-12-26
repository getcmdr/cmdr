//! The app's answer to the agent tools' `About` seam: the card's own host
//! (`lookup.rs`), the one gathering path "Tell me about this" takes. `lib.rs` hands it to
//! `cmdr_tools::hosted`, which names no part of `about`.

use std::future::Future;
use std::pin::Pin;

use cmdr_agent_tools::place::{LocationInput, LocationMissResult};
use cmdr_agent_tools::{About, AboutLookup};
use tokio_util::sync::CancellationToken;

use super::Started;
use super::lookup::look_up;

/// The app's card lookup.
pub(crate) struct AppAbout;

impl About for AppAbout {
    fn look_up<'a>(
        &'a self,
        place: LocationInput,
        user_started: bool,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<AboutLookup, Box<LocationMissResult>>> + Send + 'a>> {
        Box::pin(look_up(place.path, place.volume_id, started(user_started), cancel))
    }
}

/// Who started the lookup. An outside client reaches `about_item` only in direct mode
/// (`admit`), a developer or a test at the keyboard, and counts as a person.
fn started(user_started: bool) -> Started {
    if user_started {
        Started::ByPerson
    } else {
        Started::ByCmdr
    }
}
