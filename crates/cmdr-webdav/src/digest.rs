//! Digest sign-in (RFC 7616, and the RFC 2617 and RFC 2069 forms older servers
//! still speak): reading `WWW-Authenticate`, picking the scheme, and signing.
//!
//! Pure: no `reqwest`, no clock of its own. `transport/sign_in.rs` sends what
//! this signs and hands back what the server answered. Why it's shaped this way, and
//! what stays unsupported: `DETAILS.md` § "Digest".
//!
//! ❗ Everything here is a secret or derived from one: ❌ no type that holds a
//! nonce or an answer is `Debug` in a shipped build, and nothing here logs.
//!
//! Bytes, not `str`: a server may send a realm in Latin-1, and it has to come
//! back exactly as it went out, in the header and in the hash.

use std::time::{Duration, Instant};

use sha2::Digest as _;

/// How long after its last sign of life a nonce is trusted for an upload that
/// can't be sent twice. ❗ Under 30 s: Apache hands out the next nonce
/// (`Authentication-Info`) only in the last 30 s of the old one's life
/// (`NEXTNONCE_DELTA` in `mod_auth_digest.c`), so within that window an
/// answer that brought none says the nonce has at least 30 s left.
pub(crate) const NONCE_TRUST: Duration = Duration::from_secs(25);

/// One challenge of a `WWW-Authenticate` answer (RFC 9110 § 11.6.1): its scheme
/// and its parameters, names and scheme lower-cased, values unquoted.
#[cfg_attr(any(test, feature = "fuzzing"), derive(Debug, PartialEq, Eq))]
pub(crate) struct Challenge {
    pub(crate) scheme: String,
    pub(crate) params: Vec<(String, Vec<u8>)>,
}

impl Challenge {
    /// The parameter `name`, the first when a server repeats it.
    fn param(&self, name: &str) -> Option<&[u8]> {
        self.params
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_slice())
    }

    fn says(&self, name: &str, value: &str) -> bool {
        self.param(name)
            .is_some_and(|found| found.eq_ignore_ascii_case(value.as_bytes()))
    }
}

/// Every challenge in an answer's `WWW-Authenticate` headers, in order: one
/// header may carry several, and an answer may carry several headers.
pub(crate) fn parse_challenges<'a>(headers: impl IntoIterator<Item = &'a [u8]>) -> Vec<Challenge> {
    let mut challenges: Vec<Challenge> = Vec::new();
    for header in headers {
        // ❗ Per header: a parameter never belongs to a scheme an earlier header
        // named.
        let first = challenges.len();
        let mut rest = Cursor { bytes: header, at: 0 };
        while rest.skip_separators() {
            let name = rest.token();
            if name.is_empty() {
                // Not a grammar this could follow: step over one element.
                rest.skip_element();
                continue;
            }
            let after_name = rest.at;
            rest.skip_spaces();
            if rest.eat(b'=') {
                rest.skip_spaces();
                let value = rest.value();
                if let Some(challenge) = challenges[first..].last_mut() {
                    challenge.params.push((lower(name), value));
                }
                continue;
            }
            challenges.push(Challenge {
                scheme: lower(name),
                params: Vec::new(),
            });
            if rest.at > after_name {
                rest.skip_token68();
            }
        }
    }
    challenges
}

fn lower(token: &[u8]) -> String {
    String::from_utf8_lossy(token).to_ascii_lowercase()
}

/// A `tchar` (RFC 9110 § 5.6.2): what a scheme, a parameter name, and an
/// unquoted value are made of.
fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn eat(&mut self, byte: u8) -> bool {
        let found = self.peek() == Some(byte);
        self.at += usize::from(found);
        found
    }

    fn take_while(&mut self, wanted: impl Fn(u8) -> bool) -> &'a [u8] {
        let from = self.at;
        while self.peek().is_some_and(&wanted) {
            self.at += 1;
        }
        &self.bytes[from..self.at]
    }

    fn skip_spaces(&mut self) {
        self.take_while(|byte| matches!(byte, b' ' | b'\t'));
    }

    /// Past spaces and commas, a list's empty elements included. Whether
    /// anything is left.
    fn skip_separators(&mut self) -> bool {
        self.take_while(|byte| matches!(byte, b' ' | b'\t' | b','));
        self.peek().is_some()
    }

    fn token(&mut self) -> &'a [u8] {
        self.take_while(is_token_byte)
    }

    /// A parameter's value: a quoted string, unquoted, or everything up to the
    /// next comma or space (looser than a token, so `nonce=ab/c==` reads whole).
    fn value(&mut self) -> Vec<u8> {
        if self.eat(b'"') {
            return self.quoted_rest();
        }
        self.take_while(|byte| !matches!(byte, b' ' | b'\t' | b',')).to_vec()
    }

    /// The rest of a quoted string whose opening quote is behind us, escapes
    /// undone. One that never closes runs to the end.
    fn quoted_rest(&mut self) -> Vec<u8> {
        let mut value = Vec::new();
        while let Some(byte) = self.peek() {
            self.at += 1;
            match byte {
                b'"' => break,
                b'\\' => {
                    let Some(escaped) = self.peek() else { break };
                    self.at += 1;
                    value.push(escaped);
                }
                plain => value.push(plain),
            }
        }
        value
    }

    /// Past a scheme's `token68` credentials (`Negotiate YII…==`), when that's
    /// what comes next, so they don't read as another scheme's name.
    fn skip_token68(&mut self) {
        let from = self.at;
        self.take_while(|byte| byte.is_ascii_alphanumeric() || b"-._~+/".contains(&byte));
        self.take_while(|byte| byte == b'=');
        let ended = self.at;
        self.skip_spaces();
        if ended == from || !matches!(self.peek(), None | Some(b',')) {
            self.at = from;
        }
    }

    /// Past one list element that isn't a challenge or a parameter, quoted
    /// commas included. Always moves.
    fn skip_element(&mut self) {
        while let Some(byte) = self.peek() {
            self.at += 1;
            match byte {
                b',' => return,
                b'"' => drop(self.quoted_rest()),
                _ => {}
            }
        }
    }
}

/// How a 401 says to sign in. Which one Cmdr takes is `transport/sign_in.rs`'s.
pub(crate) enum SignInOffer {
    /// Basic, and no Digest Cmdr can answer.
    Basic,
    /// Basic, and a Digest challenge Cmdr can answer.
    BasicOrDigest(DigestChallenge),
    /// No Basic, and a Digest challenge Cmdr can answer.
    Digest(DigestChallenge),
    /// No Basic, and a Digest Cmdr can't answer: one that insists on `auth-int`
    /// or an unknown algorithm. ❗ Its own case, because a server that says Digest
    /// asked not to be sent the password.
    UnanswerableDigest,
    /// Neither: other schemes only (NTLM, Bearer), or none named at all. Such a
    /// server may still take Basic, so only a refused one settles it.
    Neither,
}

impl SignInOffer {
    pub(crate) fn read<'a>(headers: impl IntoIterator<Item = &'a [u8]>) -> Self {
        let challenges = parse_challenges(headers);
        let basic = challenges.iter().any(|challenge| challenge.scheme == "basic");
        match DigestChallenge::strongest(&challenges) {
            Some(digest) if basic => Self::BasicOrDigest(digest),
            None if basic => Self::Basic,
            Some(digest) => Self::Digest(digest),
            None if challenges.iter().any(|challenge| challenge.scheme == "digest") => Self::UnanswerableDigest,
            None => Self::Neither,
        }
    }

    /// Whether Basic is among the schemes.
    pub(crate) fn names_basic(&self) -> bool {
        matches!(self, Self::Basic | Self::BasicOrDigest(_))
    }
}

/// The hash functions Cmdr answers with, weakest first.
///
/// ❌ No SHA-512-256: RFC 7616's own example of it (§ 3.9.2) was computed with a
/// truncated SHA-512 instead, so what a server means by the name is a guess
/// (verified by recomputing that example's `username` hash both ways, 2026-12-22).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(test, derive(Debug))]
enum Hash {
    Md5,
    Sha256,
}

impl Hash {
    /// The hash of `parts` joined by colons, in lower-case hex: the one shape
    /// every value in Digest has.
    fn of(self, parts: &[&[u8]]) -> String {
        let joined = parts.join(&b':');
        match self {
            Self::Md5 => hex(&md5::Md5::digest(&joined)),
            Self::Sha256 => hex(&sha2::Sha256::digest(&joined)),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A Digest challenge Cmdr can answer.
pub(crate) struct DigestChallenge {
    realm: Vec<u8>,
    nonce: Vec<u8>,
    opaque: Option<Vec<u8>>,
    hash: Hash,
    /// A `-sess` algorithm: the account's hash is mixed with the nonce and the
    /// client's own before it signs anything.
    session: bool,
    /// `algorithm` as the server spelled it, echoed. `None` when it named none,
    /// which means MD5 and is answered by naming none either.
    algorithm: Option<Vec<u8>>,
    /// Whether the server offered `qop=auth`. Without it the answer is RFC
    /// 2069's: no client nonce and no count.
    qop: bool,
    /// The server refused the nonce, not the password.
    stale: bool,
    /// The server reads `username*` (RFC 7616 § 3.4), its way to a name that
    /// isn't ASCII.
    utf8: bool,
    /// The server wants the username hashed (RFC 7616 § 3.4.4).
    userhash: bool,
}

impl DigestChallenge {
    /// The strongest one Cmdr can answer, the server's first among equals.
    fn strongest(challenges: &[Challenge]) -> Option<Self> {
        let mut best: Option<Self> = None;
        for digest in challenges.iter().filter_map(Self::read) {
            if best.as_ref().is_none_or(|held| digest.hash > held.hash) {
                best = Some(digest);
            }
        }
        best
    }

    fn read(challenge: &Challenge) -> Option<Self> {
        if challenge.scheme != "digest" {
            return None;
        }
        let nonce = challenge.param("nonce").filter(|nonce| !nonce.is_empty())?;
        let algorithm = challenge.param("algorithm");
        let named = algorithm.unwrap_or(b"MD5").to_ascii_lowercase();
        let (hash, session) = match named.as_slice() {
            b"md5" => (Hash::Md5, false),
            b"md5-sess" => (Hash::Md5, true),
            b"sha-256" => (Hash::Sha256, false),
            b"sha-256-sess" => (Hash::Sha256, true),
            _ => return None,
        };
        let qop = match challenge.param("qop") {
            None | Some(b"") => false,
            Some(offered) => {
                let auth = offered
                    .split(|byte| *byte == b',')
                    .any(|option| option.trim_ascii().eq_ignore_ascii_case(b"auth"));
                // `auth-int` alone signs the body too, which a streamed upload
                // would have to be read twice for.
                if !auth {
                    return None;
                }
                true
            }
        };
        // Without `qop` the client nonce has nowhere to go (RFC 2617 § 3.2.2), so
        // the server could never work out a session's hash.
        if session && !qop {
            return None;
        }
        Some(Self {
            realm: challenge.param("realm").unwrap_or_default().to_vec(),
            nonce: nonce.to_vec(),
            opaque: challenge.param("opaque").map(<[u8]>::to_vec),
            hash,
            session,
            algorithm: algorithm.map(<[u8]>::to_vec),
            qop,
            stale: challenge.says("stale", "true"),
            utf8: challenge.says("charset", "utf-8"),
            userhash: challenge.says("userhash", "true"),
        })
    }

    /// What the server calls the algorithm family, for a log line.
    pub(crate) fn algorithm_family(&self) -> &'static str {
        match (self.hash, self.session) {
            (Hash::Md5, false) => "MD5",
            (Hash::Md5, true) => "MD5-sess",
            (Hash::Sha256, false) => "SHA-256",
            (Hash::Sha256, true) => "SHA-256-sess",
        }
    }

    /// The `Authorization` value for one request: `method` and `uri` (the
    /// request target as it goes on the wire, path plus query, as encoded),
    /// the `count`th under this nonce.
    fn answer(&self, account: Account<'_>, method: &str, uri: &str, cnonce: &str, count: u32) -> Vec<u8> {
        let username = account.username.as_bytes();
        let mut secret = self.hash.of(&[username, &self.realm, account.password.as_bytes()]);
        if self.session {
            secret = self.hash.of(&[secret.as_bytes(), &self.nonce, cnonce.as_bytes()]);
        }
        let request = self.hash.of(&[method.as_bytes(), uri.as_bytes()]);
        let count = format!("{count:08x}");
        let response = if self.qop {
            self.hash.of(&[
                secret.as_bytes(),
                &self.nonce,
                count.as_bytes(),
                cnonce.as_bytes(),
                b"auth",
                request.as_bytes(),
            ])
        } else {
            self.hash.of(&[secret.as_bytes(), &self.nonce, request.as_bytes()])
        };

        let mut header = b"Digest ".to_vec();
        self.push_username(&mut header, username);
        push_quoted(&mut header, "realm", &self.realm);
        push_quoted(&mut header, "nonce", &self.nonce);
        push_quoted(&mut header, "uri", uri.as_bytes());
        push_quoted(&mut header, "response", response.as_bytes());
        // ❗ Unquoted, as RFC 7616 § 3.4 asks of `algorithm`, `qop`, and `nc`:
        // some servers refuse them quoted.
        if let Some(algorithm) = &self.algorithm {
            push_plain(&mut header, "algorithm", algorithm);
        }
        if let Some(opaque) = &self.opaque {
            push_quoted(&mut header, "opaque", opaque);
        }
        if self.qop {
            push_plain(&mut header, "qop", b"auth");
            push_plain(&mut header, "nc", count.as_bytes());
            push_quoted(&mut header, "cnonce", cnonce.as_bytes());
        }
        if self.userhash {
            push_plain(&mut header, "userhash", b"true");
        }
        header
    }

    /// The username, in the one spelling this server and this name call for.
    ///
    /// A name a quoted string can't carry safely goes as `username*` (RFC 5987)
    /// where the server says it reads UTF-8. Elsewhere it goes as its raw
    /// UTF-8, which is what curl sends and what most servers compare.
    fn push_username(&self, header: &mut Vec<u8>, username: &[u8]) {
        if self.userhash {
            let hashed = self.hash.of(&[username, &self.realm]);
            push_quoted(header, "username", hashed.as_bytes());
        } else if (self.utf8 && !username.is_ascii()) || username.iter().any(u8::is_ascii_control) {
            let encoded = percent_encoding::percent_encode(username, percent_encoding::NON_ALPHANUMERIC);
            push_plain(header, "username*", format!("UTF-8''{encoded}").as_bytes());
        } else {
            push_quoted(header, "username", username);
        }
    }
}

fn push_plain(header: &mut Vec<u8>, name: &str, value: &[u8]) {
    if !header.ends_with(b" ") {
        header.extend_from_slice(b", ");
    }
    header.extend_from_slice(name.as_bytes());
    header.push(b'=');
    header.extend_from_slice(value);
}

/// ❗ Escaped: a quote in a username would otherwise end its value and start
/// parameters of its own.
fn push_quoted(header: &mut Vec<u8>, name: &str, value: &[u8]) {
    let mut quoted = vec![b'"'];
    for &byte in value {
        if matches!(byte, b'"' | b'\\') {
            quoted.push(b'\\');
        }
        quoted.push(byte);
    }
    quoted.push(b'"');
    push_plain(header, name, &quoted);
}

/// Who signs.
#[derive(Clone, Copy)]
pub(crate) struct Account<'a> {
    pub(crate) username: &'a str,
    pub(crate) password: &'a str,
}

/// Which requests the server judges the sign-in of. The rest it answers
/// whatever `Authorization` says, so their answers prove nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Judged {
    Everything,
    /// All but the ones that only read: a server that lets guests look.
    Writes,
}

impl Judged {
    fn covers(self, method: &str) -> bool {
        self == Self::Everything || !matches!(method, "PROPFIND" | "GET" | "HEAD" | "OPTIONS")
    }
}

/// One signed request, for the session to judge the answer to it by.
pub(crate) struct Signature {
    /// The `Authorization` value.
    pub(crate) header: Vec<u8>,
    nonce: Vec<u8>,
    /// The realm it was signed for: a refusal naming another one never judged it.
    realm: Vec<u8>,
    /// ❗ When it was SIGNED: a server judges the nonce as the request arrives,
    /// so an upload's answer an hour later says nothing newer.
    at: Instant,
    /// Whether the server had already taken this nonce from us.
    proven: bool,
    /// Whether the nonce had been sitting for longer than [`NONCE_TRUST`].
    aged: bool,
    /// Whether the server reads the sign-in on such a request at all.
    judged: bool,
    /// Whether it's a download, which a server may hand to anyone while it asks
    /// a PROPFIND to sign in (`mod_dav`'s documented `Require method GET POST OPTIONS`).
    download: bool,
}

/// What a 401 to a signed request means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The server says so itself (`stale=true`): the nonce ran out, the
    /// password is fine.
    Stale,
    /// A nonce the server had taken before was turned down for a new one, by a
    /// server that doesn't say why, or the request was signed for another
    /// folder's realm. Worth signing once more. ❗ Only perhaps: Apache refuses a
    /// folder this account may not touch the same way.
    PerhapsExpired,
    /// The account was refused. ❗ Signing again is another failed sign-in, which
    /// some servers count towards a lockout.
    Final,
}

/// One client's Digest sign-in: the nonce in use and what's known about it.
/// Shared by every request in flight, so the caller keeps it behind a lock.
pub(crate) struct DigestSession {
    challenge: DigestChallenge,
    judged: Judged,
    /// Requests signed under this nonce. ❗ A server may refuse a count it has
    /// seen, so it only ever goes up, and starts over with a new nonce.
    count: u32,
    /// The client nonce a `-sess` algorithm mixes into its hash. ❗ One per
    /// nonce: a server may work the hash out from the first or from each.
    session_cnonce: String,
    /// Whether the server has taken this nonce from us.
    proven: bool,
    /// The last moment the nonce is known to have been good: issued, or signed
    /// with and taken.
    alive_at: Instant,
}

impl DigestSession {
    pub(crate) fn new(challenge: DigestChallenge, judged: Judged, now: Instant) -> Self {
        Self {
            challenge,
            judged,
            count: 0,
            session_cnonce: fresh_cnonce(),
            proven: false,
            alive_at: now,
        }
    }

    /// Signs one request ([`DigestChallenge::answer`]).
    pub(crate) fn sign(&mut self, account: Account<'_>, method: &str, uri: &str, now: Instant) -> Signature {
        self.count = self.count.saturating_add(1);
        let cnonce = if self.challenge.session {
            self.session_cnonce.clone()
        } else {
            fresh_cnonce()
        };
        Signature {
            header: self.challenge.answer(account, method, uri, &cnonce, self.count),
            nonce: self.challenge.nonce.clone(),
            realm: self.challenge.realm.clone(),
            at: now,
            proven: self.proven,
            aged: !self.is_fresh(now),
            judged: self.judged.covers(method),
            download: matches!(method, "GET" | "HEAD"),
        }
    }

    /// The server answered `signature` with anything but a refusal of it; `info`
    /// is that answer's `Authentication-Info`, which may name the nonce to use from
    /// here on.
    pub(crate) fn accepted(&mut self, signature: &Signature, info: Option<&[u8]>) {
        // A nonce another request has replaced since says nothing about this one,
        // and neither does an answer a guest would have got.
        if signature.nonce != self.challenge.nonce || !signature.judged {
            return;
        }
        self.proven = true;
        // ❗ Not a download's: the server may never have read its sign-in, and an
        // upload would then stream on a nonce that ran out during the downloads.
        // Asking first costs that upload one small request.
        if !signature.download {
            self.alive_at = self.alive_at.max(signature.at);
        }
        // ❗ Not under `-sess`: whether the hash moves to the new nonce is
        // unsettled between servers, and a client may always wait to be asked.
        if self.challenge.session {
            return;
        }
        let next = info.and_then(next_nonce).filter(|next| *next != self.challenge.nonce);
        if let Some(next) = next {
            self.challenge.nonce = next;
            self.count = 0;
            self.alive_at = signature.at;
        }
    }

    /// The server answered `signature` with a 401 carrying `headers`: moves to
    /// the nonce it offers, and says whether signing again can help.
    pub(crate) fn refused<'a>(
        &mut self,
        signature: &Signature,
        headers: impl IntoIterator<Item = &'a [u8]>,
    ) -> Refusal {
        let Some(offered) = DigestChallenge::strongest(&parse_challenges(headers)) else {
            return Refusal::Final;
        };
        let current = signature.nonce == self.challenge.nonce;
        let renewed = offered.nonce != signature.nonce;
        // ❗ Where guests may look, the nonce the connect brought can sit unproven
        // for as long as nobody writes, so its age has to speak for it. Elsewhere
        // unproven means the last answer was a refusal of the account.
        let ran_out_unproven = self.judged == Judged::Writes && signature.aged;
        // ❗ A folder may have a realm of its own, and one that refused this account
        // leaves its challenge here: the next folder's refusal is then about the
        // realm, ❌ not about the account.
        let another_realm = offered.realm != signature.realm;
        let refusal = if offered.stale {
            Refusal::Stale
        } else if renewed && (signature.proven || (current && self.proven) || ran_out_unproven || another_realm) {
            Refusal::PerhapsExpired
        } else {
            Refusal::Final
        };
        // ❗ `renewed` too: a late answer naming the nonce it was signed with must
        // not bring that one back over a newer one.
        if renewed && offered.nonce != self.challenge.nonce {
            *self = Self::new(offered, self.judged, signature.at);
        }
        refusal
    }

    pub(crate) fn judged(&self) -> Judged {
        self.judged
    }

    /// Whether the nonce was good recently enough ([`NONCE_TRUST`]) to send a
    /// body under it that can't be sent again.
    pub(crate) fn is_fresh(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.alive_at) < NONCE_TRUST
    }

    /// Makes the nonce look `by` older, for a cell that can't wait it out.
    #[cfg(test)]
    pub(crate) fn age(&mut self, by: Duration) {
        self.alive_at = self.alive_at.checked_sub(by).expect("the machine has been up longer");
    }
}

/// `nextnonce` from an `Authentication-Info` value (RFC 7616 § 3.5): the same
/// parameters a challenge has, with no scheme before them.
fn next_nonce(info: &[u8]) -> Option<Vec<u8>> {
    let as_challenge = [b"digest ".as_slice(), info].concat();
    parse_challenges([as_challenge.as_slice()])
        .iter()
        .find_map(|challenge| challenge.param("nextnonce"))
        .filter(|next| !next.is_empty())
        .map(<[u8]>::to_vec)
}

/// 122 random bits, the way the rest of the app makes an unguessable name.
fn fresh_cnonce() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

#[cfg(test)]
#[path = "digest_test.rs"]
mod digest_test;
