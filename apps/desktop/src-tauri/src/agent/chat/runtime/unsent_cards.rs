//! The cards whose message hasn't been stored yet.
//!
//! A user row is written on its turn's first `End`, so a first turn the provider refused, or one
//! the person stopped early, leaves a thread with no rows. The handoff that brought the card is
//! spent by then (the thread exists), and the person sends again INTO that thread. Without this,
//! their retry would go out without the card and nobody would be told. So the card waits here,
//! and rides every send of its thread until one stores it. The rail draws it from here too
//! ([`UnsentCards::read_beside`]), so what the next message carries is always on screen.

use std::collections::VecDeque;
use std::sync::Mutex;

use rusqlite::Connection;

use super::LOG_TARGET;
use crate::agent::llm::types::AboutCardPart;
use crate::agent::llm::types::about_card::HandedCard;
use crate::agent::store;
use crate::ignore_poison::IgnorePoison;
use crate::main_db::AgentStoreError;

/// The most threads that can wait at once, so abandoned ones don't add up. Past it the oldest
/// goes.
const MAX_WAITING: usize = 8;

#[derive(Default)]
pub(super) struct UnsentCards(Mutex<VecDeque<(i64, AboutCardPart)>>);

impl UnsentCards {
    /// Keeps `card` for `conversation_id` until one of its messages stores it.
    pub(super) fn hold(&self, conversation_id: i64, card: AboutCardPart) {
        let mut waiting = self.0.lock_ignore_poison();
        waiting.retain(|(id, _)| *id != conversation_id);
        if waiting.len() >= MAX_WAITING {
            waiting.pop_front();
        }
        waiting.push_back((conversation_id, card));
    }

    /// The card the thread's next message must carry. Call it holding the thread's single-flight
    /// lock: a turn still running may be about to store it.
    pub(super) fn for_turn(&self, conn: &Connection, conversation_id: i64) -> Option<AboutCardPart> {
        self.settle(conn, conversation_id);
        self.waiting_in(conversation_id)
    }

    /// `read`'s answer, and the card that no message in that answer's snapshot stores.
    ///
    /// ❗ The order is what makes it exact. The card is taken BEFORE the snapshot: it's let go only
    /// after its row is stored, so one that's gone by now has a row the snapshot shows. And whether
    /// a row stores it is asked INSIDE the snapshot, so the page and the answer can't disagree.
    pub(super) fn read_beside<T>(
        &self,
        conn: &Connection,
        conversation_id: i64,
        read: impl FnOnce(&Connection) -> Result<T, AgentStoreError>,
    ) -> Result<(T, Option<HandedCard>), AgentStoreError> {
        let waiting = self.waiting_in(conversation_id);
        // Deferred, so a read-only connection can open it and no writer waits for it; dropping it
        // ends a transaction that wrote nothing.
        let snapshot = conn.unchecked_transaction()?;
        let value = read(&snapshot)?;
        let unsent = match waiting {
            Some(part) if !has_a_message(&snapshot, conversation_id)? => Some(part.card),
            _ => None,
        };
        Ok((value, unsent))
    }

    fn waiting_in(&self, conversation_id: i64) -> Option<AboutCardPart> {
        let waiting = self.0.lock_ignore_poison();
        waiting
            .iter()
            .find(|(id, _)| *id == conversation_id)
            .map(|(_, card)| card.clone())
    }

    /// Lets the thread's card go once a message of the thread is stored: the first one carried it.
    pub(super) fn settle(&self, conn: &Connection, conversation_id: i64) {
        let mut waiting = self.0.lock_ignore_poison();
        if !waiting.iter().any(|(id, _)| *id == conversation_id) {
            return;
        }
        match has_a_message(conn, conversation_id) {
            Ok(true) => waiting.retain(|(id, _)| *id != conversation_id),
            Ok(false) => {}
            // The turn reads the same store and ends on the same problem, so nothing goes out.
            Err(e) => log::warn!(target: LOG_TARGET, "couldn't tell whether a thread has a message yet: {e}"),
        }
    }
}

fn has_a_message(conn: &Connection, conversation_id: i64) -> Result<bool, AgentStoreError> {
    let last = store::last_seq(conn, conversation_id)?;
    Ok(store::turn_opener_at(conn, conversation_id, last)?.is_some())
}
