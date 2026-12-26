//! What a server card is checked against and what it shows: the saved servers as plain facts
//! ([`SavedServers`]), where an add or an edit lands among them, and the card's own fields.
//!
//! `tools/suggestions` asks before it stages a card, and `agent/suggestion_answers/server` asks again
//! before it saves one, through the same functions, so the two can't disagree about what "saved
//! already" or "that name is taken" means.

mod card;
mod placement;
mod saved;

#[cfg(any(test, feature = "testing"))]
pub mod test_fixtures;
#[cfg(test)]
mod tests;

pub use card::{ServerField, ServerFieldView, ServerProposalView, server_card};
pub use placement::{AddClash, PlacedAdd, SFTP_PORT, SMB_PORT};
pub use saved::{SavedPlaceDraft, SavedRow, SavedServers};
