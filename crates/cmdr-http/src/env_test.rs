use super::*;

fn env(vars: &[(&str, &str)]) -> EnvProxies {
    EnvProxies::from_vars(|name| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| v.into()))
}

fn route(env: &EnvProxies, url: &str) -> Option<Route> {
    let url = Url::parse(url).expect("a valid test URL");
    let host = url.host().expect("a test URL with a host");
    env.route(&url, &host)
}

fn proxy(url: &str) -> Option<Route> {
    Some(Route::Proxy(url.to_string()))
}

#[test]
fn an_empty_environment_has_no_say() {
    assert_eq!(route(&env(&[]), "https://example.com"), None);
    assert_eq!(route(&env(&[("HTTPS_PROXY", "  ")]), "https://example.com"), None);
}

#[test]
fn each_scheme_reads_its_own_variable_uppercase_first() {
    let env = env(&[
        ("HTTP_PROXY", "http://upper:1"),
        ("http_proxy", "http://lower:2"),
        ("https_proxy", "http://lower:3"),
    ]);
    assert_eq!(route(&env, "http://example.com"), proxy("http://upper:1"));
    assert_eq!(route(&env, "https://example.com"), proxy("http://lower:3"));
}

#[test]
fn all_proxy_fills_a_scheme_left_unset() {
    let env = env(&[("ALL_PROXY", "all.proxy:1080"), ("HTTPS_PROXY", "https.proxy:443")]);
    assert_eq!(route(&env, "http://example.com"), proxy("http://all.proxy:1080"));
    assert_eq!(route(&env, "https://example.com"), proxy("http://https.proxy:443"));
}

#[test]
fn credentials_in_the_variable_are_kept() {
    let env = env(&[("HTTPS_PROXY", "http://test_user_1:secret@proxy.corp:3128")]);
    assert_eq!(
        route(&env, "https://example.com"),
        proxy("http://test_user_1:secret@proxy.corp:3128")
    );
}

#[test]
fn a_socks_variable_keeps_its_scheme_and_so_its_dns_choice() {
    // `socks5` resolves names on this Mac, `socks5h` at the proxy: curl's convention, kept as typed.
    let env = env(&[
        ("ALL_PROXY", "socks5h://test_user_1:secret@socks.corp:1080"),
        ("HTTP_PROXY", "socks5://socks.corp"),
    ]);
    assert_eq!(
        route(&env, "https://example.com"),
        proxy("socks5h://test_user_1:secret@socks.corp:1080")
    );
    assert_eq!(route(&env, "http://example.com"), proxy("socks5://socks.corp"));
}

/// GNOME Terminal exports `ALL_PROXY=socks://host:port/` for a SOCKS proxy from the settings, and
/// GNOME itself speaks SOCKS5 to that proxy first, names included.
#[test]
fn a_socks_address_without_a_version_means_socks5_with_the_proxy_resolving_names() {
    for (value, expected) in [
        ("socks://proxy.corp:1080/", "socks5h://proxy.corp:1080/"),
        ("SOCKS://[2001:db8::1]:9050", "socks5h://[2001:db8::1]:9050"),
        (
            "socks://test_user_1:p%40ss@proxy.corp",
            "socks5h://test_user_1:p%40ss@proxy.corp",
        ),
    ] {
        assert_each_variable(value, |_| proxy(expected));
    }
    // Still held to the check every address passes.
    for value in [
        "socks://",
        "socks://::1:1080/",
        "socks://test_user_1:12/ss@proxy.corp:1080",
    ] {
        assert_each_variable(value, unreadable);
    }
}

/// ❗ The other side of refusing: an address that reached its proxy before the check still does.
#[test]
fn an_address_reqwest_can_use_is_kept_as_typed() {
    for value in [
        "HTTP://Proxy.Corp:3128",
        "https://proxy.corp",
        "http://proxy.corp:3128/",
        "http://[2001:db8::1]:3128",
        "http://test_user_1:secret@[::ffff:192.0.2.1]:3128",
        "http://test_user_1@proxy.corp:3128",
        "http://:secret@proxy.corp:3128",
        "http://prøxy.corp:3128",
        "http://build_proxy:3128",
        "http://proxy~1$!:3128",
        "SOCKS4A://proxy.corp",
        "socks5://[2001:db8::1]",
    ] {
        assert_each_variable(value, |_| proxy(value));
    }
    for value in [
        "proxy.corp",
        "[2001:db8::1]:3128",
        "test_user_1:secret@[2001:db8::1]:3128",
        "LocalHost:3128",
    ] {
        assert_each_variable(value, |_| proxy(&format!("http://{value}")));
    }
}

/// Every variable, on every scheme it decides for, in both spellings.
const VARIABLES: [(&str, &[&str]); 6] = [
    ("HTTPS_PROXY", &["https"]),
    ("https_proxy", &["https"]),
    ("HTTP_PROXY", &["http"]),
    ("http_proxy", &["http"]),
    ("ALL_PROXY", &["http", "https"]),
    ("all_proxy", &["http", "https"]),
];

/// Holds each variable to `expected`, given its name, for one value.
fn assert_each_variable(value: &str, expected: impl Fn(&'static str) -> Option<Route>) {
    for (name, schemes) in VARIABLES {
        for scheme in schemes {
            let decided = route(&env(&[(name, value)]), &format!("{scheme}://example.com"));
            assert_eq!(decided, expected(name), "{name}={value:?} for {scheme}");
        }
    }
}

/// The refusal that names `variable` as the one to fix.
fn unreadable(variable: &'static str) -> Option<Route> {
    Some(Route::Refused(Refusal::UnreadableVariable(variable)))
}

/// ❌ Never handed on: reqwest reads a proxy address it can't use as "no proxy", and goes direct.
#[test]
fn an_address_reqwest_cant_use_is_refused_in_each_variable() {
    for value in [
        "http://999.1.1.1:8080",
        "two words:8080",
        "proxy.corp:notaport",
        "proxy.corp:99999",
        "http://",
        "socks5://",
        "socks5:///proxy.corp",
        "://proxy.corp:3128",
        "http://{proxy}:3128",
        "socks5h://prøxy.corp:1080",
        // Proxy types reqwest doesn't speak.
        "socks6://proxy.corp:1080",
        "ftp://proxy.corp:21",
        "htp://proxy.corp:3128",
    ] {
        assert_each_variable(value, unreadable);
    }
}

#[test]
fn a_password_with_special_characters_works_escaped() {
    for value in [
        "http://test_user_1:p%40ss%23%2F%3F%3A%25%5C%20word@proxy.corp:3128",
        "socks5h://test_user_1:p%40ss%23%2F%3F%3A%25%5C%20word@proxy.corp:1080",
    ] {
        assert_each_variable(value, |_| proxy(value));
    }
}

/// Unescaped, `#`, `/`, and `?` (and `\` for an HTTP proxy) end the address early, so what's before
/// them would be read as the proxy: `test_user_1`, on port 12. The rest have one reading.
#[test]
fn an_unescaped_password_works_only_when_it_has_one_reading() {
    for value in [
        "http://test_user_1:pa#ss@proxy.corp:3128",
        "http://test_user_1:12#ss@proxy.corp:3128",
        "http://test_user_1:12/ss@proxy.corp:3128",
        "test_user_1:12?ss@proxy.corp:3128",
        "http://CORP\\test_user_1:secret@proxy.corp:3128",
        "socks5://test_user_1:12#ss@proxy.corp:1080",
    ] {
        assert_each_variable(value, unreadable);
    }
    for value in [
        "http://test_user_1:p@s:s w%rd!&\"{}|^`[]<>'$@proxy.corp:3128",
        "socks5h://CORP\\test_user_1:p@s:s w%rd@proxy.corp:1080",
    ] {
        assert_each_variable(value, |_| proxy(value));
    }
}

#[test]
fn an_empty_value_counts_as_unset_in_each_variable() {
    for value in ["", "  "] {
        assert_each_variable(value, |_| None);
    }
    // So the next variable in line decides.
    let env = env(&[("HTTPS_PROXY", ""), ("https_proxy", " "), ("ALL_PROXY", "p.corp:1")]);
    assert_eq!(route(&env, "https://example.com"), proxy("http://p.corp:1"));
}

/// The variable that would have decided refuses, ❌ rather than leaving it to a later one: the
/// person meant this proxy.
#[test]
fn a_broken_variable_doesnt_fall_through_to_the_next() {
    let env = env(&[
        ("HTTPS_PROXY", "proxy.corp:notaport"),
        ("https_proxy", "http://lower:1"),
        ("ALL_PROXY", "http://all:2"),
    ]);
    assert_eq!(route(&env, "https://example.com"), unreadable("HTTPS_PROXY"));
    assert_eq!(route(&env, "http://example.com"), proxy("http://all:2"));
}

#[test]
fn no_proxy_still_goes_direct_past_a_broken_variable() {
    let env = env(&[("ALL_PROXY", "proxy.corp:notaport"), ("NO_PROXY", "corp.example")]);
    assert_eq!(route(&env, "https://files.corp.example"), Some(Route::Direct));
    assert_eq!(route(&env, "https://example.com"), unreadable("ALL_PROXY"));
}

/// A Latin-1 password, say. `std::env::var` reports it as an error, which mustn't read as unset.
#[cfg(unix)]
#[test]
fn a_value_that_isnt_unicode_is_refused() {
    use std::os::unix::ffi::OsStringExt;

    let env = EnvProxies::from_vars(|name| {
        (name == "ALL_PROXY").then(|| OsString::from_vec(b"http://test_user_1:p\xe4ss@proxy.corp:3128".to_vec()))
    });
    assert_eq!(route(&env, "https://example.com"), unreadable("ALL_PROXY"));
}

#[test]
fn no_proxy_matches_domains_and_their_subdomains() {
    let env = env(&[
        ("HTTPS_PROXY", "http://p:1"),
        ("NO_PROXY", "corp.example, .internal.test,*.wild.test"),
    ]);
    for host in [
        "corp.example",
        "files.corp.example",
        "a.internal.test",
        "internal.test",
        "x.wild.test",
        "CORP.EXAMPLE.",
    ] {
        assert_eq!(route(&env, &format!("https://{host}/")), Some(Route::Direct), "{host}");
    }
    for host in ["notcorp.example", "example.com", "corp.example.evil.test"] {
        assert_eq!(route(&env, &format!("https://{host}/")), proxy("http://p:1"), "{host}");
    }
}

#[test]
fn no_proxy_matches_addresses_and_networks() {
    let env = env(&[
        ("HTTPS_PROXY", "http://p:1"),
        ("NO_PROXY", "10.0.0.0/8,192.168.1.20,fd00::/8,[2001:db8::1]"),
    ]);
    for url in [
        "https://10.1.2.3/",
        "https://192.168.1.20/",
        "https://[fd12::1]/",
        "https://[2001:db8::1]/",
    ] {
        assert_eq!(route(&env, url), Some(Route::Direct), "{url}");
    }
    for url in ["https://11.0.0.1/", "https://192.168.1.21/", "https://[2001:db8::2]/"] {
        assert_eq!(route(&env, url), proxy("http://p:1"), "{url}");
    }
}

#[test]
fn no_proxy_star_matches_everything_and_ports_are_ignored() {
    assert_eq!(
        route(
            &env(&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "*")]),
            "https://example.com"
        ),
        Some(Route::Direct)
    );
    let env = env(&[("HTTPS_PROXY", "http://p:1"), ("no_proxy", "example.com:8443")]);
    assert_eq!(route(&env, "https://example.com:9999/"), Some(Route::Direct));
}
