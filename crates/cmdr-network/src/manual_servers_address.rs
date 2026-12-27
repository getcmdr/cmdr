//! What a typed SMB server address means: a bare host, `host:port`, or an `smb://` URL with its
//! account and share, or why it reads as none. Pure text: no probe, no store.

pub(super) const DEFAULT_SMB_PORT: u16 = 445;

/// A parsed server address from user input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedAddress {
    /// A name or an IP address.
    pub host: String,
    /// 445 when none was typed.
    pub port: u16,
    /// The share and the path under it, `%XX` escapes decoded
    /// (`share_list_path::decode_path`): `smb://nas/C%24` names the `C$` share.
    pub share_path: Option<String>,
    /// `share_path` exactly as typed, when decoding changed it: a share whose real name
    /// holds a `%` goes by this when the decoded name isn't on the server. `None` when
    /// the two read the same.
    pub share_path_as_typed: Option<String>,
    /// The account an `smb://user@host` address names. ❗ Never its password: a
    /// `user:password@` spelling keeps only the user.
    pub username: Option<String>,
}

/// Error from parsing a server address.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    /// Nothing was typed.
    #[error("Enter a server address")]
    Empty,
    /// Another protocol's address, by its scheme.
    // ❗ This parser adds SMB hosts only (the add sheet's SMB hand-off and the MCP
    // `connect_to_server` tool). Every other protocol, NFS included, is dialed
    // through `connect_server` from the add sheet, which Go to path and ⌘K open.
    #[error("This adds SMB servers only (got {0}://). Add other servers from the Add server sheet.")]
    UnsupportedProtocol(String),
    /// An IPv6 literal.
    #[error("IPv6 addresses aren't supported yet. Use an IPv4 address or hostname.")]
    Ipv6NotSupported,
    /// What follows the `:` is no port. In words a person reads.
    #[error("{0}")]
    InvalidPort(String),
    /// Anything else that reads as no address. In words a person reads.
    #[error("{0}")]
    Malformed(String),
}

/// Parses user input into a structured address.
///
/// Accepts bare hostnames/IPs, host:port, and `smb://` URLs.
/// Rejects unsupported protocols and IPv6.
pub fn parse_server_address(input: &str) -> Result<ParsedAddress, ParseError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(ParseError::Empty);
    }

    // Check for unsupported protocols
    if let Some(proto) = extract_protocol(trimmed) {
        let proto_lower = proto.to_lowercase();
        if proto_lower != "smb" {
            return Err(ParseError::UnsupportedProtocol(proto_lower));
        }
        return parse_smb_url(trimmed);
    }

    // Check for IPv6 (contains colons that aren't a single host:port separator, or starts with [)
    if trimmed.starts_with('[') {
        return Err(ParseError::Ipv6NotSupported);
    }

    // Count colons to distinguish IPv6 from host:port
    let colon_count = trimmed.chars().filter(|c| *c == ':').count();
    if colon_count > 1 {
        return Err(ParseError::Ipv6NotSupported);
    }

    // Bare host or host:port
    if colon_count == 1 {
        let (host_part, port_str) = trimmed.split_once(':').expect("colon exists");
        let host = host_part.trim().to_string();
        if host.is_empty() {
            return Err(ParseError::Malformed(
                "Couldn't parse this address. Try a hostname, IP, or smb:// URL.".to_string(),
            ));
        }
        let port = parse_port(port_str.trim())?;
        validate_host(&host)?;
        Ok(ParsedAddress {
            host,
            port,
            share_path: None,
            share_path_as_typed: None,
            username: None,
        })
    } else {
        let host = trimmed.to_string();
        validate_host(&host)?;
        Ok(ParsedAddress {
            host,
            port: DEFAULT_SMB_PORT,
            share_path: None,
            share_path_as_typed: None,
            username: None,
        })
    }
}

/// Extracts the protocol prefix (before `://`) if present.
fn extract_protocol(input: &str) -> Option<String> {
    let lower = input.to_lowercase();
    if let Some(idx) = lower.find("://") {
        let proto = &input[..idx];
        // Only consider it a protocol if it's all alphabetic
        if proto.chars().all(|c| c.is_ascii_alphabetic()) {
            return Some(proto.to_string());
        }
    }
    None
}

/// Parses an `smb://` URL.
fn parse_smb_url(input: &str) -> Result<ParsedAddress, ParseError> {
    // Strip the scheme. The caller only routes here after `extract_protocol`
    // matched a `smb://` prefix, so `://` is present; fall back to a Malformed
    // error rather than panicking if that ever stops holding.
    let scheme_end = input.find("://").ok_or_else(|| {
        ParseError::Malformed("Couldn't parse this address. Try a hostname, IP, or smb:// URL.".to_string())
    })?;
    let after_scheme = &input[scheme_end + 3..];

    if after_scheme.is_empty() {
        return Err(ParseError::Malformed(
            "Couldn't parse this address. Try a hostname, IP, or smb:// URL.".to_string(),
        ));
    }

    // Split off user info (user@ or user:pass@), keeping only the user
    let slash_idx = after_scheme.find('/').unwrap_or(after_scheme.len());
    let (username, after_userinfo) = match after_scheme.find('@') {
        // Only treat @ as userinfo separator if it's before the first /
        Some(at_idx) if at_idx < slash_idx => {
            let user = after_scheme[..at_idx].split(':').next().unwrap_or_default().trim();
            (
                (!user.is_empty()).then(|| user.to_string()),
                &after_scheme[at_idx + 1..],
            )
        }
        _ => (None, after_scheme),
    };

    // Split host:port from path
    let (host_port, path) = if let Some(slash_idx) = after_userinfo.find('/') {
        let path_part = &after_userinfo[slash_idx + 1..];
        let share_path = if path_part.is_empty() {
            None
        } else {
            Some(path_part.trim_end_matches('/').to_string())
        };
        (&after_userinfo[..slash_idx], share_path)
    } else {
        (after_userinfo, None)
    };

    // Parse host and optional port
    let (host, port) = if let Some(colon_idx) = host_port.rfind(':') {
        let host_part = &host_port[..colon_idx];
        let port_str = &host_port[colon_idx + 1..];
        if port_str.is_empty() {
            (host_part.to_string(), DEFAULT_SMB_PORT)
        } else {
            (host_part.to_string(), parse_port(port_str)?)
        }
    } else {
        (host_port.to_string(), DEFAULT_SMB_PORT)
    };

    if host.is_empty() {
        return Err(ParseError::Malformed(
            "Couldn't parse this address. Try a hostname, IP, or smb:// URL.".to_string(),
        ));
    }

    validate_host(&host)?;

    // Decoded per segment, as URL rules say; the spelling as typed rides along only when
    // decoding changed it.
    let share_path = path.as_deref().map(crate::share_list_path::decode_path);
    let share_path_as_typed = path.filter(|typed| share_path.as_deref() != Some(typed.as_str()));
    Ok(ParsedAddress {
        host,
        port,
        share_path,
        share_path_as_typed,
        username,
    })
}

/// Validates a host string (rejects IPv6, empty, obviously invalid).
fn validate_host(host: &str) -> Result<(), ParseError> {
    if host.is_empty() {
        return Err(ParseError::Malformed(
            "Couldn't parse this address. Try a hostname, IP, or smb:// URL.".to_string(),
        ));
    }
    // If it looks like an IPv6 address
    if host.contains(':') || host.starts_with('[') {
        return Err(ParseError::Ipv6NotSupported);
    }
    // Basic character validation: alphanumeric, dots, dashes
    if !host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
    {
        return Err(ParseError::Malformed(
            "Couldn't parse this address. Try a hostname, IP, or smb:// URL.".to_string(),
        ));
    }
    Ok(())
}

/// Parses and validates a port string.
fn parse_port(s: &str) -> Result<u16, ParseError> {
    match s.parse::<u32>() {
        Ok(p) if (1..=65535).contains(&p) => Ok(p as u16),
        Ok(_) => Err(ParseError::InvalidPort("Port must be between 1 and 65535".to_string())),
        Err(_) => Err(ParseError::InvalidPort("Port must be between 1 and 65535".to_string())),
    }
}

#[cfg(test)]
#[path = "manual_servers_address_test.rs"]
mod tests;
