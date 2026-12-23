//! An SMB-aware TCP proxy that caps the credit window a server grants, for
//! testing what the backend does against a server whose window is too small
//! to fund one big compound READ.
//!
//! Neither reference fixture can play that server: Samba grants every credit
//! smb2 asks for (smb2 steers toward 512), and no fixture limits it. So the
//! proxy sits between the client and the ordinary guest fixture and rewrites
//! the `CreditResponse` field of every response header on the way back, so the
//! client's credit WINDOW never exceeds `cap`. The server never learns: it
//! thinks it granted plenty, and the client simply uses fewer message ids.
//!
//! The window is what a real server bounds (Samba's `smb2 max credits`): the
//! credits the client holds unspent PLUS the ones riding on requests it hasn't
//! answered yet. Capping only the unspent balance would let the window swell
//! with every request in flight, which no server does, and smb2 reads the
//! server's ceiling off exactly that window. So the proxy tracks each
//! connection the way Samba does (grants in, charges out, a request's charge
//! counted in the window until its first response, one credit to start), and
//! only ever lowers a grant. A grant that would leave the window empty is lowered
//! only as far as one credit, so the connection can't deadlock.
//!
//! The forwarding itself is `frame_proxy.rs`.

use std::collections::HashMap;
use std::sync::Mutex;

use super::frame_proxy::{Direction, FrameProxy};

const CREDIT_CHARGE_AT: usize = 6;
const CREDITS_AT: usize = 14;
const MESSAGE_ID_AT: usize = 24;

/// A [`FrameProxy`] capping every connection's credit window at `cap`.
pub(super) struct CreditCapProxy(FrameProxy);

impl CreditCapProxy {
    /// Starts forwarding from a fresh `127.0.0.1` port to `127.0.0.1:target_port`.
    pub(super) async fn start(target_port: u16, cap: u16) -> Self {
        Self(
            FrameProxy::start(target_port, move || {
                let balance = Mutex::new(Balance {
                    held: 1,
                    in_flight: HashMap::new(),
                    in_flight_total: 0,
                    cap: i64::from(cap),
                });
                move |direction, message: &mut [u8]| settle_credits(message, &balance, direction)
            })
            .await,
        )
    }

    /// The loopback port to point the client at.
    pub(super) fn port(&self) -> u16 {
        self.0.port()
    }
}

/// The client's credit window on one connection, as the proxy sees it.
struct Balance {
    /// Granted and not yet spent.
    held: i64,
    /// Spent on requests whose first response hasn't come back, by message id.
    in_flight: HashMap<u64, i64>,
    /// The sum of `in_flight`.
    in_flight_total: i64,
    cap: i64,
}

/// Charges a request's credits, or clamps a response's grant.
fn settle_credits(header: &mut [u8], balance: &Mutex<Balance>, direction: Direction) {
    let mut state = balance.lock().expect(
        "the balance lock poisoned: another proxy direction panicked mid-frame, so the test is already failing",
    );
    match direction {
        Direction::Requests => {
            let charge = i64::from(u16::from_le_bytes([header[CREDIT_CHARGE_AT], header[CREDIT_CHARGE_AT + 1]]).max(1));
            state.held -= charge;
            state.in_flight.insert(message_id(header), charge);
            state.in_flight_total += charge;
        }
        Direction::Responses => {
            // Only the FIRST response settles a request: an interim
            // STATUS_PENDING carries its grant, the final answer none.
            if let Some(charge) = state.in_flight.remove(&message_id(header)) {
                state.in_flight_total -= charge;
            }
            let window = state.held + state.in_flight_total;
            let granted = i64::from(u16::from_le_bytes([header[CREDITS_AT], header[CREDITS_AT + 1]]));
            let room = (state.cap - window).max(0);
            let mut allowed = granted.min(room);
            if window + allowed < 1 {
                // Never strand the connection with nothing to send on, and
                // never grant past the server: a message id it didn't fund
                // gets the connection dropped.
                allowed = granted.min(1 - window);
            }
            state.held += allowed;
            let allowed = u16::try_from(allowed).expect("a clamped grant fits a u16");
            header[CREDITS_AT..CREDITS_AT + 2].copy_from_slice(&allowed.to_le_bytes());
        }
    }
}

fn message_id(header: &[u8]) -> u64 {
    u64::from_le_bytes(
        header[MESSAGE_ID_AT..MESSAGE_ID_AT + 8]
            .try_into()
            .expect("eight bytes"),
    )
}
