//! [`AuthGate`]: a sign-in in front of [`FakeDav`], for the cells about HOW a
//! request is signed. It reads one request per connection, judges its
//! `Authorization` the way a server would, notes what it saw, and passes the
//! ones it lets in on to the fake behind it.
//!
//! ❗ It checks a Digest answer with its own arithmetic rather than
//! `crate::digest`'s, and it checks that `uri` is the target the request line
//! named and that no count is used twice under one nonce: a request that gets
//! any of those wrong is a `400`, which no cell expects.
//!
//! [`AuthGate::rules`] scripts what no Docker server can be timed into: a nonce
//! that runs out between two requests, or right as an upload arrives.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard};

use cmdr_fs::ignore_poison::IgnorePoison;
use md5::Digest as _;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::fake_dav::FakeDav;
use super::fake_uploads::linger;
use crate::digest::parse_challenges;

/// What the gate's 401 offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Offers {
    Basic,
    Digest,
    /// One header naming both, Digest first.
    DigestAndBasic,
    /// This header and nothing the gate would let in.
    Only(&'static str),
    /// This header, from a server that takes Basic without saying so.
    BasicUnsaid(&'static str),
    /// A 401 with no `WWW-Authenticate`, from a server that takes Basic.
    Unnamed,
    /// The same bare 401 to a request with no sign-in, and Digest only once a
    /// Basic one was refused.
    DigestOnceRefused,
}

/// How a server gets a Digest sign-in wrong that Basic would have got through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Breaks {
    /// Turns the right password down with a 401 and a new nonce: an account the
    /// server's Digest list doesn't have.
    Refuses,
    /// The same, handing back the nonce the request was signed with.
    RefusesTheSameNonce,
    /// A 400: a proxy rewrote the path, so the signed `uri` isn't the target.
    BadRequest,
    /// `stale=true`, every time.
    SaysStale,
    /// Closes the connection, with no answer.
    Drops,
}

/// Which signed requests a [`Breaks`] is for.
#[derive(Debug, Clone, Copy)]
pub(super) struct BrokenDigest {
    pub how: Breaks,
    /// Only this method, or every one.
    pub method: Option<&'static str>,
    /// Only targets that start with this.
    pub within: &'static str,
}

/// What the gate does right now.
pub(super) struct Rules {
    pub offers: Offers,
    pub password: String,
    /// A request that only reads is let in ❗ whatever its `Authorization` says,
    /// unread: what Apache does with a `Require` inside
    /// `<LimitExcept GET HEAD OPTIONS PROPFIND>`.
    pub guests_may_look: bool,
    /// A folder or file (as a request target) this account may not touch, refused the
    /// way Apache refuses it: a 401 with a new nonce, and no `stale`.
    pub closed: Option<&'static str>,
    /// A Basic sign-in the gate turns down gets this instead of its 401: a proxy that
    /// limits how often one may be tried, which judged no password.
    pub refuses_basic_with: Option<(u16, &'static str)>,
    /// A folder inside the `closed` one that this account may touch after all.
    pub open: Option<&'static str>,
    /// A folder that offers something else than the rest.
    pub offers_in: Option<(&'static str, Offers)>,
    /// Signed requests that get a wrong answer.
    pub broken: Option<BrokenDigest>,
    /// The body of a PROPFIND's 207 to a signed request is no `multistatus`.
    pub garbles_signed_listings: bool,
    /// How many more signed requests are refused with `stale=true`, whatever
    /// nonce and ❗ whatever password they were signed with.
    pub stale_answers: usize,
    /// A signed upload is refused with `stale=true`, but not the empty `PUT` that only
    /// asks: a server that judges the nonce once the body is in, by when it ran out.
    pub uploads_outlive_nonces: bool,
    /// The next request with this method gets a 503, its sign-in unread. Once.
    pub breaks_at: Option<&'static str>,
    /// A `PUT` that names no length gets a 411, its sign-in unread: a proxy in
    /// front, which judges the request before anyone asks who sent it.
    pub wants_lengths: bool,
    /// A refusal goes out off the request's head, its body unread, as a real
    /// server's does. Otherwise the gate reads the body first.
    pub refuses_off_the_head: bool,
    /// Whether an expired nonce is refused with `stale=true`.
    pub says_stale: bool,
    /// Every accepted answer hands out the next nonce, and retires this one.
    pub hands_out_next: bool,
    /// The nonce runs out as the next request with this method arrives. Once.
    pub expires_at: Option<&'static str>,
    /// The realm this folder (as a request target) signs in to, where it's not the
    /// rest's: Apache's `AuthName` inside a nested `<Directory>`.
    pub realm_of: Option<(&'static str, &'static str)>,
    /// A PROPFIND of a path with no trailing slash is a redirect to one with it.
    pub redirects_slashless: bool,
    /// The generation of nonces that's good now; every earlier one has expired.
    generation: u32,
    /// How many nonces were issued. ❗ Each is its own, as a real server's are.
    issued: u32,
    used: HashSet<(String, String)>,
    seen: Vec<Seen>,
}

impl Rules {
    /// Every nonce handed out so far runs out.
    pub(super) fn expire(&mut self) {
        self.generation += 1;
    }

    fn issue(&mut self) -> String {
        self.issued += 1;
        format!("nonce {}, no. {}", self.generation, self.issued)
    }

    fn is_good(&self, nonce: &str) -> bool {
        nonce.starts_with(&format!("nonce {},", self.generation))
    }
}

/// One request as it arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Seen {
    pub method: String,
    pub target: String,
    pub authorization: Option<String>,
    pub cookie: Option<String>,
    /// The `If` header (RFC 4918 § 10.4).
    pub condition: Option<String>,
    /// Whether its body came without a length.
    pub lengthless: bool,
    /// The status the gate itself answered, or `None` when it let it in.
    pub refused: Option<u16>,
}

impl Seen {
    pub(super) fn is_signed(&self) -> bool {
        self.authorization
            .as_deref()
            .is_some_and(|value| value.starts_with("Digest "))
    }

    pub(super) fn is_basic(&self) -> bool {
        self.authorization
            .as_deref()
            .is_some_and(|value| value.to_ascii_lowercase().starts_with("basic "))
    }
}

/// The realm, with everything in it a quoted string has to carry.
const REALM: &str = r#"the "gate", Basic one"#;

pub(super) struct AuthGate {
    pub(super) port: u16,
    pub(super) dav: FakeDav,
    rules: Arc<Mutex<Rules>>,
}

impl AuthGate {
    pub(super) async fn start(offers: Offers) -> Self {
        let dav = FakeDav::start().await;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("binding the gate");
        let port = listener.local_addr().expect("the gate's address").port();
        let rules = Arc::new(Mutex::new(Rules {
            offers,
            password: super::testing::FIXTURE_PASSWORD.to_string(),
            guests_may_look: false,
            closed: None,
            refuses_basic_with: None,
            open: None,
            offers_in: None,
            broken: None,
            garbles_signed_listings: false,
            stale_answers: 0,
            uploads_outlive_nonces: false,
            breaks_at: None,
            wants_lengths: false,
            refuses_off_the_head: false,
            says_stale: true,
            hands_out_next: false,
            expires_at: None,
            realm_of: None,
            redirects_slashless: false,
            generation: 1,
            issued: 0,
            used: HashSet::new(),
            seen: Vec::new(),
        }));
        let (shared, upstream) = (Arc::clone(&rules), dav.port());
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(answer(socket, upstream, Arc::clone(&shared)));
            }
        });
        Self { port, dav, rules }
    }

    /// The rules, to change or read. ❗ Never held across an `await`.
    pub(super) fn rules(&self) -> MutexGuard<'_, Rules> {
        self.rules.lock_ignore_poison()
    }

    /// Every request since the last call.
    pub(super) fn take_seen(&self) -> Vec<Seen> {
        std::mem::take(&mut self.rules().seen)
    }
}

/// One connection, one request.
async fn answer(mut socket: TcpStream, upstream: u16, rules: Arc<Mutex<Rules>>) {
    let mut request = Vec::new();
    let Some(head_end) = read_until(&mut socket, &mut request, head_end).await else {
        return;
    };
    let head = String::from_utf8_lossy(&request[..head_end]).into_owned();
    let off_the_head = rules.lock_ignore_poison().refuses_off_the_head;
    if !off_the_head && read_until(&mut socket, &mut request, request_end).await.is_none() {
        return;
    }
    let mut words = head.split_whitespace();
    let method = words.next().unwrap_or_default().to_string();
    let target = words.next().unwrap_or_default().to_string();
    let headers = |wanted: &str| -> Vec<String> {
        head.lines()
            .skip(1)
            .take_while(|line| !line.is_empty())
            .filter_map(|line| line.split_once(':'))
            .filter(|(name, _)| name.eq_ignore_ascii_case(wanted))
            .map(|(_, value)| value.trim().to_string())
            .collect()
    };
    let authorizations = headers("authorization");
    let judged = rules.lock_ignore_poison().judge(Seen {
        method: method.clone(),
        target: target.clone(),
        authorization: authorizations.first().cloned(),
        cookie: headers("cookie").pop(),
        condition: headers("if").pop(),
        lengthless: !headers("transfer-encoding").is_empty(),
        refused: None,
    });
    assert!(
        authorizations.len() <= 1,
        "two sign-ins on one request: {method} {target}"
    );
    match judged {
        Err(reply) => {
            let _ = socket.write_all(reply.as_bytes()).await;
            linger(&mut socket).await;
        }
        Ok(extra) => {
            if read_until(&mut socket, &mut request, request_end).await.is_none() {
                return;
            }
            let mut dav = TcpStream::connect(("127.0.0.1", upstream))
                .await
                .expect("the fake behind the gate");
            dav.write_all(&request).await.expect("passing the request on");
            let mut reply = Vec::new();
            let _ = dav.read_to_end(&mut reply).await;
            // The gate's own header goes in after the status line.
            let status_line = reply.windows(2).position(|w| w == b"\r\n").map_or(0, |at| at + 2);
            let _ = socket.write_all(&reply[..status_line]).await;
            let _ = socket.write_all(extra.as_bytes()).await;
            let _ = socket.write_all(&reply[status_line..]).await;
        }
    }
    let _ = socket.shutdown().await;
}

/// Reads on into `bytes` until `end` finds where the wanted part of the request
/// stops. `None` when the client goes first.
async fn read_until(
    socket: &mut TcpStream,
    bytes: &mut Vec<u8>,
    end: impl Fn(&[u8]) -> Option<usize>,
) -> Option<usize> {
    let mut chunk = [0u8; 16 * 1024];
    loop {
        if let Some(at) = end(bytes) {
            return Some(at);
        }
        let read = socket.read(&mut chunk).await.ok().filter(|&read| read > 0)?;
        bytes.extend_from_slice(&chunk[..read]);
    }
}

/// Where a request's headers end, their blank line included.
fn head_end(bytes: &[u8]) -> Option<usize> {
    bytes.windows(4).position(|w| w == b"\r\n\r\n").map(|at| at + 4)
}

/// Where the whole request ends: past the length it names, or the last chunk of
/// a body that names none.
pub(super) fn request_end(bytes: &[u8]) -> Option<usize> {
    let body = head_end(bytes)?;
    let head = String::from_utf8_lossy(&bytes[..body]).to_ascii_lowercase();
    let header = |name: &str| {
        head.lines()
            .find_map(|line| Some(line.strip_prefix(name)?.trim().to_string()))
    };
    let end = if header("transfer-encoding:").is_some() {
        let mut at = body;
        loop {
            let line = at + bytes.get(at..)?.windows(2).position(|w| w == b"\r\n")?;
            let size = std::str::from_utf8(&bytes[at..line]).ok()?;
            let size = usize::from_str_radix(size, 16).expect("the client frames its chunks");
            at = line + 2 + size + 2;
            if size == 0 {
                break at;
            }
        }
    } else {
        body + header("content-length:")
            .and_then(|length| length.parse().ok())
            .unwrap_or(0)
    };
    (bytes.len() >= end).then_some(end)
}

fn status(code: u16, reason: &str, headers: &str) -> String {
    format!("HTTP/1.1 {code} {reason}\r\n{headers}Content-Length: 0\r\nConnection: close\r\n\r\n")
}

impl Rules {
    /// `Ok` lets the request in, with a header to add to its answer; `Err` is
    /// the answer.
    fn judge(&mut self, mut request: Seen) -> Result<String, String> {
        let (method, target) = (request.method.as_str(), request.target.as_str());
        if self.expires_at == Some(method) {
            self.expires_at = None;
            self.expire();
        }
        let judged = if self.breaks_at == Some(method) {
            self.breaks_at = None;
            Err((503, status(503, "Service Unavailable", "")))
        } else if self.wants_lengths && request.lengthless {
            Err((411, status(411, "Length Required", "")))
        } else if self.uploads_outlive_nonces && method == "PUT" && request.condition.is_none() && request.is_signed() {
            Err(self.challenge(self.offers, REALM, true))
        } else {
            self.sign_in(method, target, request.authorization.as_deref())
        };
        let signed = request.is_signed();
        let judged = match judged {
            Ok(_) if self.garbles_signed_listings && method == "PROPFIND" && signed => {
                Err((207, status(207, "Multi-Status", "")))
            }
            Ok(_) if self.redirects_slashless && method == "PROPFIND" && !target.ends_with('/') => Err((
                301,
                status(301, "Moved Permanently", &format!("Location: {target}/\r\n")),
            )),
            other => other,
        };
        request.refused = judged.as_ref().err().map(|(code, _)| *code);
        self.seen.push(request);
        judged.map_err(|(_, reply)| reply)
    }

    fn sign_in(&mut self, method: &str, target: &str, authorization: Option<&str>) -> Result<String, (u16, String)> {
        if self.guests_may_look && matches!(method, "PROPFIND" | "GET" | "HEAD" | "OPTIONS") {
            return Ok(String::new());
        }
        let realm = match self.realm_of {
            Some((folder, realm)) if target.starts_with(folder) => realm,
            _ => REALM,
        };
        let offers = match self.offers_in {
            Some((folder, offers)) if target.starts_with(folder) => offers,
            _ => self.offers,
        };
        let within = |folder: Option<&str>| folder.is_some_and(|folder| target.starts_with(folder));
        let closed = within(self.closed) && !within(self.open);
        let Some(authorization) = authorization else {
            // A session opened for nobody, which must not ride a signed request.
            let cookie = "Set-Cookie: session=nobody; Path=/\r\n";
            if offers == Offers::DigestOnceRefused {
                return Err((401, status(401, "Unauthorized", cookie)));
            }
            let (code, reply) = self.challenge(offers, realm, false);
            return Err((code, reply.replacen("\r\n", &format!("\r\n{cookie}"), 1)));
        };
        if authorization.starts_with("Basic ") {
            let expected = cmdr_http::client_builder()
                .build()
                .expect("a client with no TLS options is infallible")
                .get("http://gate/")
                .basic_auth(super::testing::FIXTURE_USER, Some(&self.password))
                .build()
                .expect("a request built from constants");
            let takes_basic = matches!(
                offers,
                Offers::Basic | Offers::DigestAndBasic | Offers::BasicUnsaid(_) | Offers::Unnamed
            );
            return if takes_basic && !closed && expected.headers()["authorization"] == authorization {
                Ok(String::new())
            } else if let Some((code, reason)) = self.refuses_basic_with {
                Err((code, status(code, reason, "")))
            } else {
                Err(self.challenge(offers, realm, false))
            };
        }
        if !matches!(
            offers,
            Offers::Digest | Offers::DigestAndBasic | Offers::DigestOnceRefused
        ) {
            return Err(self.challenge(offers, realm, false));
        }
        let answer = parse_challenges([authorization.as_bytes()]).remove(0);
        let field = |name: &str| {
            answer
                .params
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| String::from_utf8_lossy(value).into_owned())
                .unwrap_or_default()
        };
        let bad = |why: &str| Err((400, status(400, "Bad Request", &format!("X-Why: {why}\r\n"))));
        if field("uri") != target {
            return bad("the uri isn't the target");
        }
        if !self.used.insert((field("nonce"), field("nc"))) {
            return bad("a count came twice");
        }
        if self.stale_answers > 0 {
            self.stale_answers -= 1;
            return Err(self.challenge(offers, realm, true));
        }
        let broken = self
            .broken
            .filter(|broken| broken.method.is_none_or(|only| only == method) && target.starts_with(broken.within));
        match broken.map(|broken| broken.how) {
            Some(Breaks::Refuses) => return Err(self.challenge(offers, realm, false)),
            Some(Breaks::RefusesTheSameNonce) => {
                return Err(challenge_with(offers, realm, &field("nonce"), false));
            }
            Some(Breaks::BadRequest) => return bad("a proxy rewrote the path"),
            Some(Breaks::Drops) => return Err((0, String::new())),
            Some(Breaks::SaysStale) => return Err(self.challenge(offers, realm, true)),
            None => {}
        }
        let hash = |text: String| {
            md5::Md5::digest(text.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        };
        let account = hash(format!("{}:{realm}:{}", super::testing::FIXTURE_USER, self.password));
        let request = hash(format!("{method}:{target}"));
        let expected = hash(format!(
            "{account}:{}:{}:{}:auth:{request}",
            field("nonce"),
            field("nc"),
            field("cnonce")
        ));
        if field("username") != super::testing::FIXTURE_USER || field("realm") != realm || field("response") != expected
        {
            return Err(self.challenge(offers, realm, false));
        }
        if closed {
            return Err(self.challenge(offers, realm, false));
        }
        if !self.is_good(&field("nonce")) {
            let says_stale = self.says_stale;
            return Err(self.challenge(offers, realm, says_stale));
        }
        if !self.hands_out_next {
            return Ok(String::new());
        }
        self.expire();
        Ok(format!(
            "Authentication-Info: qop=auth, nextnonce=\"{}\"\r\n",
            self.issue()
        ))
    }

    /// A 401 with a nonce of its own.
    fn challenge(&mut self, offers: Offers, realm: &str, stale: bool) -> (u16, String) {
        let nonce = self.issue();
        challenge_with(offers, realm, &nonce, stale)
    }
}

/// The 401 a server offering `offers` answers.
fn challenge_with(offers: Offers, realm: &str, nonce: &str, stale: bool) -> (u16, String) {
    let digest = format!(
        "Digest realm=\"{}\", nonce=\"{}\", algorithm=MD5, qop=\"auth\"{}",
        realm.replace('"', "\\\""),
        nonce,
        if stale { ", stale=true" } else { "" }
    );
    let offered = match offers {
        Offers::Basic => "Basic realm=\"gate\"".to_string(),
        Offers::Digest | Offers::DigestOnceRefused => digest,
        Offers::DigestAndBasic => format!("{digest}, Basic realm=\"gate\""),
        Offers::Only(header) | Offers::BasicUnsaid(header) => header.to_string(),
        Offers::Unnamed => return (401, status(401, "Unauthorized", "")),
    };
    (
        401,
        status(401, "Unauthorized", &format!("WWW-Authenticate: {offered}\r\n")),
    )
}
