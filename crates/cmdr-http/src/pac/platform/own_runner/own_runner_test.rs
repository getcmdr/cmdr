//! Cmdr's own PAC runner, on every OS: what it makes of each answer a PAC can give, every helper
//! function, and scripts written to hang it, exhaust it, or get out of it. Names, the clock, and
//! this machine's address come from [`Fake`], so nothing here touches a network.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

/// Room for a loaded machine: a cell that wants an answer never means to test the budget.
const PLENTY: Duration = Duration::from_secs(6);
/// A budget the hostile cells run out of.
const SHORT: Duration = Duration::from_millis(100);
/// How far past its budget a run may come back on a loaded machine.
const SLACK: Duration = Duration::from_secs(3);

/// A made-up machine: `10.1.2.3`, on a Wednesday at 14:30:15 in a zone two hours ahead of UTC.
#[derive(Default)]
struct Fake {
    lookups: AtomicUsize,
    /// Names never resolve, the way a dead DNS server leaves them.
    dns_hangs: bool,
}

impl Surroundings for Fake {
    fn lookup(&self, name: &str) -> Vec<IpAddr> {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        if self.dns_hangs {
            loop {
                std::thread::park();
            }
        }
        match name {
            "intranet.test" => vec!["10.20.30.40".parse().expect("an address")],
            "both.test" => vec![
                "2001:db8::1".parse().expect("an address"),
                "192.0.2.7".parse().expect("an address"),
            ],
            "six.test" => vec!["2001:db8::1".parse().expect("an address")],
            _ => Vec::new(),
        }
    }

    fn own_address(&self) -> Ipv4Addr {
        Ipv4Addr::new(10, 1, 2, 3)
    }

    fn now(&self) -> jiff::ZonedDateTime {
        "2026-12-23T14:30:15+02:00[+02:00]".parse().expect("a time")
    }
}

fn run_with(script: &str, budget: Duration, fake: Fake) -> Result<Vec<Entry>, Failure> {
    run(script, "https://example.com/", Arc::new(fake), budget)
}

/// What a PAC that answers `answer` for every URL comes to.
fn answering(answer: &str) -> Result<Vec<Entry>, Failure> {
    run_with(
        &format!("function FindProxyForURL(url, host) {{ return {answer}; }}"),
        PLENTY,
        Fake::default(),
    )
}

/// Whether `condition` holds inside a PAC.
fn holds(condition: &str) -> bool {
    let answer = answering(&format!("({condition}) ? 'PROXY yes.test:1' : 'PROXY no.test:1'"));
    match answer {
        Ok(entries) if entries == [http("yes.test", 1)] => true,
        Ok(entries) if entries == [http("no.test", 1)] => false,
        other => panic!("{condition}: {other:?}"),
    }
}

/// A hostile script's failure, held to coming back about when its budget runs out. ❗ Straight on
/// the runner's own thread, ❌ not through [`run`]: that one stops WAITING in time even for a
/// script still burning a core, and what's asked here is that the script itself stops.
fn hostile(script: &str, fake: Fake) -> Failure {
    let started = Instant::now();
    let failure = run_here(script, "https://example.com/", Arc::new(fake), started + SHORT).expect_err("no answer");
    let took = started.elapsed();
    assert!(
        took >= SHORT && took < SHORT + SLACK,
        "{failure:?} took {took:?}: {script}"
    );
    failure
}

fn http(host: &str, port: u16) -> Entry {
    Entry::Http {
        host: host.into(),
        port,
        credentials: None,
    }
}

fn socks(host: &str, port: u16) -> Entry {
    Entry::Socks {
        host: host.into(),
        port,
        credentials: None,
    }
}

fn socks4(host: &str, port: u16) -> Entry {
    Entry::Socks4 {
        host: host.into(),
        port,
    }
}

// ── Answers ──────────────────────────────────────────────────────────

#[test]
fn every_keyword_is_its_own_kind_of_proxy() {
    for (answer, entry) in [
        ("'SOCKS5 s.test:1081'", socks("s.test", 1081)),
        ("'SOCKS s.test:1080'", socks("s.test", 1080)),
        ("'SOCKS4 s.test:1082'", socks4("s.test", 1082)),
        ("'PROXY p.test:8080'", http("p.test", 8080)),
        ("'HTTP p.test:8080'", http("p.test", 8080)),
        (
            "'HTTPS h.test:8443'",
            Entry::Https {
                host: "h.test".into(),
                port: 8443,
            },
        ),
        ("'DIRECT'", Entry::Direct),
        // Any case, and any spacing.
        ("'  socks5   s.test:1081  '", socks("s.test", 1081)),
        ("'direct;'", Entry::Direct),
        ("'SOCKS5 [2001:db8::5]:1081'", socks("2001:db8::5", 1081)),
        // `null` is the PAC format's own spelling of "no proxy".
        ("null", Entry::Direct),
    ] {
        assert_eq!(answering(answer), Ok(vec![entry]), "{answer}");
    }
}

#[test]
fn a_proxy_without_a_port_gets_its_kinds_own() {
    assert_eq!(
        answering("'PROXY p.test; HTTPS h.test; SOCKS5 s.test; SOCKS4 f.test'"),
        Ok(vec![
            http("p.test", 80),
            Entry::Https {
                host: "h.test".into(),
                port: 443
            },
            socks("s.test", 1080),
            socks4("f.test", 1080),
        ])
    );
}

#[test]
fn a_mixed_list_keeps_its_order() {
    assert_eq!(
        answering("'SOCKS5 a.test:1; PROXY b.test:2; SOCKS4 c.test:3; DIRECT'"),
        Ok(vec![
            socks("a.test", 1),
            http("b.test", 2),
            socks4("c.test", 3),
            Entry::Direct
        ])
    );
}

/// The point of #1813: one PAC, a SOCKS host and a direct one, each routed as the PAC says.
#[test]
fn a_pac_mixing_socks_and_direct_routes_each_host_its_own_way() {
    let script = r#"function FindProxyForURL(url, host) {
        if (dnsDomainIs(host, ".corp.test")) return "SOCKS5 s.test:1081; DIRECT";
        return "DIRECT";
    }"#;
    let ask = |url: &str| run(script, url, Arc::new(Fake::default()), PLENTY);
    assert_eq!(
        ask("https://git.corp.test/"),
        Ok(vec![socks("s.test", 1081), Entry::Direct])
    );
    assert_eq!(ask("https://example.com/"), Ok(vec![Entry::Direct]));
}

#[test]
fn the_script_sees_the_url_and_the_bare_host() {
    let echo = |url: &str| {
        run(
            "function FindProxyForURL(url, host) { return 'PROXY ' + encodeURIComponent(url + '|' + host).replace(/%/g, '_') + ':1'; }",
            url,
            Arc::new(Fake::default()),
            PLENTY,
        )
    };
    assert_eq!(
        echo("https://example.com:8443/"),
        Ok(vec![http("https_3A_2F_2Fexample.com_3A8443_2F_7Cexample.com", 1)])
    );
    // An IPv6 host comes without its brackets, as browsers hand it over.
    assert_eq!(
        echo("https://[2001:db8::1]/"),
        Ok(vec![http(
            "https_3A_2F_2F_5B2001_3Adb8_3A_3A1_5D_2F_7C2001_3Adb8_3A_3A1",
            1
        )])
    );
}

/// ❌ Never "direct" for an answer nobody can read: that would leave the proxy the PAC meant.
#[test]
fn an_answer_that_isnt_a_proxy_list_is_a_failure() {
    for answer in ["undefined", "false", "42", "({})", "''", "' ; '"] {
        assert_eq!(answering(answer), Err(Failure::NoAnswer), "{answer}");
    }
}

/// A list whose unreadable proxy stands ahead of its `DIRECT` meant that proxy first.
#[test]
fn a_direct_behind_an_unreadable_proxy_is_a_failure() {
    for answer in [
        "'SOCKS5 s.test:99999; DIRECT'",
        "'SOCKS5; DIRECT'",
        "'SOCKS5 a b; DIRECT'",
        "'SOCKS5 s.test:; DIRECT'",
        "'SOCKS5 s.test:0; DIRECT'",
        "'SOCKS5 user@s.test:1081; DIRECT'",
        "'QUIC q.test:443; DIRECT'",
        "'SOCKS5 s.test/path:1; DIRECT'",
        "'DIRECT s.test:1'",
        "'nonsense'",
    ] {
        assert_eq!(answering(answer), Err(Failure::Unreadable), "{answer}");
    }
    // A readable proxy still carries the request, and one after `DIRECT` is never reached.
    assert_eq!(
        answering("'QUIC q.test:443; PROXY p.test:1; DIRECT'"),
        Ok(vec![http("p.test", 1), Entry::Direct])
    );
    assert_eq!(answering("'DIRECT; QUIC q.test:443'"), Ok(vec![Entry::Direct]));
}

#[test]
fn a_broken_script_is_a_failure() {
    for script in [
        "",
        "function FindProxyForURL(",
        "var FindProxyForURL = 'DIRECT';",
        "function SomethingElse() { return 'DIRECT'; }",
        "function FindProxyForURL() { throw new Error('no'); }",
        "function FindProxyForURL() { return noSuchHelper() ? 'DIRECT' : 'DIRECT'; }",
        "<html><body>Sign in to this network</body></html>",
    ] {
        assert_eq!(
            run_with(script, PLENTY, Fake::default()),
            Err(Failure::Broken),
            "{script}"
        );
    }
}

/// Windows asks `FindProxyForURLEx` first where a PAC has one, and Cmdr doesn't run its helpers,
/// so such a PAC is Windows' to answer.
#[test]
fn a_pac_with_the_ipv6_entry_point_isnt_run() {
    assert_eq!(
        run_with(
            "function FindProxyForURLEx() { return 'SOCKS5 s.test:1'; } function FindProxyForURL() { return 'DIRECT'; }",
            PLENTY,
            Fake::default()
        ),
        Err(Failure::ExtendedOnly)
    );
}

#[test]
fn old_and_new_javascript_both_run() {
    for script in [
        "FindProxyForURL = function (url, host) { return 'SOCKS5 s.test:1081'; }",
        "const FindProxyForURL = (url, host) => `SOCKS5 ${'s.test'}:1081`;",
        "\u{feff}function FindProxyForURL(url, host) { with ({ p: 'SOCKS5 s.test:1081' }) { return p; } }",
        "function FindProxyForURL() { alert('debugging'); return 'SOCKS5 s.test:1081'; }",
        "function FindProxyForURL() { return new String('SOCKS5 s.test:1081').toString(); }",
    ] {
        assert_eq!(
            run_with(script, PLENTY, Fake::default()),
            Ok(vec![socks("s.test", 1081)]),
            "{script}"
        );
    }
}

// ── The helper functions ─────────────────────────────────────────────

#[test]
fn the_host_name_helpers_answer_as_browsers_do() {
    for (condition, expected) in [
        ("isPlainHostName('www')", true),
        ("isPlainHostName('www.corp.test')", false),
        ("isPlainHostName('2001:db8::1')", false),
        ("dnsDomainIs('www.corp.test', '.corp.test')", true),
        ("dnsDomainIs('www.corp.test', 'corp.test')", true),
        ("dnsDomainIs('www', '.corp.test')", false),
        ("dnsDomainIs('corp.test.evil.test', '.corp.test')", false),
        ("localHostOrDomainIs('www.corp.test', 'www.corp.test')", true),
        ("localHostOrDomainIs('www', 'www.corp.test')", true),
        ("localHostOrDomainIs('www.other.test', 'www.corp.test')", false),
        ("localHostOrDomainIs('home.corp.test', 'www.corp.test')", false),
        ("localHostOrDomainIs('ww', 'www.corp.test')", false),
        ("dnsDomainLevels('www') === 0", true),
        ("dnsDomainLevels('www.corp.test') === 2", true),
    ] {
        assert_eq!(holds(condition), expected, "{condition}");
    }
}

#[test]
fn sh_exp_match_is_a_shell_glob_over_the_whole_text() {
    for (condition, expected) in [
        ("shExpMatch('http://a.test/x/y', '*/x/*')", true),
        ("shExpMatch('http://a.test/x/y', '*/z/*')", false),
        ("shExpMatch('www.corp.test', '*.corp.test')", true),
        ("shExpMatch('corp.test', '*.corp.test')", false),
        ("shExpMatch('wwwXcorp.test', 'www.corp.test')", false),
        ("shExpMatch('a1.test', 'a?.test')", true),
        ("shExpMatch('a12.test', 'a?.test')", false),
        ("shExpMatch('abcabd', '*abd')", true),
        ("shExpMatch('', '*')", true),
        ("shExpMatch('a', '')", false),
        ("shExpMatch('a.test', 'a.test*')", true),
        // Only `*` and `?` are special.
        ("shExpMatch('a+b(c)[d]', 'a+b(c)[d]')", true),
    ] {
        assert_eq!(holds(condition), expected, "{condition}");
    }
}

#[test]
fn the_dns_helpers_answer_from_a_lookup() {
    for (condition, expected) in [
        ("dnsResolve('intranet.test') === '10.20.30.40'", true),
        ("dnsResolve('192.0.2.1') === '192.0.2.1'", true),
        ("dnsResolve('missing.test') === null", true),
        // These helpers are IPv4's.
        ("dnsResolve('both.test') === '192.0.2.7'", true),
        ("dnsResolve('six.test') === null", true),
        ("isResolvable('intranet.test')", true),
        ("isResolvable('missing.test')", false),
        ("myIpAddress() === '10.1.2.3'", true),
        ("isInNet('intranet.test', '10.20.0.0', '255.255.0.0')", true),
        ("isInNet('intranet.test', '10.21.0.0', '255.255.0.0')", false),
        ("isInNet('10.20.30.40', '10.20.30.40', '255.255.255.255')", true),
        ("isInNet('missing.test', '0.0.0.0', '0.0.0.0')", false),
        ("isInNet(myIpAddress(), '10.0.0.0', '255.0.0.0')", true),
    ] {
        assert_eq!(holds(condition), expected, "{condition}");
    }
}

#[test]
fn a_name_is_looked_up_once_per_run() {
    let fake = Arc::new(Fake::default());
    let script = "function FindProxyForURL() { for (var i = 0; i < 100; i++) isInNet('intranet.test', '10.0.0.0', '255.0.0.0'); return 'DIRECT'; }";
    assert_eq!(
        run(script, "https://example.com/", fake.clone(), PLENTY),
        Ok(vec![Entry::Direct])
    );
    assert_eq!(fake.lookups.load(Ordering::SeqCst), 1);
}

/// 2026-12-23 is a Wednesday, 14:30:15 here and 12:30:15 UTC.
#[test]
fn the_date_and_time_helpers_read_the_local_clock_or_gmt() {
    for (condition, expected) in [
        ("weekdayRange('WED')", true),
        ("weekdayRange('TUE')", false),
        ("weekdayRange('MON', 'FRI')", true),
        ("weekdayRange('SAT', 'WED')", true),
        ("weekdayRange('THU', 'TUE')", false),
        ("weekdayRange('WED', 'GMT')", true),
        ("timeRange(14)", true),
        ("timeRange(12)", false),
        ("timeRange(12, 'GMT')", true),
        ("timeRange(9, 14)", true),
        ("timeRange(9, 13)", false),
        ("timeRange(22, 6)", false),
        ("timeRange(22, 15)", true),
        ("timeRange(14, 0, 14, 30)", true),
        ("timeRange(14, 31, 18, 0)", false),
        ("timeRange(14, 30, 15, 14, 30, 15)", true),
        ("timeRange(14, 30, 16, 15, 0, 0)", false),
        ("timeRange(12, 30, 0, 12, 31, 0, 'GMT')", true),
        ("dateRange(23)", true),
        ("dateRange(24)", false),
        ("dateRange(1, 23)", true),
        ("dateRange('DEC')", true),
        ("dateRange('NOV', 'JAN')", true),
        ("dateRange('JAN', 'NOV')", false),
        ("dateRange(2026)", true),
        ("dateRange(2027, 2028)", false),
        ("dateRange(20, 'DEC', 6, 'JAN')", true),
        ("dateRange(24, 'DEC', 6, 'JAN')", false),
        ("dateRange('OCT', 2026, 'JAN', 2027)", true),
        ("dateRange('JAN', 2027, 'MAR', 2027)", false),
        ("dateRange(23, 'DEC', 2026, 23, 'DEC', 2026)", true),
        ("dateRange(24, 'DEC', 2026, 1, 'JAN', 2027, 'GMT')", false),
        // The script's own `Date` reads the same clock and zone.
        ("new Date().getHours() === 14 && new Date().getDay() === 3", true),
        ("new Date().getUTCHours() === 12", true),
    ] {
        assert_eq!(holds(condition), expected, "{condition}");
    }
}

/// A call no helper can read throws, so the run fails ❌ rather than guessing a rule's outcome.
#[test]
fn a_helper_called_wrongly_fails_the_run() {
    for call in [
        "weekdayRange('NOPE')",
        "weekdayRange()",
        "timeRange(25)",
        "timeRange(1, 2, 3)",
        "dateRange('DEC', 5)",
        "dateRange(0)",
        "isInNet('10.0.0.1', '10.0.0.0')",
        "isInNet('10.0.0.1', 'ten', '255.0.0.0')",
        "shExpMatch('a')",
        "dnsDomainIs(null, '.test')",
        "shExpMatch(new Array(100000).join('a'), new Array(50000).join('*a') + 'b')",
    ] {
        assert_eq!(
            answering(&format!("{call} ? 'DIRECT' : 'DIRECT'")),
            Err(Failure::Broken),
            "{call}"
        );
    }
}

// ── Hostile scripts ──────────────────────────────────────────────────

#[test]
fn a_script_that_never_ends_is_stopped() {
    for body in [
        "for (;;) {}",
        "for (;;) { try { for (;;) {} } catch (e) {} finally { for (;;) {} } }",
        // Inside built-ins, where a script-step budget alone wouldn't reach.
        "/^(a+)+$/.test(new Array(60).join('a') + '!')",
        "new Array(4294967295).sort()",
        "Array.prototype.indexOf.call({ length: 9007199254740991 }, 1)",
        "for (;;) new Array(100000).join('ab').indexOf('bb')",
    ] {
        assert_eq!(
            hostile(
                &format!("function FindProxyForURL() {{ {body}; return 'DIRECT'; }}"),
                Fake::default()
            ),
            Failure::TooSlow,
            "{body}"
        );
        assert_eq!(
            hostile(
                &format!("{body}; function FindProxyForURL() {{ return 'DIRECT'; }}"),
                Fake::default()
            ),
            Failure::TooSlow,
            "at load: {body}"
        );
    }
}

#[test]
fn a_script_that_hoards_memory_is_stopped() {
    for body in [
        "var a = []; for (;;) a.push({ a: [1, 2, 3] })",
        "new ArrayBuffer(2000000000)",
        "try { new ArrayBuffer(2000000000) } catch (e) {} return 'DIRECT'",
    ] {
        let script = format!("function FindProxyForURL() {{ {body}; return 'DIRECT'; }}");
        assert_eq!(
            run_with(&script, PLENTY, Fake::default()),
            Err(Failure::TooMuchMemory),
            "{body}"
        );
    }
    // Asking for one impossible string throws, which is a script that broke.
    for body in ["var s = 'x'; for (;;) s += s", "'x'.repeat(1000000000)"] {
        let script = format!("function FindProxyForURL() {{ {body}; return 'DIRECT'; }}");
        run_with(&script, PLENTY, Fake::default()).expect_err(body);
    }
}

/// Endless recursion, in calls and in nested source, is an error in the script, ❌ never this
/// process's stack overflowing (which ends the whole app).
#[test]
fn a_script_that_recurses_forever_is_stopped() {
    let nested = format!("var x = {}1{};", "(".repeat(200_000), ")".repeat(200_000));
    for script in [
        "function FindProxyForURL(u, h) { return FindProxyForURL(u, h) + 'x'; }",
        "function FindProxyForURL() { var o = { toString: function () { return '' + this; } }; return '' + o; }",
        "function FindProxyForURL() { var o = {}; for (var i = 0; i < 100000; i++) o = { o: o }; return JSON.stringify(o); }",
        nested.as_str(),
    ] {
        assert_eq!(run_with(script, PLENTY, Fake::default()), Err(Failure::Broken));
    }
}

/// Work left for later (promises) counts against the same budget.
#[test]
fn endless_promises_are_stopped() {
    let script = "async function spin() { for (;;) await 0; } spin(); function FindProxyForURL() { return 'DIRECT'; }";
    assert_eq!(hostile(script, Fake::default()), Failure::TooSlow);
}

/// A DNS server that never answers can't hold the run past its budget.
#[test]
fn a_hanging_lookup_is_given_up_on() {
    let script = "function FindProxyForURL(url, host) { try { dnsResolve(host); } catch (e) {} return 'DIRECT'; }";
    let hanging = Fake {
        dns_hangs: true,
        ..Fake::default()
    };
    assert_eq!(hostile(script, hanging), Failure::TooSlow);
}

/// The asking thread gets its answer in time too.
#[test]
fn nobody_waits_past_the_budget() {
    let started = Instant::now();
    let answer = run_with(
        "for (;;) {} function FindProxyForURL() { return 'DIRECT'; }",
        SHORT,
        Fake::default(),
    );
    assert_eq!(answer, Err(Failure::TooSlow));
    assert!(started.elapsed() < SHORT + SLACK);
}

/// Lookups are the script's one way out, so they're counted, and running out fails the run even
/// when the script swallows the error.
#[test]
fn a_script_gets_only_so_many_lookups() {
    let fake = Arc::new(Fake::default());
    let answer = run(
        "function FindProxyForURL() { for (var i = 0; i < 1000; i++) { try { dnsResolve('secret' + i + '.test'); } catch (e) {} } return 'DIRECT'; }",
        "https://example.com/",
        fake.clone(),
        PLENTY,
    );
    assert_eq!(answer, Err(Failure::TooManyLookups));
    assert_eq!(fake.lookups.load(Ordering::SeqCst), MAX_LOOKUPS);
}

/// Nothing in reach but the language and the PAC helpers.
#[test]
fn a_script_has_no_files_network_or_process() {
    for name in [
        "require",
        "process",
        "module",
        "fetch",
        "XMLHttpRequest",
        "WebSocket",
        "Worker",
        "ActiveXObject",
        "WScript",
        "std",
        "os",
        "load",
        "read",
        "print",
        "console",
        "Deno",
        "Bun",
        "setTimeout",
    ] {
        assert!(holds(&format!("typeof {name} === 'undefined'")), "{name}");
    }
    // An import has no loader to answer it, so its promise fails the run.
    assert_eq!(
        run_with(
            "import('file:///etc/passwd'); function FindProxyForURL() { return 'DIRECT'; }",
            PLENTY,
            Fake::default()
        ),
        Err(Failure::Broken)
    );
}
