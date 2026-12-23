# cmdr-http details

## Why a crate

Every HTTP client in Cmdr (the app's api-server calls, the updater, AI, model downloads, and the WebDAV and S3 backends)
needs the same proxy behavior, and the backend crates can't depend on the app. One crate both sides depend on keeps the
routing in one place, and `clippy.toml`'s `disallowed-methods` makes it the only way in. Evidence that motivated it:
`docs/notes/proxy-and-tls-inspection-2026-10.md`.

## The decision, per destination

reqwest calls the `Proxy::custom` closure with `scheme://host[:port]` once per new connection and, for a plain-HTTP
request, once per request (to decide on proxy auth). `route::decide` answers:

1. **No host** → direct.
2. **Local host** → direct. `localhost` and `*.localhost`, `127.0.0.0/8`, `::1`, `169.254.0.0/16`, `fe80::/10`,
   `0.0.0.0` / `::`, and the IPv4-mapped forms of those. Not `*.local` and not private ranges: those are LAN hosts a
   corporate proxy may legitimately be asked to skip through the bypass list, which macOS lists by default (`*.local`,
   `169.254/16`).
3. **`NO_PROXY` matches** → direct, even when the system would proxy. Same as reqwest (hyper-util's matcher applies `no`
   to every proxy). Entries: `*`, domains (`corp.example`, `.corp.example`, `*.corp.example` all cover the domain and
   its subdomains), IPs, CIDR blocks; a `:port` suffix is ignored.
4. **`HTTPS_PROXY` / `HTTP_PROXY`** for the URL's scheme, else `ALL_PROXY` → that proxy. Uppercase wins over lowercase.
   A value without a scheme gets `http://`. Credentials in the URL are kept; reqwest's matcher turns them into a
   `Proxy-Authorization` header, or for a SOCKS URL into the SOCKS5 username/password sign-in (RFC 1929). A `socks4` /
   `socks4a` / `socks5` / `socks5h` value is passed through as typed, so `socks5://` resolves names on this Mac and
   `socks5h://` at the proxy (curl's convention, and what someone writing the variable expects).
5. **The OS** (`system::OsSystem`, per OS under `system/platform/`) → on macOS CFNetwork's verdict, on Windows the
   user's Internet settings walked as WinINet walks them (§ "The Windows answer"). Linux reads no system layer (no GNOME
   or KDE settings), so this step is direct there.

The environment is snapshotted on the first `client_builder()` call (`OnceLock`): a running process's environment
doesn't change.

## The macOS answer

`CFNetworkCopySystemProxySettings()` returns the live settings (cheap: CFNetwork caches them, 76 ns a call) and
`CFNetworkCopyProxiesForURL(url, settings)` returns an ordered list of dictionaries, each with a `kCFProxyTypeKey`.
`first_route` walks it:

- `kCFProxyTypeNone` → direct.
- `kCFProxyTypeHTTP` / `kCFProxyTypeHTTPS` → `http://host:port` (the HTTPS type is an HTTP proxy that tunnels with
  `CONNECT`, so the proxy URL's scheme stays `http`). Username and password are embedded when CFNetwork supplies both.
- `kCFProxyTypeSOCKS` → `socks5h://host:port` (port 1080 when missing), credentials embedded the same way. See § "SOCKS"
  for the version and DNS choice.
- `kCFProxyTypeAutoConfigurationURL` / `…JavaScript` → the PAC's own list for this URL, walked the same way (a PAC
  answer never names another PAC). A PAC that can't run moves on to the next entry.
- A proxy whose address makes no URL (`999.1.1.1`) → `Route::Refused`, since reqwest would read it as "no proxy" and go
  direct. The same on Windows. An env var's is left to reqwest, as its own reader would.
- FTP, or an entry missing its host → skipped, logged at debug; the next entry decides.

Credentials are percent-encoded byte by byte, never `form_urlencoded`: hyper-util percent-decodes a proxy URL's
userinfo, so a `+` standing for a space would reach the proxy as a literal `+` (`entries_test.rs`).

## The Windows answer

`WinHttpGetIEProxyConfigForCurrentUser` hands over the current user's Internet settings (Settings > Network & Internet >
Proxy, or `inetcpl.cpl`'s LAN settings): the "Automatically detect settings" flag, the setup script's URL, the manual
proxy string, and its bypass list. Edge, Chrome, and WinINet read these. ❌ Not the machine-wide WinHTTP proxy
(`netsh winhttp set proxy`): that's a service-facing setting browsers ignore, so honoring it would route Cmdr unlike
everything else on the desktop. `system/platform/ie_settings.rs` turns them into the same `Entry` list macOS's answer
is, in WinINet's (and Chromium's) order, each the fallback for the one before:

1. Auto-detect on (Windows' default) → `Entry::AutoDetect`: WPAD. The arm swaps it for the PAC URL discovery found on
   this network, or drops it, before the walk (§ "WPAD on Windows").
2. A setup script → `Entry::AutoConfigUrl`.
3. A manual proxy → for the URL's scheme: its own `scheme=` entry (`ws`/`wss` read as `http`/`https`), else an entry
   with no `scheme=` (one proxy for every scheme), else the `socks=` one, else direct. An entry whose value carries
   `socks…://` is a SOCKS proxy and one carrying `https://` a TLS proxy (`Entry::Https`), wherever it sits, as Chromium
   reads the same setting; ports default to 80, 443, and 1080; `[v6]:port` keeps its host whole. A host the bypass list
   matches goes direct: `;`- or space-separated patterns with `*` wildcards (`*.corp.test`, `10.*`), optionally scoped
   to a `scheme://` or a `:port`, case-insensitive, and `<local>` for any dotless host name (never an IP literal). An
   IPv6 literal matches bare or bracketed, in any spelling of the same address (`[fd00::1]:8080` for a port).
   `<-loopback>` and the rest of the `<…>` forms are skipped: loopback goes direct before the system is asked.

No credentials ever come from Windows' settings (§ "Known limits" for a proxy that wants a sign-in). The read costs
under 2 ms (101 reads in 0.19 s on the 2-core builder, Windows 10 22H2, `windows_test.rs`, 2026-11-19), small beside a
new connection's TCP and TLS, so it has no cache and a settings change applies to the next connection.

### WPAD on Windows

"Automatically detect settings" is on by default, so nearly every Windows user has WPAD in their list, unlike macOS,
where discovery is off by default. Discovery (DHCP, then DNS for `wpad`, then fetching the script) can take seconds, or
hang on a server that accepts and never answers, so it never runs on a request's thread (`system/platform/wpad.rs`, the
Windows arm in `windows.rs`):

- **Once per network, in the background.** The first ask on a network starts a `cmdr-http-wpad` thread:
  `WinHttpDetectAutoProxyConfigUrl` finds the PAC URL, then one evaluation with the warm-up's budget fetches the script.
  After that, WinHTTP's service holds the script, so each host's own evaluation is a cache-speed call. A URL that can't
  be fetched or run counts as no WPAD. The launch warm-up (`warm_up_pac`) is the usual first ask.
- **A bounded wait, no shared lock.** An ask waits for a discovery in flight at most `pac::TIMEOUT` (3 s), on a condvar
  that holds nothing another host needs; past it, that request skips WPAD and walks on (setup script, manual proxy,
  direct). Asks arriving together share the one discovery.
- **"No WPAD" stands for `RETRY_AFTER` (60 s)**, then the next ask reruns discovery in the background without waiting
  for it, so a WPAD server that came up late is found.
- **A network change starts over.** `windows_network.rs` subscribes once to `NotifyUnicastIpAddressChange` (Windows
  calls back on every address added or removed; nothing polls) and bumps `network_generation()`. WPAD's state and the
  whole PAC answer cache (`OsPac`, keyed on that number) are dropped, and an answer worked out across a change is handed
  to its asker but never cached. Before this, WPAD's cache key was the same on every network, so a laptop leaving the
  office could keep dialing the office proxy for up to `ANSWER_TTL`. On macOS the number never moves (§ "Known limits").

Measured on the 2-core builder (Windows 10 22H2, its real settings, no WPAD server on its network,
`windows_test.rs::measure_launch_routing`, 2026-11-19): the before and after are in
`docs/notes/windows-port/build-progress.md`, its task 46 review entry.

## SOCKS

reqwest's `socks` feature (no extra crate: the SOCKS client is hyper-util's, already in the graph) lets the closure
answer with a `socks…://` URL. Sources:

- **Env var**: any of the four SOCKS schemes, as typed (above).
- **macOS "SOCKS proxy" setting**: CFNetwork lists it after an HTTP(S) proxy for the same scheme, so with both set,
  `https` goes to the HTTPS proxy and plain `http` (with no HTTP proxy) to SOCKS (`system_test.rs`).
- **PAC on macOS**: CFNetwork's PAC parser knows `SOCKS host:port` (any case) and drops `SOCKS5` and `SOCKS4` from the
  list entirely, as it does `HTTPS` (verified on macOS 27.0,
  `pac_test.rs::cfnetwork_drops_the_versioned_socks_keywords`, 2026-10-08). Cmdr only sees the parsed list, so it
  ignores those words exactly as Safari does.
- **PAC on Windows**: WinHTTP's resolver reports every SOCKS keyword as its SOCKS scheme, a versioned one with the
  version left in front of the host (`SOCKS5 s.test:1080` → host `"5 s.test"`), and `HTTPS host:port` as its HTTPS
  scheme (verified on Windows 10 22H2, mami, `pac/platform/windows_test.rs`, 2026-11-19). `ie_settings::pac_proxy_entry`
  reads them back: `SOCKS` and `SOCKS5` → `socks5h://`, `SOCKS4` → `socks4a://` (the proxy resolving names, for the
  reason below), `HTTPS` → an `https://` proxy, spoken to over TLS
  (`lib_test.rs::a_system_https_proxy_is_spoken_to_over_tls`). ❌ Never direct, never plain HTTP to a TLS port; anything
  unreadable is `Entry::Unsupported`, skipped like FTP. Build 26100 (Windows Server 2025, the hosted CI runner, and
  likely Windows 11 24H2) drops `SOCKS5` and `SOCKS4` from the list instead, as CFNetwork does (CI runs 45158786958 and
  45204801821, 2026-11-23): `SOCKS5 s.test:1081; DIRECT` answers `DIRECT` alone, `SOCKS4 s.test:1082` an empty list.
  There Cmdr runs the PAC itself (§ "Dropped versioned SOCKS on Windows").

### Dropped versioned SOCKS on Windows

On build 26100+ (`DROPS_VERSIONED_SOCKS`, read from `RtlGetVersion`; an unreadable build counts as dropping), WinHTTP's
"direct" may be a dropped SOCKS answer, and no WinHTTP call returns the PAC's raw string (WinINet's `jsproxy.dll`
`InternetGetProxyInfo` did, and is unsupported as of Windows 11: Microsoft Learn, 2026-12-08). So Cmdr reads the PAC's
text itself and decides by it (`src/pac/versioned_socks.rs`, pure; `own_runner/script_source.rs` drives it):

| The PAC's text              | Whose answer                    | When that has none                                     |
| --------------------------- | ------------------------------- | ------------------------------------------------------ |
| mentions SOCKS, in any case | Cmdr's own run of it (#1813)    | a proxy WinHTTP leads with, else `Refused`             |
| never mentions it           | WinHTTP's                       | the next setting, as for any PAC that can't run        |
| couldn't be read            | WinHTTP's, a direct one refused | the next setting: the PAC is out of reach for everyone |

- **`Entry::Refused`** becomes `Route::Refused`, which hands reqwest `REFUSED_PROXY` (`http://127.0.0.1:0`): the connect
  fails at once on this machine, and the warning says why. A refusal is cached as briefly as a failure (30 s).
- ❗ **Why not an unparseable URL for the refusal**: reqwest's `Proxy::custom` reads a proxy URL it can't parse as "no
  proxy", which is direct (reqwest 0.13.5 `Custom::call`, `.and_then(|result| result.ok())`).
- **The text is fetched direct** (as WinHTTP's own fetch goes) and kept per URL for 5 minutes, a failed fetch for 30
  seconds, both dropped on a network change. A refetch that fails leaves the last text standing. The first fetch runs
  beside WinHTTP's evaluation, each with the whole budget: a slow PAC server costs WinHTTP nothing, and a script that
  hangs WinHTTP is still read, so it's refused where WinHTTP's timeout alone would have gone direct.
- **An evaluation that never comes back** (`pac::evaluate_on_own_thread`'s outer wait) asks `after_overrun`: refused
  when the kept text names SOCKS.
- **Known gap**: a script that spells the word in pieces (`"SOC" + "KS5 "`) or escapes isn't seen as naming it, so
  WinHTTP's answer stands.
- **A PAC server that wants the Windows sign-in** can't be read by Cmdr, only by WinHTTP, so its direct hosts are
  refused on these builds.
- `pac/platform/windows_test.rs`'s `winhttp_keeps_versioned_socks_or_drops_it_from_26100_on` pins each build's behavior,
  so a WinHTTP change either way turns CI red.

### Cmdr's own PAC runner

`pac/platform/own_runner/`, linked into Windows builds only (`Cargo.toml`; a dev-dependency elsewhere, so every OS's
tests run it, and on Linux it also stands in for the OS runner under `pac_test.rs`). One run is one fresh engine on a
thread of its own: load the script, call `FindProxyForURL(url, host)`, read the list (`answer.rs`).

- **Limits**, none of which a script can catch: the evaluation's own budget (3 s, 10 s for the warm-up), a 64 MiB heap,
  1 MiB of script stack, and 20 distinct lookups (Chromium's cap). A helper's text argument is capped at 4 KiB, which
  bounds `shExpMatch`'s work, the one loop the engine can't interrupt. The asking thread stops waiting 250 ms past the
  budget even if the engine has a bug.
- **In reach**: the language, the PAC helpers, and an `alert` that does nothing. No files, network, process, timers, or
  module loader. `dnsResolve`, `isResolvable`, and `isInNet` look names up (each once a run, on a thread of its own,
  since the OS's resolver can't be cancelled); `myIpAddress` reads the route's local address off an unconnected UDP
  socket, which sends nothing.
- **Helpers answer as browsers' do** (`helpers.rs`, `calendar.rs`): host names compare case-sensitively, ranges include
  both ends, and a range that runs backward wraps. A call with arguments that make no sense throws.
- ❗ **Every doubt is a `Failure`, ❌ never "direct"**: a script that breaks or runs out, an answer that isn't a string,
  an empty list, and a `DIRECT` behind an entry Cmdr can't read (`SOCKS5 bad:port; DIRECT` meant the proxy). `null` is
  the format's own spelling of `DIRECT`. A lookup that failed for being too slow or one too many fails the run even if
  the script swallowed the error.
- **`FindProxyForURLEx`** (Microsoft's IPv6 variant, with helpers of its own) isn't supported: a PAC that has one is a
  failed run, since Windows would ask that function first.

#### The engine

**Decision: sandbolt 0.3.1, without its default features** (no `Intl`). It was the only candidate that stopped every
hostile script in time and in memory. Measured on Linux x86-64, 1 s deadline, 64 MiB cap where the engine has one; 20
scripts: endless loops (caught ones too), endless recursion in calls and in source, regex backtracking, runaway strings,
arrays, objects, buffers, and BigInts, and built-ins over huge array-likes. Size is the growth of a minimal stripped
release `.exe` with thin LTO (`x86_64-pc-windows-gnu`, 2026-12-23):

| Engine              | Stopped | Failed how                                                      | `unsafe`                   | Size (gzipped)   | Crates | License          | Upkeep (crates.io)                       |
| ------------------- | ------- | --------------------------------------------------------------- | -------------------------- | ---------------- | ------ | ---------------- | ---------------------------------------- |
| sandbolt 0.3.1      | 20 / 20 |                                                                 | none (`deny(unsafe_code)`) | 4.9 MB (2.0 MB)  | 9      | MIT              | since 2026-11, 5 releases, 331 downloads |
| rquickjs 0.15.0     | 17 / 20 | `join`, `sort`, `indexOf` run on past the deadline              | QuickJS-ng in C, plus FFI  | 1.4 MB (0.7 MB)  | 17     | MIT              | since 2020, 6.5 M downloads in 90 days   |
| quickjs-oxide 0.5.0 | 14 / 20 | regexes and built-ins run on; one abort, one 481 MB string      | none                       | 2.9 MB (1.4 MB)  | 9      | MIT              | since 2026-10, 598 downloads             |
| viperjs 0.3.0       | 10 / 20 | regexes, built-ins, and BigInts run on; strings pass its cap    | none                       | 2.4 MB (1.0 MB)  | 1      | MIT or Apache    | since 2026-08, 115 downloads             |
| boa_engine 0.22.0   | 4 / 20  | no memory limit (aborts the app), nothing interrupts a built-in | 293 uses                   | 10.8 MB (3.8 MB) | 135    | MIT or Unlicense | since 2022, 3.7 M downloads in 90 days   |

- Another 53 scripts aimed at sandbolt alone (promises, proxies, sorts, `normalize`, `JSON`, big sources, GC thrash) all
  stopped too, at worst 26 ms late and at 86 MB of process memory, 12 of them the process's own.
- In a `cmdr-http` probe the whole change weighs 5.1 MB, 2.1 MB gzipped. `opt-level = "z"` for the engine's crates would
  take back 1.7 MB (0.7 MB).
- One run costs about 1 ms, engine start included.
- **The price is its youth.** It's a month old, by one organization, and barely used. What bounds that: no `unsafe`, no
  build script, no proc macro, no dependency, and on Windows no file or environment access (read in its source: only the
  Unix time zone reader touches either, and Cmdr sets the zone). So a bug in it is a wrong answer or a caught panic, not
  memory corruption.
- **PAC crates**: `proxyres` and `proxy-watch` run rquickjs, `proxyparser` an old Boa next to `chrono`, and `rama-pac`
  brings the rama stack. Each also fetches, discovers, or decides more than Cmdr needs, so only the helpers would be
  saved, 200 lines.
- ❗ **Before a bump**: rerun `own_runner_test.rs`'s hostile cells, check the crates still say `deny(unsafe_code)` with
  no build script, and look for new file, network, or environment access.

**Decision: SOCKS5 with remote DNS (`socks5h`) for anything macOS hands over.** CFNetwork's SOCKS entry names no
version, and macOS's own stack speaks SOCKS5 to it. Remote resolution because a network that forces traffic through
SOCKS often can't resolve outside names locally, and a local lookup would show the network's DNS every host Cmdr talks
to. It's also what macOS does: with the SOCKS setting on, both Cmdr and a `URLSession` request reached the test proxy as
a name, not an IP (macOS 27.0, a logging SOCKS5 server, 2026-10-08). A SOCKS4-only server won't work from the macOS
setting; env `socks4://` does.

**Credentials**: an env URL's `user:password@` signs in (verified end to end, wrong credentials fail with
`SOCKS error: credentials not accepted`). From the macOS setting, they're used when CFNetwork's entry carries both
username and password; not verified, since that needs a keychain item.

- An exhausted list → direct.

When a PAC file is configured, the list is `[AutoConfigurationURL, None]`: CFNetwork appends its own DIRECT fallback
(verified on macOS 27.0, `system_test.rs::a_pac_setting_surfaces_as_its_url`, 2026-10-06). So a PAC that can't be
fetched, throws, or times out ends in direct, which is what macOS does too.

**WPAD needs nothing of its own.** With "Auto proxy discovery" on, the live settings carry
`ProxyAutoConfigURLString = http://wpad/wpad.dat` (DNS discovery) and the list is the same PAC entry (verified on macOS
27.0 by turning discovery on and printing `entries_for` over `CFNetworkCopySystemProxySettings()`, 2026-10-06).

Cost: about 15 µs per lookup in a release build, almost all of it `CFNetworkCopyProxiesForURL` (macOS 27.0, M3 MacBook
Pro, 1,000 lookups of `https://api.getcmdr.com`, 2026-10-06). That's noise next to a connection, so the static path has
no cache.

## PAC evaluation

`pac/` is shared by macOS and Windows; only what's under `pac/platform/` differs. On macOS,
`CFNetworkExecuteProxyAutoConfigurationURL` (or `…Script` for an inline one) fetches the file itself and answers through
a callback on a run loop. On Windows, WinHTTP's asynchronous resolver (`WinHttpGetProxyForUrlEx`) runs a PAC URL (in the
WinHTTP Web Proxy Auto-Discovery service, which caches the script too), first without the Windows sign-in and again with
it only on `ERROR_WINHTTP_LOGIN_FAILURE`, as Microsoft advises. It answers typed entries through a status callback
(`pac/platform/windows.rs` routes each to its waiting thread by resolver handle), and closing the resolver cancels the
evaluation at once. ❌ Not the older synchronous `WinHttpGetProxyForUrl`: it reported a PAC's `SOCKS` answer as "no
proxy" (Cmdr would have gone direct) and dropped the trailing `DIRECT` (both verified on Windows 10 22H2, mami, a
loopback PAC server, 2026-11-19). reqwest's closure is synchronous, so `OsPac::evaluate`:

1. Checks the cache, keyed by the PAC source and `scheme://host[:port]` (reqwest never passes a path, so a rule on the
   path sees `/`), and by the network (`system::platform::network_generation`, which only Windows moves: § "WPAD on
   Windows").
2. Takes the one evaluation turn, then checks again: a burst of first connections to one host (an S3 upload's parts)
   waits for one answer instead of running the PAC N times.
3. Spawns `cmdr-http-pac`, a short-lived thread that runs the OS's `execute`. On macOS that adds the source to the
   thread's own run loop in a private mode and runs that mode until the callback fills a stack slot or `TIMEOUT` (3 s)
   passes, then invalidates the source so the callback can't fire into a dead frame; on Windows it waits for the
   resolver's callback at most `TIMEOUT`, then closes the resolver, which cancels it (a PAC server that accepts and
   stalls costs that budget and no more). The asking thread waits on a channel for at most `TIMEOUT` + 1 s.
4. Caches the answer for 5 minutes, or a failure for 30 seconds (a dead PAC host costs one timeout per host per half
   minute), capped at 256 entries.

A thread per miss, not a long-lived run-loop thread: misses are rare (one per host per five minutes), and a fresh thread
needs no cross-thread wakeup source and holds nothing while idle.

One evaluation can make CFNetwork fetch the PAC more than once (three connections per evaluation on macOS 27.0), a late
one can land after the answer is back, and CFNetwork keeps the fetched file, so a changed PAC doesn't show in its next
answer either (verified on macOS 27.0, by switching the served script mid-test, 2026-10-25). So neither the server's
hits nor the answers tell a cache hit from a miss: `pac/pac_test.rs::an_answer_is_cached_per_host` reads `OsPac`'s
test-only `evaluations` count.

Two of those connections are TLS: for an `http://` PAC URL, CFNetwork sends a TLS ClientHello on two connections first,
and only the third asks `GET /proxy.pac` in plain HTTP (verified on macOS 27.0, a loopback server logging each
connection's first bytes, 2026-10-29). A process's FIRST evaluation is the slow one: 0.2–2 s on a busy Mac, then about 1
ms for the next host (same probe). A nextest process pays that cold start every time, which is why answer-expecting
cells take the test-only `ANSWER_BUDGET` (#754).

### Launch warm-up

Left alone, a PAC on a loaded Mac could miss `TIMEOUT` on that cold first evaluation and send the launch's first
requests direct for `FAILURE_TTL`, past a proxy that should have covered them (#810). So the app calls
`warm_up_pac("https://api.getcmdr.com")` right after the logger starts:

- A `cmdr-http-pac-warm-up` thread runs `route::decide` for that URL with `pac::WarmingSystem` over the OS arm's
  `route_with`, which is the OS route with the PAC miss given `WARM_UP_TIMEOUT` (10 s) through `OsPac::with_budget`.
  Same cache, same turn: only the budget differs. No PAC, a local host, or an env var deciding first → nothing runs, at
  the cost of one 15 µs lookup.
- **A request arriving meanwhile joins it**: it blocks on the turn, then reads the cached answer, so it can wait up to
  `WARM_UP_TIMEOUT` + 1 s instead of `TIMEOUT` + 1 s, once, and only while the PAC is genuinely slow
  (`pac/pac_test.rs::a_request_during_the_warm_up_joins_it`).
- **The URL is reduced to `scheme://host[:port]`** (`as_asked`), the exact form reqwest's `Proxy::custom` asks with
  (reqwest 0.13.5 `Custom::call`), or the warm-up would fill a cache key no request reads
  (`lib_test.rs::the_pac_warm_up_asks_about_a_url_exactly_as_reqwest_does`).
- A warm-up that fails is cached as any failure (`FAILURE_TTL`): a PAC that can't answer in 10 s wouldn't in 3 either.
- Other hosts gain too: the cold cost is per process, so their first evaluation is the warm ~1 ms one.

**Unverified: whether sleep/wake or a network change makes the next evaluation cold again.** Plausible for a network
change (CFNetwork likely drops the fetched PAC file and refetches, TLS attempts included), less so for wake. Not probed:
it needs a real Wi-Fi switch or sleep cycle with the loopback probe above, timing the first evaluation after. If it
turns out cold, warm up again on `NSWorkspaceDidWakeNotification` and on a `SCDynamicStore` network-change key. Until
then, the worst case after such an event is one host going direct for `FAILURE_TTL`.

❗ The two `Execute…` functions are declared in `pac/platform/macos.rs` with raw pointers rather than taken from
`objc2-cf-network` 0.3.2: its `CFProxyAutoConfigurationResultCallback` types the proxy list as `NonNull`, and CFNetwork
passes null when the PAC fails, which would be undefined behavior in a `NonNull` parameter.

## Known limits

Decided, not missed:

- **No failover when the chosen proxy is down.** `first_route` hands reqwest the first usable entry only, on every OS,
  so with a PAC's `PROXY a; PROXY b; DIRECT` and `a` unreachable, the request fails where a browser would try `b`, then
  direct. reqwest's `Proxy::custom` answers one proxy per connection, and retrying a request on another route belongs to
  the caller, which can't tell a dead proxy from a dead origin.
- **No proxy sign-in beyond Basic credentials in a URL.** A proxy that answers 407 wanting Windows' sign-in (NTLM or
  Negotiate, common on corporate networks) refuses the tunnel: reqwest doesn't speak either, so the request fails at
  once with reqwest's proxy error (no hang), as it would from any non-Windows client. Cmdr's license, update, telemetry,
  and crash-report requests report that like any other unreachable server.
- **macOS keeps a PAC answer up to `ANSWER_TTL` across a network change when every network serves the same PAC URL.**
  Windows follows changes (§ "WPAD on Windows"); macOS's arm doesn't subscribe, since a network whose PAC differs
  (CFNetwork's discovered URL is part of the key) already misses the old answers.

## Testing

- `route_test.rs` / `env_test.rs`: the pure decision, with the environment injected (`EnvProxies::from_vars`) and a fake
  system layer. ❌ Never `std::env::set_var` in a test: the runner is parallel.
- `system/platform/macos_test.rs`: the real CFNetwork call on macOS against a settings dictionary the test builds
  (`settings`), so it never reads or changes this Mac's own settings.
- `pac/pac_test.rs`: real PAC evaluation by the OS's runner (macOS and Windows) against a PAC file served from loopback
  (`pac/test_server.rs`): the cache, the budgets and the warm-up, an unreachable PAC host, and one that never answers.
  On Linux, Cmdr's own runner is the one they drive. `pac/platform/macos_test.rs`: CFNetwork's own cells (inline
  scripts, its SOCKS keywords, a broken script).
- `pac/versioned_socks_test.rs` and `pac/platform/own_runner/`'s tests: which answer stands, every PAC answer and
  helper, the hostile scripts, and the script's fetch and cache, on every OS, with WinHTTP played by a closure.
- `system/platform/ie_settings_test.rs`: Windows' settings rules on every OS. `system/platform/windows_test.rs`: the
  real settings read on Windows, which reads and never changes the machine's settings.
- `lib_test.rs`: the built client end to end, with a fake proxy and origin on loopback, and a fake SOCKS5 server that
  records the sign-in and whether it got a name or an IP.
- Against the real system settings: `docs/notes/proxy-and-tls-inspection-2026-10.md` § "After the fixes" (a probe on
  this crate, the Wi-Fi proxy set to a manual proxy, a bypass list, and a PAC file in turn).
