//! Reading challenges, the RFCs' own worked examples, and what a session makes
//! of each answer.

use std::time::{Duration, Instant};

use super::{
    Account, Challenge, DigestChallenge, DigestSession, Judged, NONCE_TRUST, Refusal, SignInOffer, next_nonce,
    parse_challenges,
};

fn parsed(headers: &[&str]) -> Vec<Challenge> {
    parse_challenges(headers.iter().map(|header| header.as_bytes()))
}

fn challenge(scheme: &str, params: &[(&str, &str)]) -> Challenge {
    Challenge {
        scheme: scheme.to_string(),
        params: params
            .iter()
            .map(|(name, value)| ((*name).to_string(), value.as_bytes().to_vec()))
            .collect(),
    }
}

fn digest(header: &str) -> DigestChallenge {
    DigestChallenge::strongest(&parsed(&[header])).expect("a challenge Cmdr can answer")
}

fn offer(headers: &[&str]) -> &'static str {
    match SignInOffer::read(headers.iter().map(|header| header.as_bytes())) {
        SignInOffer::Basic => "basic",
        SignInOffer::Digest(digest) => digest.algorithm_family(),
        SignInOffer::BasicOrDigest(_) => "either",
        SignInOffer::UnanswerableDigest => "unanswerable",
        SignInOffer::Neither => "neither",
    }
}

const MUFASA: Account = Account {
    username: "Mufasa",
    password: "Circle of Life",
};

/// The header's parameters, read back by the same rules a challenge's are.
fn answered(header: &[u8]) -> Challenge {
    let mut parsed = parse_challenges([header]);
    assert_eq!(parsed.len(), 1, "{}", String::from_utf8_lossy(header));
    parsed.remove(0)
}

fn field(header: &[u8], name: &str) -> Option<String> {
    answered(header)
        .param(name)
        .map(|value| String::from_utf8(value.to_vec()).expect("an ASCII value"))
}

// ── Reading `WWW-Authenticate` ───────────────────────────────────────

#[test]
fn the_fixtures_own_challenge_reads_whole() {
    assert_eq!(
        parsed(&[r#"Digest realm="cmdr", nonce="dGVzdA==abc", algorithm=MD5, qop="auth""#]),
        [challenge(
            "digest",
            &[
                ("realm", "cmdr"),
                ("nonce", "dGVzdA==abc"),
                ("algorithm", "MD5"),
                ("qop", "auth"),
            ]
        )]
    );
}

#[test]
fn a_quoted_string_keeps_its_commas_and_gives_up_its_escapes() {
    assert_eq!(
        parsed(&[r#"Digest realm="a, Basic realm=\"b\" \\ c", nonce="n""#]),
        [challenge(
            "digest",
            &[("realm", r#"a, Basic realm="b" \ c"#), ("nonce", "n")]
        )]
    );
}

#[test]
fn several_challenges_read_alike_in_one_header_and_across_headers() {
    let expected = [
        challenge("negotiate", &[]),
        challenge("digest", &[("realm", "a"), ("nonce", "n")]),
        challenge("basic", &[("realm", "a")]),
    ];
    assert_eq!(
        parsed(&[r#"Negotiate, Digest realm="a", nonce="n", Basic realm="a""#]),
        expected
    );
    assert_eq!(
        parsed(&["Negotiate", r#"Digest realm="a", nonce="n""#, r#"Basic realm="a""#]),
        expected
    );
}

#[test]
fn schemes_and_names_read_in_any_case_with_loose_spacing() {
    assert_eq!(
        parsed(&["\tDIGEST  Realm = \"a\" ,, NONCE=n/=\t, ,StAlE=TRUE,"]),
        [challenge(
            "digest",
            &[("realm", "a"), ("nonce", "n/="), ("stale", "TRUE")]
        )]
    );
}

/// The credentials a `Negotiate` answer carries are one opaque word, ❌ not a
/// scheme of its own.
#[test]
fn a_token68_is_no_scheme() {
    assert_eq!(
        parsed(&["Negotiate YIIabc+/Basic==, Basic"]),
        [challenge("negotiate", &[]), challenge("basic", &[])]
    );
    assert_eq!(parsed(&["NTLM TlRMTVNTUAACAAAA"]), [challenge("ntlm", &[])]);
}

/// Whatever a hostile server sends ends in a list, never a panic or a loop.
#[test]
fn hostile_headers_read_as_something() {
    for hostile in [
        "",
        ",,,",
        "=",
        "= , =\"",
        "\"unclosed",
        "\"a, Basic\", Digest",
        "Digest realm=\"never closed, nonce=\"n\"",
        "Digest realm=\"ends in an escape\\",
        "Digest =, nonce",
        "Digest nonce",
        "@@@ Basic",
        "realm=\"no scheme\", Basic",
        "Digest nonce=\u{1}",
    ] {
        let _ = parsed(&[hostile]);
        let _ = offer(&[hostile]);
    }
    let _ = parse_challenges([[0xffu8, b'"', 0xfe, b'\\'].as_slice()]);
    assert_eq!(parsed(&["\"a, Basic\", Digest"]), [challenge("digest", &[])]);
    assert_eq!(parsed(&["realm=\"no scheme\", Basic"]), [challenge("basic", &[])]);
}

// ── Picking a scheme ─────────────────────────────────────────────────

/// Whichever comes first, in one header or two. ❗ A Digest Cmdr can't answer
/// leaves Basic, which such a server takes.
#[test]
fn basic_and_a_digest_cmdr_can_answer_are_an_offer_of_their_own() {
    let digest = r#"Digest realm="a", nonce="n", qop="auth""#;
    assert_eq!(offer(&[r#"Basic realm="a""#]), "basic");
    assert_eq!(offer(&["bAsIc"]), "basic");
    assert_eq!(offer(&[digest, "Basic realm=\"a\""]), "either");
    assert_eq!(offer(&["Basic realm=\"a\"", digest]), "either");
    assert_eq!(offer(&[&format!("{digest}, Basic realm=\"a\"")]), "either");
    let unanswerable = r#"Digest realm="a", nonce="n", qop="auth-int""#;
    assert_eq!(offer(&[unanswerable, "Basic realm=\"a\""]), "basic");
    assert_eq!(offer(&["Negotiate, NTLM, Basic realm=\"a\""]), "basic");
    // A realm that isn't ASCII still names its scheme.
    assert!(matches!(
        SignInOffer::read([b"Basic realm=\"Gr\xf6\xdfe\"".as_slice()]),
        SignInOffer::Basic
    ));
}

/// A comma split took the quoted text for a scheme and called this server
/// Basic.
#[test]
fn basic_inside_a_quoted_string_is_no_offer() {
    assert_eq!(offer(&[r#"Digest realm="x, Basic y", nonce="n", qop="auth""#]), "MD5");
    assert_eq!(offer(&[r#"NTLM realm="x, Basic y""#]), "neither");
}

#[test]
fn the_strongest_algorithm_wins_and_the_servers_order_breaks_a_tie() {
    let md5 = r#"Digest realm="a", nonce="1", algorithm=MD5, qop="auth""#;
    let sha = r#"Digest realm="a", nonce="2", algorithm=SHA-256, qop="auth""#;
    let sha_sess = r#"Digest realm="a", nonce="3", algorithm=SHA-256-sess, qop="auth""#;
    let unknown = r#"Digest realm="a", nonce="4", algorithm=SHA-512-256, qop="auth""#;
    assert_eq!(offer(&[md5, sha]), "SHA-256");
    assert_eq!(offer(&[sha, md5]), "SHA-256");
    assert_eq!(offer(&[unknown, md5]), "MD5");
    assert_eq!(offer(&[sha_sess, sha]), "SHA-256-sess");
    assert_eq!(
        offer(&[r#"digest nonce="n", algorithm="md5-SESS", qop="auth-int, AUTH""#]),
        "MD5-sess"
    );
    assert_eq!(offer(&[r#"Digest realm="a", nonce="n""#]), "MD5", "none named is MD5");
}

/// ❗ The two are told apart, because only a server that says Digest is never
/// sent the password.
#[test]
fn a_digest_cmdr_cannot_answer_is_not_the_same_as_another_scheme() {
    for digest in [
        r#"Digest realm="a", nonce="n", qop="auth-int""#,
        r#"Digest realm="a", nonce="n", algorithm=SHA-512-256, qop="auth""#,
        r#"Digest realm="a", nonce="n", algorithm=whirlpool"#,
        r#"Digest realm="a", nonce="n", algorithm=MD5-sess"#,
        r#"Digest realm="a", nonce="", qop="auth""#,
        r#"Digest realm="a", qop="auth""#,
        r#"NTLM, Digest realm="a", nonce="n", qop="auth-int""#,
    ] {
        assert_eq!(offer(&[digest]), "unanswerable", "{digest}");
    }
    for other in ["NTLM", "Negotiate", "Bearer realm=\"a\"", ""] {
        assert_eq!(offer(&[other]), "neither", "{other}");
    }
    assert_eq!(offer(&[]), "neither");
}

// ── The RFCs' examples ───────────────────────────────────────────────

/// RFC 7616 § 3.9.1, both algorithms, and their `-sess` twins (worked out apart
/// from this code, with Python's `hashlib`).
#[test]
fn rfc_7616_answers_match_the_documents() {
    for (algorithm, response) in [
        ("MD5", "8ca523f5e9506fed4657c9700eebdbec"),
        (
            "SHA-256",
            "753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1",
        ),
        ("MD5-sess", "e783283f46242139c486a698fec7211d"),
        (
            "SHA-256-sess",
            "2fd51b3a77ad75bad6afad6003e818d767133c46d9e2749e7f5232ae1ea3efd7",
        ),
    ] {
        let header = digest(&format!(
            "Digest realm=\"http-auth@example.org\", qop=\"auth, auth-int\", algorithm={algorithm}, \
             nonce=\"7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v\", \
             opaque=\"FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS\""
        ))
        .answer(
            MUFASA,
            "GET",
            "/dir/index.html",
            "f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ",
            1,
        );
        assert_eq!(field(&header, "response").as_deref(), Some(response), "{algorithm}");
        assert_eq!(
            String::from_utf8(header).expect("an ASCII header"),
            format!(
                "Digest username=\"Mufasa\", realm=\"http-auth@example.org\", \
                 nonce=\"7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v\", uri=\"/dir/index.html\", \
                 response=\"{response}\", algorithm={algorithm}, \
                 opaque=\"FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS\", qop=auth, nc=00000001, \
                 cnonce=\"f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ\""
            )
        );
    }
}

/// RFC 2617 § 3.5, which names no algorithm.
#[test]
fn rfc_2617_answer_matches_the_document() {
    let account = Account {
        password: "Circle Of Life",
        ..MUFASA
    };
    let header = digest(
        r#"Digest realm="testrealm@host.com", qop="auth,auth-int", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", opaque="5ccc069c403ebaf9f0171e9517f40e41""#,
    )
    .answer(account, "GET", "/dir/index.html", "0a4f113b", 1);
    assert_eq!(
        field(&header, "response").as_deref(),
        Some("6629fae49393a05397450978507c4ef1")
    );
    assert_eq!(field(&header, "algorithm"), None, "none named, none echoed");
}

/// RFC 2069 § 2.4 as its erratum 749 corrects it: no `qop`, so no client nonce
/// and no count.
#[test]
fn rfc_2069_answer_matches_the_erratum() {
    let account = Account {
        password: "CircleOfLife",
        ..MUFASA
    };
    let header = digest(
        r#"Digest realm="testrealm@host.com", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", opaque="5ccc069c403ebaf9f0171e9517f40e41""#,
    )
    .answer(account, "GET", "/dir/index.html", "unused", 1);
    assert_eq!(
        field(&header, "response").as_deref(),
        Some("1949323746fe6a43ef61f9606e7febea")
    );
    for absent in ["qop", "nc", "cnonce"] {
        assert_eq!(field(&header, absent), None, "{absent}");
    }
}

// ── The username, and what goes in quotes ────────────────────────────

/// ❗ A quote or a backslash can't end its value early: the header reads back as
/// what went in, with nothing smuggled in after it.
#[test]
fn quotes_and_backslashes_stay_inside_their_value() {
    let username = r#"a", uri="/evil", x="\"#;
    let realm = r#"the "big" one \"#;
    let header = digest(r#"Digest realm="the \"big\" one \\", nonce="n\"1", opaque="o\\", qop="auth""#).answer(
        Account {
            username,
            password: "p",
        },
        "PUT",
        "/a?b=\"c\"",
        "c",
        1,
    );
    assert_eq!(field(&header, "username").as_deref(), Some(username));
    assert_eq!(field(&header, "realm").as_deref(), Some(realm));
    assert_eq!(field(&header, "nonce").as_deref(), Some("n\"1"));
    assert_eq!(field(&header, "opaque").as_deref(), Some("o\\"));
    assert_eq!(field(&header, "uri").as_deref(), Some("/a?b=\"c\""));
    assert_eq!(
        answered(&header)
            .params
            .iter()
            .filter(|(name, _)| name == "uri")
            .count(),
        1
    );
}

#[test]
fn a_username_goes_in_the_spelling_the_server_reads() {
    let sign = |extra: &str, username: &str| {
        digest(&format!(
            "Digest realm=\"http-auth@example.org\", nonce=\"n\", algorithm=SHA-256, qop=\"auth\"{extra}"
        ))
        .answer(
            Account {
                username,
                password: "p",
            },
            "GET",
            "/",
            "c",
            1,
        )
    };

    let hashed = sign(", userhash=true", "Mufasa");
    assert_eq!(
        field(&hashed, "username").as_deref(),
        Some("a947aad205e80e429958a387394944c6b496301e79f89d35a4cc23b6ee12b5b6")
    );
    assert_eq!(field(&hashed, "userhash").as_deref(), Some("true"));

    let starred = sign(", charset=UTF-8", "Jäsøn Doe");
    assert_eq!(field(&starred, "username"), None);
    assert_eq!(
        field(&starred, "username*").as_deref(),
        Some("UTF-8''J%C3%A4s%C3%B8n%20Doe"),
        "RFC 7616 § 3.9.2's own spelling of this name"
    );

    // A server that says nothing about UTF-8 gets the raw bytes, as curl sends.
    assert_eq!(field(&sign("", "Jäsøn"), "username").as_deref(), Some("Jäsøn"));
    // ❗ A line break can't reach the header raw, whatever the server reads.
    let broken = sign("", "a\r\nb");
    assert!(!broken.iter().any(u8::is_ascii_control));
}

#[test]
fn a_realm_that_is_not_utf_8_comes_back_byte_for_byte() {
    let challenges = parse_challenges([b"Digest realm=\"Gr\xf6\xdfe\", nonce=\"n\"".as_slice()]);
    let header = DigestChallenge::strongest(&challenges)
        .expect("a usable challenge")
        .answer(MUFASA, "GET", "/", "c", 1);
    assert_eq!(answered(&header).param("realm"), Some(b"Gr\xf6\xdfe".as_slice()));
}

// ── A session's nonce ────────────────────────────────────────────────

const FIRST: &str = r#"Digest realm="a", nonce="first", qop="auth""#;
const SECOND: &str = r#"Digest realm="a", nonce="second", qop="auth""#;
const SECOND_STALE: &str = r#"Digest realm="a", nonce="second", qop="auth", stale=true"#;

fn refused(session: &mut DigestSession, signature: &super::Signature, header: &str) -> Refusal {
    session.refused(signature, [header.as_bytes()])
}

#[test]
fn the_count_goes_up_per_request_and_starts_over_with_a_new_nonce() {
    let now = Instant::now();
    let mut session = DigestSession::new(digest(FIRST), Judged::Everything, now);
    let first = session.sign(MUFASA, "GET", "/", now);
    let second = session.sign(MUFASA, "GET", "/", now);
    assert_eq!(field(&first.header, "nc").as_deref(), Some("00000001"));
    assert_eq!(field(&second.header, "nc").as_deref(), Some("00000002"));
    assert_ne!(field(&first.header, "cnonce"), field(&second.header, "cnonce"));

    assert_eq!(refused(&mut session, &second, SECOND_STALE), Refusal::Stale);
    let again = session.sign(MUFASA, "GET", "/", now);
    assert_eq!(field(&again.header, "nonce").as_deref(), Some("second"));
    assert_eq!(field(&again.header, "nc").as_deref(), Some("00000001"));
}

/// ❗ The rule a lockout rests on: a nonce the server never took, refused
/// without `stale`, is the password being wrong.
#[test]
fn an_unproven_nonce_refused_is_final_and_a_proven_one_gets_one_more_try() {
    let now = Instant::now();
    let mut session = DigestSession::new(digest(FIRST), Judged::Everything, now);
    let wrong = session.sign(MUFASA, "GET", "/", now);
    assert_eq!(refused(&mut session, &wrong, SECOND), Refusal::Final);

    let mut session = DigestSession::new(digest(FIRST), Judged::Everything, now);
    let taken = session.sign(MUFASA, "GET", "/", now);
    session.accepted(&taken, None);
    let expired = session.sign(MUFASA, "GET", "/", now);
    assert_eq!(refused(&mut session, &expired, SECOND), Refusal::PerhapsExpired);
    // The password was changed on the server: the second refusal ends it.
    let again = session.sign(MUFASA, "GET", "/", now);
    let third = r#"Digest realm="a", nonce="third", qop="auth""#;
    assert_eq!(refused(&mut session, &again, third), Refusal::Final);
    let next = session.sign(MUFASA, "GET", "/", now);
    assert_eq!(
        refused(&mut session, &next, FIRST),
        Refusal::Final,
        "and so does every later one"
    );
}

#[test]
fn a_401_that_offers_no_digest_is_final() {
    let now = Instant::now();
    let mut session = DigestSession::new(digest(FIRST), Judged::Everything, now);
    let signature = session.sign(MUFASA, "GET", "/", now);
    session.accepted(&signature, None);
    assert_eq!(refused(&mut session, &signature, "Basic realm=\"a\""), Refusal::Final);
    assert_eq!(session.refused(&signature, []), Refusal::Final);
    // The same nonce again is a refusal of the account, not of the nonce.
    assert_eq!(refused(&mut session, &signature, FIRST), Refusal::Final);
}

#[test]
fn next_nonce_is_adopted_and_counts_from_one() {
    let now = Instant::now();
    let mut session = DigestSession::new(digest(FIRST), Judged::Everything, now);
    let signature = session.sign(MUFASA, "GET", "/", now);
    session.accepted(
        &signature,
        Some(br#"rspauth="ab, c", cnonce="c", nc=00000001, qop=auth, nextnonce="se\"cond""#),
    );
    let next = session.sign(MUFASA, "GET", "/", now);
    assert_eq!(field(&next.header, "nonce").as_deref(), Some("se\"cond"));
    assert_eq!(field(&next.header, "nc").as_deref(), Some("00000001"));
    // The password was good a moment ago, so this nonce gets the benefit too.
    assert_eq!(refused(&mut session, &next, SECOND), Refusal::PerhapsExpired);

    assert_eq!(next_nonce(b"nextnonce=\"\""), None);
    assert_eq!(next_nonce(b"rspauth=\"nextnonce=x\""), None);
}

#[test]
fn a_session_algorithm_keeps_its_nonce_and_its_client_nonce() {
    let now = Instant::now();
    let mut session = DigestSession::new(
        digest(r#"Digest realm="a", nonce="first", algorithm=SHA-256-sess, qop="auth""#),
        Judged::Everything,
        now,
    );
    let first = session.sign(MUFASA, "GET", "/", now);
    session.accepted(&first, Some(b"nextnonce=\"second\""));
    let second = session.sign(MUFASA, "GET", "/", now);
    assert_eq!(field(&second.header, "nonce").as_deref(), Some("first"));
    assert_eq!(field(&first.header, "cnonce"), field(&second.header, "cnonce"));
}

/// Two requests in flight: the one signed under the old nonce answers late, and
/// must neither bring its nonce back nor claim the new one was taken.
#[test]
fn a_late_answer_leaves_a_newer_nonce_alone() {
    let now = Instant::now();
    let mut session = DigestSession::new(digest(FIRST), Judged::Everything, now);
    let slow = session.sign(MUFASA, "PUT", "/", now);
    let quick = session.sign(MUFASA, "GET", "/", now);
    assert_eq!(refused(&mut session, &quick, SECOND_STALE), Refusal::Stale);

    session.accepted(&slow, Some(b"nextnonce=\"third\""));
    assert_eq!(refused(&mut session, &slow, FIRST), Refusal::Final);
    let next = session.sign(MUFASA, "GET", "/", now);
    assert_eq!(field(&next.header, "nonce").as_deref(), Some("second"));
    assert_eq!(field(&next.header, "nc").as_deref(), Some("00000001"));
}

/// ❗ An upload that took an hour says its nonce was good an hour ago.
#[test]
fn a_nonce_ages_from_the_moment_it_was_signed_with() {
    let start = Instant::now();
    let mut session = DigestSession::new(digest(FIRST), Judged::Everything, start);
    assert!(session.is_fresh(start), "issued now");
    assert!(!session.is_fresh(start + NONCE_TRUST));

    let later = start + Duration::from_secs(200);
    let signature = session.sign(MUFASA, "PROPFIND", "/", later);
    assert!(!session.is_fresh(later), "signed, not yet taken");
    session.accepted(&signature, None);
    assert!(session.is_fresh(later + NONCE_TRUST - Duration::from_millis(1)));
    assert!(!session.is_fresh(later + NONCE_TRUST));
}

/// ❗ `mod_dav`'s documented setup (`Require method GET POST OPTIONS`) asks a
/// PROPFIND to sign in and hands a GET to anyone, so a long run of downloads
/// mustn't pass a nonce that ran out meanwhile off as fresh to an upload.
#[test]
fn an_answered_download_does_not_say_the_nonce_is_still_good() {
    let start = Instant::now();
    let mut session = DigestSession::new(digest(FIRST), Judged::Everything, start);
    let later = start + NONCE_TRUST;
    for method in ["GET", "HEAD"] {
        let download = session.sign(MUFASA, method, "/", later);
        session.accepted(&download, None);
        assert!(!session.is_fresh(later), "{method}");
    }

    // One that brings the next nonce was read, and that nonce is new.
    let download = session.sign(MUFASA, "GET", "/", later);
    session.accepted(&download, Some(b"nextnonce=\"second\""));
    assert!(session.is_fresh(later));
}

/// ❗ Where guests may look, an answered look proves nothing: not that the server
/// took the nonce, and not that it's still good.
#[test]
fn a_look_a_guest_may_have_proves_nothing() {
    let start = Instant::now();
    let mut session = DigestSession::new(digest(FIRST), Judged::Writes, start);
    let look = session.sign(MUFASA, "PROPFIND", "/", start);
    session.accepted(&look, Some(b"nextnonce=\"second\""));
    let write = session.sign(MUFASA, "MKCOL", "/", start);
    assert_eq!(field(&write.header, "nonce").as_deref(), Some("first"));
    assert_eq!(
        refused(&mut session, &write, SECOND),
        Refusal::Final,
        "a wrong password"
    );

    // One that sat unproven may have run out, which is worth one more try.
    let later = start + NONCE_TRUST;
    let look = session.sign(MUFASA, "GET", "/", later);
    session.accepted(&look, None);
    assert!(!session.is_fresh(later));
    let write = session.sign(MUFASA, "PUT", "/", later);
    assert_eq!(refused(&mut session, &write, FIRST), Refusal::PerhapsExpired);
    let again = session.sign(MUFASA, "PUT", "/", later);
    session.accepted(&again, None);
    assert!(session.is_fresh(later), "a write that was taken does prove it");
}

/// Two requests signed under a nonce nobody had tried: the first one's answer
/// vouches for the second.
#[test]
fn a_nonce_proven_while_a_request_was_out_gives_it_one_more_try() {
    let now = Instant::now();
    let mut session = DigestSession::new(digest(FIRST), Judged::Everything, now);
    let slow = session.sign(MUFASA, "GET", "/", now);
    let quick = session.sign(MUFASA, "GET", "/", now);
    session.accepted(&quick, None);
    assert_eq!(refused(&mut session, &slow, SECOND), Refusal::PerhapsExpired);
}
