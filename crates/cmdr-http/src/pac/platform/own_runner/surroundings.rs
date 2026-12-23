//! What a PAC's helpers may learn of the machine and its network, behind a trait so a test can
//! make it up.

use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs, UdpSocket};
use std::sync::Arc;

use jiff::ZonedDateTime;

/// The machine a PAC runs on, as far as its helpers can see it.
pub(crate) trait Surroundings: Send + Sync + 'static {
    /// `name`'s addresses, none when it doesn't resolve. May block for as long as the OS's
    /// resolver takes, so it's called on a thread of its own.
    fn lookup(&self, name: &str) -> Vec<IpAddr>;
    /// The IPv4 address this machine reaches its network from.
    fn own_address(&self) -> Ipv4Addr;
    /// The time, in this machine's zone.
    fn now(&self) -> ZonedDateTime;
}

/// The real ones.
pub(crate) fn of_this_machine() -> Arc<dyn Surroundings> {
    Arc::new(ThisMachine)
}

struct ThisMachine;

/// Where [`Surroundings::own_address`] pretends to connect: an address only the default route
/// covers (reserved for documentation, RFC 5737), then the private ranges, for a network with no
/// way out.
const PROBES: [Ipv4Addr; 4] = [
    Ipv4Addr::new(192, 0, 2, 1),
    Ipv4Addr::new(10, 0, 0, 1),
    Ipv4Addr::new(172, 16, 0, 1),
    Ipv4Addr::new(192, 168, 0, 1),
];

impl Surroundings for ThisMachine {
    fn lookup(&self, name: &str) -> Vec<IpAddr> {
        (name, 0)
            .to_socket_addrs()
            .map(|addresses| addresses.map(|address| address.ip()).collect())
            .unwrap_or_default()
    }

    fn own_address(&self) -> Ipv4Addr {
        PROBES
            .iter()
            .find_map(|probe| {
                // Connecting a UDP socket sends nothing: it only picks the route, and with it the
                // local address.
                let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
                socket.connect((*probe, 53)).ok()?;
                match socket.local_addr().ok()?.ip() {
                    IpAddr::V4(address) if !address.is_unspecified() => Some(address),
                    _ => None,
                }
            })
            // Browsers' answer for a machine with no network.
            .unwrap_or(Ipv4Addr::LOCALHOST)
    }

    fn now(&self) -> ZonedDateTime {
        ZonedDateTime::now()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This machine's own answers, whatever they are: the calls work, and send nothing.
    #[test]
    fn this_machine_answers() {
        let machine = of_this_machine();
        assert!(machine.lookup("localhost").iter().all(IpAddr::is_loopback));
        assert!(machine.lookup("127.0.0.1") == [IpAddr::V4(Ipv4Addr::LOCALHOST)]);
        assert!(machine.lookup("not a name").is_empty());
        assert!(!machine.own_address().is_unspecified());
        let off = machine.now().timestamp().duration_since(jiff::Timestamp::now());
        assert!(off.as_secs().abs() < 60, "{off:?}");
    }
}
