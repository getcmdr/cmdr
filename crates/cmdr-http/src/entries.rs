//! The system's ordered proxy list, as Cmdr reads and walks it: CFNetwork's on macOS, the one
//! Windows' Internet settings spell out on Windows (`system/platform/ie_settings.rs`). The list
//! comes from the system settings (`system/platform/`) or from a PAC file (`pac/`), in the same
//! shape either way.
#![cfg_attr(
    target_os = "linux",
    allow(
        dead_code,
        reason = "the list walk serves macOS's and Windows' answers; on Linux only its tests use it"
    )
)]

use reqwest::Url;

use crate::{Refusal, Route};

/// One entry of the ordered list CFNetwork answers with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Entry {
    Direct,
    /// An HTTP proxy; for an `https` URL, one that tunnels with `CONNECT`.
    Http {
        host: String,
        port: u16,
        credentials: Option<(String, String)>,
    },
    /// A SOCKS proxy: the manual setting, or a PAC's `SOCKS` / `SOCKS4` / `SOCKS5` answer, which
    /// CFNetwork reports alike, with no version.
    Socks {
        host: String,
        port: u16,
        credentials: Option<(String, String)>,
    },
    /// A proxy spoken to over TLS: a PAC's `HTTPS host:port`, which WinHTTP reports as such.
    /// CFNetwork drops that answer, so only Windows' runner makes one.
    #[allow(dead_code, reason = "only WinHTTP's PAC runner reports one; CFNetwork drops it")]
    Https {
        host: String,
        port: u16,
    },
    /// A PAC's `SOCKS4 host:port`, which WinHTTP reports with its version.
    #[allow(dead_code, reason = "only WinHTTP's PAC runner reports one; CFNetwork drops it")]
    Socks4 {
        host: String,
        port: u16,
    },
    /// A PAC file to evaluate for this URL.
    AutoConfigUrl(String),
    /// A PAC script given inline (`ProxyAutoConfigJavaScript`).
    #[allow(dead_code, reason = "only CFNetwork lists one; Windows' settings never do")]
    AutoConfigScript(String),
    /// Auto proxy discovery (WPAD): Windows' "Automatically detect settings". The Windows arm
    /// swaps it for the PAC URL discovery found (or drops it) before the walk, so the walk never
    /// runs discovery on a request's thread. macOS never lists one; it hands discovery's answer
    /// over as a PAC URL.
    #[allow(dead_code, reason = "only Windows' settings list one; CFNetwork never does")]
    AutoDetect,
    /// A proxy type Cmdr can't speak (FTP), named for the log.
    #[allow(dead_code, reason = "only CFNetwork's reader meets one; Windows' skips FTP")]
    Unsupported(String),
    /// A PAC answer Cmdr can't trust to be what the PAC meant, so it routes nowhere: the walk
    /// stops here ❌ rather than moving on to direct.
    #[allow(
        dead_code,
        reason = "only the Windows PAC runner refuses; its rules are pure and tested everywhere"
    )]
    Refused(Refusal),
}

/// Where a PAC script comes from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum PacSource {
    Url(String),
    Script(String),
}

/// Runs a PAC script for one URL. `None` when it couldn't (unreachable, broken, too slow): the
/// walk then moves on to the next entry, which is CFNetwork's own DIRECT fallback.
pub(crate) trait Pac {
    fn evaluate(&self, source: &PacSource, url: &Url) -> Option<Vec<Entry>>;
}

/// The first entry Cmdr can act on, the way CFNetwork clients walk the list: an unusable entry
/// is skipped, a PAC entry stands for the PAC's own answer, and an empty or exhausted list means
/// direct.
pub(crate) fn first_route(entries: &[Entry], url: &Url, pac: &dyn Pac) -> Route {
    for entry in entries {
        let source = match entry {
            Entry::AutoConfigUrl(pac_url) => PacSource::Url(pac_url.clone()),
            Entry::AutoConfigScript(script) => PacSource::Script(script.clone()),
            other => match usable(other) {
                Some(route) => return route,
                None => continue,
            },
        };
        // A PAC's answer never names another PAC, so its list is walked without one.
        if let Some(route) = pac
            .evaluate(&source, url)
            .and_then(|answer| answer.iter().find_map(usable))
        {
            return route;
        }
    }
    Route::Direct
}

/// The route one entry gives on its own, or `None` when Cmdr can't use it.
fn usable(entry: &Entry) -> Option<Route> {
    match entry {
        Entry::Direct => Some(Route::Direct),
        Entry::Http {
            host,
            port,
            credentials,
        } => Some(proxied("http", host, *port, credentials.as_ref())),
        // ❗ `socks5h`: the proxy resolves the name. A network that forces traffic through a
        // SOCKS proxy often can't resolve outside names locally, and a local lookup would tell
        // the network's DNS every host Cmdr talks to. CFNetwork's SOCKS entry names no version;
        // macOS's own stack speaks SOCKS5 to it and sends the name too (`DETAILS.md` § "SOCKS").
        Entry::Socks {
            host,
            port,
            credentials,
        } => Some(proxied("socks5h", host, *port, credentials.as_ref())),
        // ❗ `https`: TLS to the proxy itself, ❌ never `http` to its TLS port, which would hand
        // the request over in the clear (reqwest's `rustls` speaks it, `lib_test.rs`).
        Entry::Https { host, port } => Some(proxied("https", host, *port, None)),
        // `socks4a`: SOCKS4 with the proxy resolving the name, for the reason `socks5h` has.
        Entry::Socks4 { host, port } => Some(proxied("socks4a", host, *port, None)),
        Entry::Refused(why) => Some(Route::Refused(*why)),
        Entry::AutoConfigUrl(_) | Entry::AutoConfigScript(_) | Entry::AutoDetect => None,
        Entry::Unsupported(kind) => {
            log::debug!(target: "cmdr_http", "skipping a {kind} proxy: Cmdr speaks HTTP and SOCKS proxies only");
            None
        }
    }
}

/// The route through one proxy. ❗ One whose address makes no URL is refused, ❌ never handed on:
/// reqwest reads a proxy URL it can't parse as "no proxy", and would go direct around it.
fn proxied(scheme: &str, host: &str, port: u16, credentials: Option<&(String, String)>) -> Route {
    let proxy = proxy_url(scheme, host, port, credentials);
    if Url::parse(&proxy).is_ok() {
        return Route::Proxy(proxy);
    }
    let why = Refusal::UnreadableProxy;
    log::warn!(target: "cmdr_http", "refusing this connection rather than going direct: {}", why.reason());
    Route::Refused(why)
}

fn proxy_url(scheme: &str, host: &str, port: u16, credentials: Option<&(String, String)>) -> String {
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    match credentials {
        Some((user, password)) => format!(
            "{scheme}://{}:{}@{host}:{port}",
            percent_encode(user),
            percent_encode(password)
        ),
        None => format!("{scheme}://{host}:{port}"),
    }
}

/// Every byte but RFC 3986's unreserved ones as `%XX`, safe in a URL's userinfo. ❗ Not
/// `form_urlencoded`: its `+` for a space comes back from hyper-util's percent-decoding as a `+`.
fn percent_encode(part: &str) -> String {
    part.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => char::from(byte).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// Reading CFNetwork's CF objects into [`Entry`]s.
#[cfg(target_os = "macos")]
pub(crate) mod cf {
    use objc2_cf_network::{
        kCFProxyAutoConfigurationJavaScriptKey, kCFProxyAutoConfigurationURLKey, kCFProxyHostNameKey,
        kCFProxyPasswordKey, kCFProxyPortNumberKey, kCFProxyTypeAutoConfigurationJavaScript,
        kCFProxyTypeAutoConfigurationURL, kCFProxyTypeHTTP, kCFProxyTypeHTTPS, kCFProxyTypeKey, kCFProxyTypeNone,
        kCFProxyTypeSOCKS, kCFProxyUsernameKey,
    };
    use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CFURL};

    use super::Entry;

    pub(crate) fn cf_url(url: &str) -> Option<CFRetained<CFURL>> {
        CFURL::from_string(None, &CFString::from_str(url), None)
    }

    /// Reads a CFNetwork proxy list: the answer to `CFNetworkCopyProxiesForURL`, or a PAC's.
    pub(crate) fn entries_from(list: &CFArray) -> Vec<Entry> {
        // SAFETY: CFNetwork documents every element of a proxy list as a CFDictionary keyed by the
        // `kCFProxy*Key` strings.
        let list: &CFArray<CFDictionary<CFString, CFType>> = unsafe { list.cast_unchecked() };
        list.iter().map(|entry| entry_from(&entry)).collect()
    }

    /// CFNetwork's key and type-name constants, read once per entry.
    struct Names {
        type_key: &'static CFString,
        host: &'static CFString,
        port: &'static CFString,
        user: &'static CFString,
        password: &'static CFString,
        pac_url: &'static CFString,
        pac_script: &'static CFString,
        none: &'static CFString,
        http: &'static CFString,
        https: &'static CFString,
        socks: &'static CFString,
        auto_config_url: &'static CFString,
        auto_config_script: &'static CFString,
    }

    fn names() -> Names {
        // SAFETY: CFNetwork exports these as immutable CFString constants that live for the whole
        // process; reading one is a plain load of a pointer nothing ever writes.
        unsafe {
            Names {
                type_key: kCFProxyTypeKey,
                host: kCFProxyHostNameKey,
                port: kCFProxyPortNumberKey,
                user: kCFProxyUsernameKey,
                password: kCFProxyPasswordKey,
                pac_url: kCFProxyAutoConfigurationURLKey,
                pac_script: kCFProxyAutoConfigurationJavaScriptKey,
                none: kCFProxyTypeNone,
                http: kCFProxyTypeHTTP,
                https: kCFProxyTypeHTTPS,
                socks: kCFProxyTypeSOCKS,
                auto_config_url: kCFProxyTypeAutoConfigurationURL,
                auto_config_script: kCFProxyTypeAutoConfigurationJavaScript,
            }
        }
    }

    fn entry_from(entry: &CFDictionary<CFString, CFType>) -> Entry {
        let names = names();
        let string = |key: &CFString| {
            entry
                .get(key)
                .and_then(|value| value.downcast::<CFString>().ok())
                .map(|value| value.to_string())
        };
        let kind = string(names.type_key).unwrap_or_default();
        let is = |constant: &CFString| kind == constant.to_string();
        if is(names.none) {
            Entry::Direct
        } else if is(names.http) || is(names.https) || is(names.socks) {
            let socks = is(names.socks);
            let port = entry
                .get(names.port)
                .and_then(|value| value.downcast::<CFNumber>().ok())
                .and_then(|value| value.as_i64())
                .and_then(|value| u16::try_from(value).ok())
                .unwrap_or(if socks { 1080 } else { 80 });
            let credentials = string(names.user).zip(string(names.password));
            match (string(names.host), socks) {
                (Some(host), false) => Entry::Http {
                    host,
                    port,
                    credentials,
                },
                (Some(host), true) => Entry::Socks {
                    host,
                    port,
                    credentials,
                },
                (None, _) => Entry::Unsupported(format!("host-less {kind}")),
            }
        } else if is(names.auto_config_url) {
            let pac = entry
                .get(names.pac_url)
                .and_then(|value| value.downcast::<CFURL>().ok())
                .map(|value| value.string().to_string());
            pac.map_or_else(
                || Entry::Unsupported(String::from("URL-less PAC")),
                Entry::AutoConfigUrl,
            )
        } else if is(names.auto_config_script) {
            string(names.pac_script).map_or_else(
                || Entry::Unsupported(String::from("script-less PAC")),
                Entry::AutoConfigScript,
            )
        } else {
            Entry::Unsupported(kind)
        }
    }
}

#[cfg(test)]
#[path = "entries_test.rs"]
mod tests;
