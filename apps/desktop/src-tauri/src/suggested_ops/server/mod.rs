//! What a server card is checked against and what it shows: the saved servers as plain facts
//! ([`SavedServers`]), where an add or an edit lands among them, and the card's own fields.
//!
//! `tools/suggestions` asks before it stages a card, and `agent/suggestion_answers/server` asks again
//! before it saves one, through the same functions, so the two can't disagree about what "saved
//! already" or "that name is taken" means.

mod card;
mod placement;
mod saved;

#[cfg(test)]
pub(crate) mod test_fixtures;
#[cfg(test)]
mod tests;

pub use card::ServerProposalView;
pub(crate) use card::server_card;
#[cfg(test)]
use card::{ServerField, ServerFieldView};
pub(crate) use placement::{AddClash, SFTP_PORT, SMB_PORT};
pub(crate) use saved::SavedServers;
