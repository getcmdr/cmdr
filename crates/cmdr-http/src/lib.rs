#![warn(unused_crate_dependencies)]
#![deny(missing_docs)]

//! The one door every Cmdr HTTP client is built through, and the proxy routing behind it.
//!
//! [`client_builder`] is `reqwest::Client::builder()` plus Cmdr's proxy decision, made per
//! destination: loopback and link-local hosts always go direct, then the `*_PROXY` environment
//! variables decide, then the OS's own answer for that URL (the proxy settings, their bypass list,
//! and a PAC file; macOS's and Windows'). `DETAILS.md` has the order and the why.

mod entries;
mod env;
#[cfg_attr(
    target_os = "linux",
    allow(
        dead_code,
        reason = "Linux reads no system proxy layer, so only its tests run PAC files"
    )
)]
mod pac;
mod route;
mod system;

use std::sync::{Arc, OnceLock};

use env::EnvProxies;
use reqwest::Url;

/// The routing verdict for one destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Route {
    Direct,
    /// A proxy URL reqwest can tunnel or forward through: `http://host:port` or
    /// `socks5h://host:port` (or an environment variable's own `socks4` / `socks5` / ... URL), with
    /// `user:password@` when the source carried credentials.
    Proxy(String),
    /// No route at all: the user configured a proxy Cmdr can't honor for this destination, so the
    /// connection fails ❌ rather than going direct around it (a privacy leak, not only a
    /// connectivity one).
    Refused(Refusal),
}

/// Why a destination gets [`Route::Refused`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The PAC names a SOCKS proxy, this Windows build's WinHTTP drops `SOCKS5` and `SOCKS4` from
    /// its answer, and Cmdr couldn't run the PAC itself, so a `DIRECT` (or empty) answer can't be
    /// told from a dropped SOCKS one (#1421, `pac/versioned_socks.rs`).
    #[allow(
        dead_code,
        reason = "only the Windows PAC runner refuses; its rules are pure and tested everywhere"
    )]
    DroppedVersionedSocks,
    /// The same Windows build says `DIRECT`, and Cmdr couldn't read the PAC to see whether it
    /// names a SOCKS proxy at all.
    #[allow(
        dead_code,
        reason = "only the Windows PAC runner refuses; its rules are pure and tested everywhere"
    )]
    UnreadPac,
    /// The proxy's address makes no URL (`999.1.1.1:8080`), so there's no proxy to hand reqwest.
    UnreadableProxy,
}

impl Refusal {
    /// The reason, for the log.
    fn reason(self) -> &'static str {
        match self {
            Refusal::DroppedVersionedSocks => "the PAC names a SOCKS proxy, and Cmdr couldn't run it",
            Refusal::UnreadPac => "Cmdr couldn't read the PAC to check it for one",
            Refusal::UnreadableProxy => "the proxy's address makes no URL",
        }
    }
}

/// The proxy URL a [`Route::Refused`] hands reqwest: port 0 on loopback, which no server can
/// listen on, so the connect fails at once on this machine and nothing leaves it. ❗ A URL reqwest
/// can't parse would NOT do: `Proxy::custom` treats a bad proxy URL as "no proxy" (direct).
pub(crate) const REFUSED_PROXY: &str = "http://127.0.0.1:0";

/// What the `Proxy::custom` closure tells reqwest for `route`: `None` is direct.
fn proxy_for(route: Route) -> Option<String> {
    match route {
        Route::Direct => None,
        Route::Proxy(proxy) => Some(proxy),
        Route::Refused(_) => Some(REFUSED_PROXY.to_string()),
    }
}

/// What the operating system says about a URL, once the earlier layers have had no say.
pub(crate) trait SystemProxies: Send + Sync {
    fn route(&self, url: &Url) -> Route;
}

/// A `reqwest::ClientBuilder` that routes every request the way macOS would, minus the cases
/// where that hurts (a proxy can't reach this Mac's own loopback). Callers add their own timeouts,
/// redirect policy, and decoders on top. ❌ Never call `reqwest::Client::builder()` directly:
/// the workspace `clippy.toml` refuses it outside this crate.
pub fn client_builder() -> reqwest::ClientBuilder {
    builder_with(process_env(), Arc::new(system::OsSystem))
}

/// The `*_PROXY` variables, read on first use: a running process's environment doesn't change.
fn process_env() -> Arc<EnvProxies> {
    static ENV: OnceLock<Arc<EnvProxies>> = OnceLock::new();
    ENV.get_or_init(|| Arc::new(EnvProxies::from_process())).clone()
}

/// Runs the PAC file the OS would use for `url` (macOS and Windows; on Windows, WPAD's too),
/// once, on a background thread, so the process's slow first evaluation happens before a request
/// waits on it. Call it at launch with the host the first requests go to. A request to that host
/// arriving meanwhile waits for this answer rather than running the PAC again. Does nothing when
/// no PAC applies (no PAC configured, a local host, or an environment variable decides first),
/// and nothing on Linux.
pub fn warm_up_pac(url: &str) {
    let Some(url) = as_asked(url) else { return };
    system::warm_up(url, process_env());
}

/// `url` the way reqwest's `Proxy::custom` asks about it: `scheme://host[:port]`, no path or
/// query. The PAC cache is keyed on this, so a warm-up under any other form would miss it.
fn as_asked(url: &str) -> Option<Url> {
    let url = Url::parse(url).ok()?;
    let host = url.host_str()?;
    let port = url.port().map(|port| format!(":{port}")).unwrap_or_default();
    Url::parse(&format!("{}://{host}{port}", url.scheme())).ok()
}

/// [`client_builder`] with its two inputs injected, so a test can route without touching the
/// process environment or the Mac's settings.
fn builder_with(env: Arc<EnvProxies>, system: Arc<dyn SystemProxies>) -> reqwest::ClientBuilder {
    #[allow(
        clippy::disallowed_methods,
        reason = "this is the one door the rule points everyone else to"
    )]
    let builder = reqwest::Client::builder();
    // A `Proxy::custom` turns reqwest's own system-proxy reading off (`ClientBuilder::proxy`), so
    // this closure is the whole decision. reqwest calls it with `scheme://host[:port]`, per
    // connection and, for plain-HTTP requests, per request.
    builder.proxy(reqwest::Proxy::custom(move |url| {
        proxy_for(route::decide(url, &env, system.as_ref()))
    }))
}

#[cfg(test)]
mod lib_test;
