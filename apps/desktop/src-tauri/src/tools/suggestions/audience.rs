//! Who's reading the suggestions, and which groups they may know about.
//!
//! ❗ An outside agent gets no name out of the user's SSH config, and a card Ask Cmdr staged from one
//! carries it (its `sshHost`, its title, maybe its rationale). So the whole group is withheld: to an
//! outside caller it's an id that was never given out, on a list, a read by id, and an amend alike.
//! `DETAILS.md` § By a name in the SSH config.

use cmdr_operation_log::types::Initiator;
use rusqlite::Connection;

use crate::agent::store::AgentStoreError;
use crate::agent::store::proposals::{ServerProposal, get_group, read_server_proposal};

/// Whose call this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Audience {
    AskCmdr,
    /// Any outside client, direct mode included.
    Outside,
}

impl Audience {
    /// Only the agent itself is Ask Cmdr; everything else reads as outside.
    pub(super) fn of(initiator: Initiator) -> Self {
        match initiator {
            Initiator::Agent => Audience::AskCmdr,
            _ => Audience::Outside,
        }
    }

    /// Whether a group proposing `server` (`None` for files) exists for this caller.
    pub(super) fn may_know_of(self, server: Option<&ServerProposal>) -> bool {
        self == Audience::AskCmdr || server.is_none_or(|proposal| proposal.draft.ssh_host.is_none())
    }

    /// [`Audience::may_know_of`] for a stored group. `false` too for one that isn't there, and for
    /// one whose draft won't read, since nothing can say it holds no name.
    pub(super) fn may_know_of_group(self, conn: &Connection, group_id: i64) -> Result<bool, AgentStoreError> {
        if get_group(conn, group_id)?.is_none() {
            return Ok(false);
        }
        if self == Audience::AskCmdr {
            return Ok(true);
        }
        Ok(read_server_proposal(conn, group_id).is_ok_and(|server| self.may_know_of(server.as_ref())))
    }

    /// Whether a sweep that's there exists for this caller: not when all it holds is withheld.
    pub(super) fn may_know_of_sweep(self, conn: &Connection, sweep_id: i64) -> Result<bool, AgentStoreError> {
        if self == Audience::AskCmdr {
            return Ok(true);
        }
        let ids = conn
            .prepare_cached("SELECT id FROM proposals WHERE set_id = ?1")?
            .query_map([sweep_id], |row| row.get(0))?
            .collect::<Result<Vec<i64>, _>>()?;
        for id in &ids {
            if self.may_know_of_group(conn, *id)? {
                return Ok(true);
            }
        }
        Ok(ids.is_empty())
    }
}
