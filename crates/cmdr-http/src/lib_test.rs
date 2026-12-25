//! The built client end to end: a fake proxy and a fake origin on loopback, and which one each
//! request reaches.

use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;

/// A one-route system layer, so the test doesn't depend on this Mac's settings.
struct FixedSystem(Route);

impl SystemProxies for FixedSystem {
    fn route(&self, _url: &Url) -> Route {
        self.0.clone()
    }
}

/// An HTTP/1.1 server on `127.0.0.1` that answers every request with `name` as the body and
/// records each request line.
async fn server(name: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a loopback port");
    let address = listener.local_addr().expect("a bound address");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let log = log.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && socket.read(&mut byte).await.unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let line = String::from_utf8_lossy(&head)
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_string();
                log.lock().expect("an unpoisoned test log").push(line);
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{name}",
                    name.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    (format!("http://{address}"), seen)
}

/// One SOCKS5 `CONNECT` the fake proxy saw.
#[derive(Debug, PartialEq, Eq)]
struct SocksAsk {
    /// The RFC 1929 username and password, when the client signed in.
    credentials: Option<(String, String)>,
    /// `name host:port` when the client sent a name for the proxy to resolve, `ip addr:port`
    /// when it resolved the name itself.
    target: String,
}

async fn read_exact<const N: usize>(socket: &mut tokio::net::TcpStream) -> std::io::Result<[u8; N]> {
    let mut bytes = [0u8; N];
    socket.read_exact(&mut bytes).await?;
    Ok(bytes)
}

async fn read_string(socket: &mut tokio::net::TcpStream) -> std::io::Result<String> {
    let [len] = read_exact::<1>(socket).await?;
    let mut bytes = vec![0u8; usize::from(len)];
    socket.read_exact(&mut bytes).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The SOCKS5 handshake (RFC 1928, with RFC 1929 sign-in when offered), up to the `CONNECT`.
async fn socks5_handshake(socket: &mut tokio::net::TcpStream) -> std::io::Result<SocksAsk> {
    let [_version, count] = read_exact::<2>(socket).await?;
    let mut methods = vec![0u8; usize::from(count)];
    socket.read_exact(&mut methods).await?;
    let sign_in = methods.contains(&2);
    socket.write_all(&[5, if sign_in { 2 } else { 0 }]).await?;
    let credentials = if sign_in {
        let [_auth_version] = read_exact::<1>(socket).await?;
        let user = read_string(socket).await?;
        let password = read_string(socket).await?;
        socket.write_all(&[1, 0]).await?;
        Some((user, password))
    } else {
        None
    };
    let [_version, _command, _reserved, kind] = read_exact::<4>(socket).await?;
    let host = match kind {
        1 => format!("ip {}", std::net::Ipv4Addr::from(read_exact::<4>(socket).await?)),
        3 => format!("name {}", read_string(socket).await?),
        _ => format!("ip [{}]", std::net::Ipv6Addr::from(read_exact::<16>(socket).await?)),
    };
    let port = u16::from_be_bytes(read_exact::<2>(socket).await?);
    socket.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    Ok(SocksAsk {
        credentials,
        target: format!("{host}:{port}"),
    })
}

/// A SOCKS5 proxy on `127.0.0.1` that records each `CONNECT` and then answers the tunneled HTTP
/// request itself with `via socks`, standing in for the origin.
async fn socks_server() -> (String, Arc<Mutex<Vec<SocksAsk>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a loopback port");
    let address = listener.local_addr().expect("a bound address");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let log = log.clone();
            tokio::spawn(async move {
                let Ok(ask) = socks5_handshake(&mut socket).await else {
                    return;
                };
                log.lock().expect("an unpoisoned test log").push(ask);
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && socket.read(&mut byte).await.unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let body = "via socks";
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    (address.to_string(), seen)
}

fn env(vars: &[(&str, &str)]) -> Arc<EnvProxies> {
    Arc::new(EnvProxies::from_vars(|name| {
        vars.iter().find(|(n, _)| *n == name).map(|(_, v)| v.into())
    }))
}

async fn body(client: &reqwest::Client, url: &str) -> Result<String, reqwest::Error> {
    client.get(url).send().await?.text().await
}

#[tokio::test]
async fn loopback_goes_direct_even_with_a_proxy_set() {
    let (proxy, proxy_seen) = server("proxy").await;
    let (origin, _) = server("origin").await;
    let client = builder_with(
        env(&[("HTTP_PROXY", &proxy)]),
        Arc::new(FixedSystem(Route::Proxy(proxy.clone()))),
    )
    .build()
    .expect("a client");

    assert_eq!(
        body(&client, &format!("{origin}/health"))
            .await
            .expect("a direct answer"),
        "origin"
    );
    assert!(proxy_seen.lock().expect("an unpoisoned test log").is_empty());
}

#[tokio::test]
async fn other_hosts_go_through_the_environment_proxy() {
    let (proxy, proxy_seen) = server("proxy").await;
    let client = builder_with(env(&[("HTTP_PROXY", &proxy)]), Arc::new(FixedSystem(Route::Direct)))
        .build()
        .expect("a client");

    assert_eq!(
        body(&client, "http://cmdr.invalid/x")
            .await
            .expect("the proxy's answer"),
        "proxy"
    );
    assert_eq!(
        *proxy_seen.lock().expect("an unpoisoned test log"),
        ["GET http://cmdr.invalid/x HTTP/1.1"]
    );
}

#[tokio::test]
async fn the_system_proxy_carries_what_the_environment_leaves() {
    let (proxy, proxy_seen) = server("proxy").await;
    let client = builder_with(env(&[]), Arc::new(FixedSystem(Route::Proxy(proxy.clone()))))
        .build()
        .expect("a client");

    assert_eq!(
        body(&client, "http://cmdr.invalid/y")
            .await
            .expect("the proxy's answer"),
        "proxy"
    );
    assert_eq!(
        *proxy_seen.lock().expect("an unpoisoned test log"),
        ["GET http://cmdr.invalid/y HTTP/1.1"]
    );
}

#[tokio::test]
async fn a_system_socks_proxy_carries_the_request_and_resolves_the_name() {
    let (socks, seen) = socks_server().await;
    let client = builder_with(
        env(&[]),
        Arc::new(FixedSystem(Route::Proxy(format!("socks5h://{socks}")))),
    )
    .build()
    .expect("a client");

    // `.invalid` never resolves locally, so an answer at all means the proxy got the name.
    assert_eq!(
        body(&client, "http://cmdr.invalid/s")
            .await
            .expect("the answer through the tunnel"),
        "via socks"
    );
    assert_eq!(
        *seen.lock().expect("an unpoisoned test log"),
        [SocksAsk {
            credentials: None,
            target: "name cmdr.invalid:80".into(),
        }]
    );
}

#[tokio::test]
async fn an_environment_socks_proxy_signs_in_with_its_credentials() {
    let (socks, seen) = socks_server().await;
    let client = builder_with(
        env(&[("ALL_PROXY", &format!("socks5h://test_user_1:p%40ss%20word@{socks}"))]),
        Arc::new(FixedSystem(Route::Direct)),
    )
    .build()
    .expect("a client");

    assert_eq!(
        body(&client, "http://cmdr.invalid/t")
            .await
            .expect("the answer through the tunnel"),
        "via socks"
    );
    assert_eq!(
        *seen.lock().expect("an unpoisoned test log"),
        [SocksAsk {
            credentials: Some(("test_user_1".into(), "p@ss word".into())),
            target: "name cmdr.invalid:80".into(),
        }]
    );
}

/// The address GNOME Terminal exports, trailing slash and all, reaches a SOCKS5 server with the name
/// unresolved. ❌ Never direct, which is what reqwest alone makes of `socks://`.
#[tokio::test]
async fn gnomes_socks_variable_carries_the_request_and_resolves_the_name() {
    let (socks, seen) = socks_server().await;
    let client = builder_with(
        env(&[("ALL_PROXY", &format!("socks://{socks}/"))]),
        Arc::new(FixedSystem(Route::Direct)),
    )
    .build()
    .expect("a client");

    assert_eq!(
        body(&client, "http://cmdr.invalid/g")
            .await
            .expect("the answer through the tunnel"),
        "via socks"
    );
    assert_eq!(
        *seen.lock().expect("an unpoisoned test log"),
        [SocksAsk {
            credentials: None,
            target: "name cmdr.invalid:80".into(),
        }]
    );
}

/// ❗ The other half of refusing: what the check in `entries.rs` lets through, reqwest takes. Every
/// printable character in a password either reaches the proxy or is refused, ❌ never goes direct.
#[tokio::test]
async fn no_character_in_an_environment_password_makes_reqwest_go_direct() {
    let example = Url::parse("http://example.com").expect("a valid test URL");
    let (proxy, _) = server("proxy").await;
    let address = proxy.trim_start_matches("http://");
    let (mut carried, mut refused) = (String::new(), String::new());
    for character in (' '..='~').chain(['ä', '€']) {
        let value = format!("http://test_user_1:p{character}s@{address}");
        let env = env(&[("HTTP_PROXY", &value)]);
        if matches!(
            route::decide(&example, &env, &FixedSystem(Route::Direct)),
            Route::Refused(_)
        ) {
            refused.push(character);
            continue;
        }
        let client = builder_with(env, Arc::new(FixedSystem(Route::Direct)))
            .build()
            .expect("a client");
        // `.invalid` never resolves, so an answer at all came from the proxy.
        let answer = body(&client, "http://cmdr.invalid/p").await;
        assert_eq!(
            answer.expect("the proxy's answer"),
            "proxy",
            "{character:?} went direct"
        );
        carried.push(character);
    }
    assert_eq!(refused, "#/?\\");
    assert_eq!(carried.chars().count(), 93);
}

#[tokio::test]
async fn no_proxy_sends_a_host_direct_past_both_proxies() {
    let (proxy, proxy_seen) = server("proxy").await;
    let client = builder_with(
        env(&[("HTTP_PROXY", &proxy), ("NO_PROXY", "cmdr.invalid")]),
        Arc::new(FixedSystem(Route::Proxy(proxy.clone()))),
    )
    .build()
    .expect("a client");

    // Direct to a `.invalid` host can't resolve, which is the point: it never reached the proxy.
    assert!(body(&client, "http://cmdr.invalid/z").await.is_err());
    assert!(proxy_seen.lock().expect("an unpoisoned test log").is_empty());
}

/// An `https://` route (a PAC's `HTTPS host:port`, on Windows) reaches the proxy as TLS: the first
/// byte reqwest sends it is a TLS record header (`0x16`, a handshake), ❌ never a plain `GET` or
/// `CONNECT` line that would hand a TLS port the request in the clear.
#[tokio::test]
async fn a_system_https_proxy_is_spoken_to_over_tls() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a loopback port");
    let proxy = format!("https://{}", listener.local_addr().expect("a bound address"));
    let client = builder_with(env(&[]), Arc::new(FixedSystem(Route::Proxy(proxy))))
        .build()
        .expect("a client");
    let request = tokio::spawn(async move { body(&client, "http://cmdr.invalid/tls").await });
    let (mut socket, _) = listener.accept().await.expect("reqwest dials the proxy");
    let first = read_exact::<1>(&mut socket).await.expect("a first byte");
    assert_eq!(first, [0x16], "a TLS handshake record, not {:?}", char::from(first[0]));
    // The fake proxy speaks no TLS, so the request itself fails; only its first byte mattered.
    drop(socket);
    assert!(request.await.expect("the request task").is_err());
}

/// A proxy that wants Windows' sign-in (NTLM or Negotiate, which reqwest doesn't speak) refuses
/// the tunnel, and the request fails at once with reqwest's error: no hang, no retry loop
/// (`DETAILS.md` § "Known limits").
#[tokio::test]
async fn a_proxy_wanting_ntlm_fails_the_request_at_once() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a loopback port");
    let proxy = format!("http://{}", listener.local_addr().expect("a bound address"));
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && socket.read(&mut byte).await.unwrap_or(0) == 1 {
                head.push(byte[0]);
            }
            let _ = socket
                .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: NTLM\r\nProxy-Authenticate: Negotiate\r\nContent-Length: 0\r\n\r\n")
                .await;
        }
    });
    let client = builder_with(env(&[]), Arc::new(FixedSystem(Route::Proxy(proxy))))
        .build()
        .expect("a client");
    let answer = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        body(&client, "https://cmdr.invalid/license"),
    )
    .await
    .expect("an answer well inside 10 s, not a hang");
    assert!(answer.is_err(), "{answer:?}");
}

/// A refused route hands reqwest a proxy, ❌ never "no proxy" (direct): the guard against going
/// around a proxy the user configured (#1421).
#[test]
fn a_refused_route_is_never_direct() {
    assert_eq!(
        proxy_for(Route::Refused(Refusal::DroppedVersionedSocks)),
        Some(REFUSED_PROXY.to_string())
    );
    assert!(
        Url::parse(REFUSED_PROXY).is_ok(),
        "a bad proxy URL would make reqwest go direct"
    );
}

/// A refused route fails the request at once, on this machine: nothing reaches the network.
#[tokio::test]
async fn a_refused_route_fails_the_request_at_once() {
    let client = builder_with(
        env(&[]),
        Arc::new(FixedSystem(Route::Refused(Refusal::DroppedVersionedSocks))),
    )
    .build()
    .expect("a client");
    // TEST-NET-1: unroutable, so a request that went direct would hang, not fail at once.
    let answer = tokio::time::timeout(std::time::Duration::from_secs(5), body(&client, "http://192.0.2.1/x"))
        .await
        .expect("an answer well inside 5 s");
    let error = answer.expect_err("a refused route can't carry the request");
    assert!(error.is_connect(), "{error:?}");
}

/// A system layer that walks one configured entry, the way every OS's does.
struct EntrySystem(entries::Entry);

impl SystemProxies for EntrySystem {
    fn route(&self, url: &Url) -> Route {
        entries::first_route(std::slice::from_ref(&self.0), url, &NoPac)
    }
}

struct NoPac;

impl entries::Pac for NoPac {
    fn evaluate(&self, _source: &entries::PacSource, _url: &Url) -> Option<Vec<entries::Entry>> {
        None
    }
}

/// Knows `origin.test` and no other name, so a proxy's name that's fine after all (`prøxy.test` over
/// HTTP, as punycode) fails at once, ❌ never on how long this network's DNS takes to say no.
struct OnlyTheOrigin(std::net::SocketAddr);

impl reqwest::dns::Resolve for OnlyTheOrigin {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let known = (name.as_str() == "origin.test").then_some(self.0);
        Box::pin(async move {
            let address = known.ok_or("no such host")?;
            Ok(Box::new(std::iter::once(address)) as reqwest::dns::Addrs)
        })
    }
}

/// ❗ Through reqwest itself, which parses a proxy URL twice, the second time more strictly
/// (hyper-util, as an `http::Uri`), and goes direct where either parse fails.
#[tokio::test]
async fn a_proxy_address_reqwest_cant_use_never_goes_direct() {
    let (origin, seen) = server("origin").await;
    let address: std::net::SocketAddr = origin
        .strip_prefix("http://")
        .and_then(|a| a.parse().ok())
        .expect("an address");
    let url = format!("http://origin.test:{}/x", address.port());
    let client_through = |entry| {
        builder_with(env(&[]), Arc::new(EntrySystem(entry)))
            .dns_resolver(Arc::new(OnlyTheOrigin(address)))
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .expect("a client")
    };
    // The control: a request that does go direct reaches the origin.
    let direct = body(&client_through(entries::Entry::Direct), &url).await;
    assert_eq!(direct.expect("a direct answer"), "origin");
    seen.lock().expect("an unpoisoned test log").clear();
    let client_from = |variable, value| {
        builder_with(env(&[(variable, value)]), Arc::new(FixedSystem(Route::Direct)))
            .dns_resolver(Arc::new(OnlyTheOrigin(address)))
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .expect("a client")
    };
    for value in [
        "http://999.1.1.1:9",
        "proxy.test:notaport",
        "http://test_user_1:p#ss@proxy.test:9",
        "socks5h://prøxy.test:9",
        "socks5://",
        "socks://proxy.test:notaport",
        "ftp://proxy.test:9",
    ] {
        for variable in ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"] {
            let answer = body(&client_from(variable, value), &url).await;
            assert!(answer.is_err(), "went direct: {variable}={value}");
        }
    }
    for host in [
        "999.1.1.1",
        "two words",
        "",
        "prøxy.test",
        "pro%78y.test",
        "pro\"xy.test",
        "{proxy}",
        "a`b",
    ] {
        let (host, port) = (host.to_string(), 9);
        for entry in [
            entries::Entry::Http {
                host: host.clone(),
                port,
                credentials: None,
            },
            entries::Entry::Https {
                host: host.clone(),
                port,
            },
            entries::Entry::Socks {
                host: host.clone(),
                port,
                credentials: None,
            },
            entries::Entry::Socks4 {
                host: host.clone(),
                port,
            },
        ] {
            let named = format!("{entry:?}");
            let answer = body(&client_through(entry), &url).await;
            assert!(answer.is_err(), "went direct: {named}");
        }
    }
    assert!(seen.lock().expect("an unpoisoned test log").is_empty());
}

/// A system layer that records each URL reqwest asks about and answers direct.
#[derive(Default)]
struct RecordingSystem(Mutex<Vec<Url>>);

impl SystemProxies for RecordingSystem {
    fn route(&self, url: &Url) -> Route {
        self.0.lock().expect("an unpoisoned test log").push(url.clone());
        Route::Direct
    }
}

#[tokio::test]
async fn the_pac_warm_up_asks_about_a_url_exactly_as_reqwest_does() {
    // The PAC cache is keyed on the URL reqwest's `Proxy::custom` hands over, so a warm-up under
    // any other form would warm an entry no request reads.
    for request in [
        "https://cmdr.invalid/heartbeat?x=1",
        "https://cmdr.invalid:443/a",
        "http://cmdr.invalid:8080/a/b",
    ] {
        let system = Arc::new(RecordingSystem::default());
        let client = builder_with(env(&[]), system.clone()).build().expect("a client");
        // A `.invalid` host can't resolve; only the routing question matters here.
        assert!(body(&client, request).await.is_err());
        let asked = system.0.lock().expect("an unpoisoned test log").clone();
        assert!(!asked.is_empty(), "reqwest never asked about {request}");
        assert!(
            asked.iter().all(|url| Some(url) == as_asked(request).as_ref()),
            "{request}: reqwest asked {asked:?}, the warm-up asks {:?}",
            as_asked(request)
        );
    }
}

/// Every refusal a client told its listener about.
type Told = Arc<Mutex<Vec<RefusedProxy>>>;

/// A client over `vars` and `system` that keeps what it refuses in the returned list.
fn telling_client(vars: &[(&str, &str)], system: impl SystemProxies + 'static) -> (reqwest::Client, Told) {
    let told = Told::default();
    let list = told.clone();
    let client = builder_telling(env(vars), Arc::new(system), move |proxy| {
        list.lock().expect("an unpoisoned test log").push(proxy);
    })
    .build()
    .expect("a client");
    (client, told)
}

fn told(told: &Told) -> Vec<RefusedProxy> {
    told.lock().expect("an unpoisoned test log").clone()
}

/// TEST-NET-1, which nothing answers on: a request here ends at once only when the proxy stops it.
fn elsewhere(scheme: &str) -> String {
    format!("{scheme}://192.0.2.1:9/x")
}

/// A system proxy whose address reqwest can't use, a password beside it.
fn broken_system_proxy() -> EntrySystem {
    EntrySystem(entries::Entry::Http {
        host: "999.1.1.1".into(),
        port: 8080,
        credentials: Some(("test_user_1".into(), "sesame-7421".into())),
    })
}

#[tokio::test]
async fn a_refused_connection_tells_which_variable_stopped_it() {
    for (variable, schemes) in [
        ("HTTPS_PROXY", &["https"][..]),
        ("https_proxy", &["https"]),
        ("HTTP_PROXY", &["http"]),
        ("http_proxy", &["http"]),
        ("ALL_PROXY", &["http", "https"]),
        ("all_proxy", &["http", "https"]),
    ] {
        for scheme in schemes {
            let (client, refusals) = telling_client(&[(variable, "proxy.test:notaport")], FixedSystem(Route::Direct));
            assert!(body(&client, &elsewhere(scheme)).await.is_err());
            let refusals = told(&refusals);
            assert!(!refusals.is_empty(), "{variable} over {scheme} said nothing");
            assert!(
                refusals.iter().all(|proxy| *proxy == RefusedProxy::Variable(variable)),
                "{variable} over {scheme}: {refusals:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_broken_system_address_tells_that_the_settings_stopped_it() {
    let (client, refusals) = telling_client(&[], broken_system_proxy());
    assert!(body(&client, &elsewhere("https")).await.is_err());
    let refusals = told(&refusals);
    assert!(!refusals.is_empty());
    assert!(
        refusals.iter().all(|proxy| *proxy == RefusedProxy::SystemSettings),
        "{refusals:?}"
    );
    // A PAC's SOCKS proxy that Windows drops is set there too.
    assert_eq!(
        RefusedProxy::from(Refusal::DroppedVersionedSocks),
        RefusedProxy::SystemSettings
    );
}

/// Nothing to tell where the connection goes the way the person set it up.
#[tokio::test]
async fn nothing_is_told_unless_a_proxy_stops_the_connection() {
    let (origin, _) = server("origin").await;
    let (proxy, _) = server("proxy").await;
    let broken = "proxy.test:notaport";
    let direct = || FixedSystem(Route::Direct);

    // A local address goes direct past a broken variable, and so does a host in `NO_PROXY`.
    let (client, refusals) = telling_client(&[("ALL_PROXY", broken), ("NO_PROXY", "cmdr.invalid")], direct());
    let answer = body(&client, &format!("{origin}/x")).await;
    assert_eq!(answer.expect("a direct answer"), "origin");
    // A `.invalid` name never resolves, so going direct ends there.
    assert!(body(&client, "http://cmdr.invalid/x").await.is_err());
    assert_eq!(told(&refusals), []);

    // An empty variable is an unset one, so the system's working proxy carries the request. A
    // working variable does too, beside a broken one that isn't about this scheme.
    for (vars, system) in [
        (
            vec![("ALL_PROXY", ""), ("HTTP_PROXY", " ")],
            Route::Proxy(proxy.clone()),
        ),
        (
            vec![("HTTP_PROXY", proxy.as_str()), ("HTTPS_PROXY", broken)],
            Route::Direct,
        ),
    ] {
        let (client, refusals) = telling_client(&vars, FixedSystem(system));
        let answer = body(&client, "http://cmdr.invalid/x").await;
        assert_eq!(answer.expect("the proxy's answer"), "proxy", "{vars:?}");
        assert_eq!(told(&refusals), [], "{vars:?}");
    }
}

/// Keeps every line any crate logs, whatever its level.
struct KeepingLogger(Mutex<String>);

impl log::Log for KeepingLogger {
    fn enabled(&self, _metadata: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        use std::fmt::Write as _;
        let mut lines = self.0.lock().expect("an unpoisoned test log");
        let _ = writeln!(lines, "{} {}", record.target(), record.args());
    }

    fn flush(&self) {}
}

static LOGGED: KeepingLogger = KeepingLogger(Mutex::new(String::new()));

/// ❗ A proxy's address can hold a password. None of it leaves this crate when the proxy is refused:
/// not to the listener (so not to the notice), not to the log (which error reports carry), and not
/// in the error the caller gets.
#[tokio::test]
async fn a_refused_proxy_never_gives_its_address_away() {
    log::set_logger(&LOGGED).expect("no other logger in this test binary");
    log::set_max_level(log::LevelFilter::Trace);
    let mut given = String::new();
    // Each way a value that holds a password is refused: a bad port, a type reqwest doesn't speak,
    // an unescaped `#`, and a host that makes no URL.
    for value in [
        "http://test_user_1:sesame-7421@gate.test:notaport",
        "ftp://test_user_1:sesame-7421@gate.test:21",
        "http://test_user_1:sesame#7421@gate.test:3128",
        "http://test_user_1:sesame-7421@999.1.1.1:3128",
    ] {
        for variable in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"] {
            let (client, refusals) = telling_client(&[(variable, value)], FixedSystem(Route::Direct));
            let error = body(&client, &elsewhere("https")).await.expect_err("a refused proxy");
            given.push_str(&format!("{error} {error:?} {:?}\n", told(&refusals)));
        }
    }
    let (client, refusals) = telling_client(&[], broken_system_proxy());
    let error = body(&client, &elsewhere("https")).await.expect_err("a refused proxy");
    given.push_str(&format!("{error} {error:?} {:?}\n", told(&refusals)));
    let logged = LOGGED.0.lock().expect("an unpoisoned test log").clone();

    // The controls: each of the two did carry what it should.
    assert!(given.contains(r#"Variable("https_proxy")"#), "{given}");
    assert!(logged.contains("the proxy address in ALL_PROXY"), "{logged}");
    assert!(logged.contains("the proxy's address makes no URL"), "{logged}");
    for part in ["test_user_1", "sesame", "7421", "gate.test", "999.1.1.1"] {
        assert!(!given.contains(part), "{part:?} got out: {given}");
        assert!(!logged.contains(part), "{part:?} got logged: {logged}");
    }
}
