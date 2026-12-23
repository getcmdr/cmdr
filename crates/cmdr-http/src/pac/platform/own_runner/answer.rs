//! Reading what `FindProxyForURL` returned: a `;`-separated list of `DIRECT` and
//! `KEYWORD host:port`, first choice first.

use crate::entries::Entry;

use super::Failure;

/// The list `text` spells. An entry Cmdr can't read is skipped only while a proxy still leads:
/// where the first readable entry is `DIRECT`, the PAC wanted the unreadable one first, and ❌
/// going direct would leave the proxy it meant.
pub(super) fn read(text: &str) -> Result<Vec<Entry>, Failure> {
    let mut entries = Vec::new();
    let mut skipped = false;
    for part in text.split(';').map(str::trim).filter(|part| !part.is_empty()) {
        match entry(part) {
            Some(Entry::Direct) if skipped && entries.is_empty() => return Err(Failure::Unreadable),
            Some(entry) => entries.push(entry),
            None => skipped = true,
        }
    }
    match (entries.is_empty(), skipped) {
        (false, _) => Ok(entries),
        (true, true) => Err(Failure::Unreadable),
        (true, false) => Err(Failure::NoAnswer),
    }
}

fn entry(part: &str) -> Option<Entry> {
    let mut words = part.split_whitespace();
    let keyword = words.next()?.to_ascii_uppercase();
    let address = words.next();
    if words.next().is_some() {
        return None;
    }
    if keyword == "DIRECT" {
        return address.is_none().then_some(Entry::Direct);
    }
    let default_port = match keyword.as_str() {
        "PROXY" | "HTTP" => 80,
        "HTTPS" => 443,
        "SOCKS" | "SOCKS4" | "SOCKS5" => 1080,
        _ => return None,
    };
    let (host, port) = host_and_port(address?, default_port)?;
    Some(match keyword.as_str() {
        "HTTPS" => Entry::Https { host, port },
        "SOCKS4" => Entry::Socks4 { host, port },
        // Unversioned `SOCKS` as SOCKS5, as WinHTTP's and macOS's answers are read.
        "SOCKS" | "SOCKS5" => Entry::Socks {
            host,
            port,
            credentials: None,
        },
        _ => Entry::Http {
            host,
            port,
            credentials: None,
        },
    })
}

/// `host[:port]`, an IPv6 host in brackets, which come off. ❗ The host must be one a URL can
/// hold: it becomes a proxy URL, and reqwest reads a proxy URL it can't parse as "no proxy".
fn host_and_port(address: &str, default_port: u16) -> Option<(String, u16)> {
    let (host, port) = match address.rsplit_once(':') {
        // The last colon is an IPv6 address's own.
        Some((_, after)) if after.ends_with(']') => (address, default_port),
        Some((host, port)) => (host, port.parse().ok().filter(|port| *port != 0)?),
        None => (address, default_port),
    };
    let host = match url::Host::parse(host).ok()? {
        url::Host::Ipv6(address) => address.to_string(),
        _ if host.contains(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '.' | '-' | '_')) => return None,
        _ => host.to_string(),
    };
    Some((host, port))
}
