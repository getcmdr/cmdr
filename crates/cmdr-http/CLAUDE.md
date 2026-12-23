# cmdr-http

The one door every Cmdr HTTP client is built through: `client_builder()` is `reqwest::Client::builder()` plus a
`Proxy::custom` that routes each destination the way macOS would, minus the cases where that hurts.

## Module map

- `lib.rs`: `client_builder()`, the injectable `builder_with` the end-to-end tests drive, and `warm_up_pac()`.
- `route.rs`: the decision order (`decide`) and the loopback / link-local test.
- `env.rs`: the `*_PROXY` / `NO_PROXY` variables, read once.
- `system/`: `OsSystem`, this OS's verdict per URL, behind `platform/`: macOS asks CFNetwork (`entries_for`, then
  `first_route`); Windows reads the user's Internet settings into the same list (`ie_settings.rs`, pure); Linux reads no
  system layer and answers direct.
- `pac/`: PAC files (and so WPAD) with a per-host answer cache; `platform/` runs them (CFNetwork, WinHTTP).

## Must-knows

- ❌ **Never build a bare reqwest client** (`Client::new`, `Client::builder`, `ClientBuilder::new`, `reqwest::get`).
  `clippy.toml` refuses them everywhere but here. A bare client proxies `127.0.0.1` and ignores PAC and the bypass list.
- ❗ **A third-party crate that builds its own client bypasses this.** `genai` does unless handed one: every
  `genai::Client` gets `.with_reqwest(...)` built on `client_builder()` (`ai/client.rs`).
- ❗ **Loopback and link-local always go direct**, before the environment and the system: a proxy is another machine and
  can't reach this Mac's own `127.0.0.1` (the local llama-server, Ollama, LM Studio).
- ❗ **Order**: local → `NO_PROXY` (direct, past every proxy) → `HTTP(S)_PROXY` / `ALL_PROXY` → macOS. Same variable
  names and precedence as reqwest's own reader, so an env setup that worked before still works. ❗ A broken address in
  one is refused, ❌ never direct, and its value (a password!) never logged. GNOME's `socks://` means `socks5h://`.
- **Adding `Proxy::custom` switches reqwest's own system-proxy reader off** (`ClientBuilder::proxy`), so this closure is
  the whole decision. Calling `.proxy()` or `.no_proxy()` again on top of `client_builder()` silently changes it.
- **macOS answers via `CFNetworkCopyProxiesForURL`** (Safari's call), so the bypass list and "Exclude simple hostnames"
  match exactly. About 15 µs a lookup: no cache.
- ❗ **A PAC miss blocks the asking thread for up to 3 s** (reqwest asks synchronously), on a short-lived thread; a
  failure or timeout goes direct, as macOS does, cached 30 s, an answer 5 min.
- **The app calls `warm_up_pac()` at launch** for `api.getcmdr.com`: the cold first evaluation gets 10 s in the
  background, and a request arriving meanwhile waits for its answer.
- ❗ **The PAC `Execute…` functions are declared in `pac/platform/macos.rs`**: `objc2-cf-network` types the proxy list
  non-null, and CFNetwork passes null.
- **Windows reads `WinHttpGetIEProxyConfigForCurrentUser`** (what Edge and Chrome read), ❌ never the machine-wide
  `netsh winhttp` proxy. WPAD, then the setup script, then the manual proxy, each the fallback for the one before.
- ❗ **Windows WPAD (on by default) runs once per network in the background**, ❌ never on a request's thread; a request
  waits at most 3 s, holding no shared lock. A network change drops it and every cached PAC answer.
- ❗ **❌ Never the synchronous `WinHttpGetProxyForUrl`**: it reports a PAC's SOCKS as "no proxy" (direct). The async
  resolver keeps SOCKS and `HTTPS` typed.
- ❗ **A SOCKS proxy from macOS (the manual setting or a PAC) becomes `socks5h://`**: the proxy resolves names, as
  macOS's own stack does. An env var's `socks5://` (local DNS) vs `socks5h://` is kept as typed. FTP entries are
  skipped. CFNetwork drops a PAC's `SOCKS5` / `SOCKS4` answers; Windows 10 keeps them, and `HTTPS` as a TLS proxy.
- ❗ **Windows 26100+ drops a PAC's `SOCKS5` / `SOCKS4` too** (#1421): a direct answer from a PAC naming one is
  `Route::Refused` (`src/pac/versioned_socks.rs`). ❌ Never an unparseable proxy URL: reqwest reads it as direct.

Decision order, the CFNetwork answer's shape, PAC mechanics, and measurements: `DETAILS.md`.
