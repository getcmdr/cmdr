//! How a [`WebdavClient`] says who it is, on every request it sends: Basic, or a
//! Digest answer worked out per request. `digest.rs` does the arithmetic, pure;
//! this sends, reads the refusals, and sends again. `DETAILS.md` § "Digest".
//!
//! Where a plain `http` server offers both, Digest goes first, so the password
//! stays off the wire, and [`BasicFallback`] is the way back for a server whose
//! Digest doesn't work. ❗ A client without one can't send the password at all.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use log::debug;
use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH, HeaderName, HeaderValue, WWW_AUTHENTICATE};
use reqwest::{Method, Request, RequestBuilder, Response, StatusCode};
use url::{Position, Url};

use super::{Depth, MAX_PROBE_BODY, REQUEST_BUDGET, WebdavClient, method, probe_request};
use crate::digest::{Account, DigestChallenge, DigestSession, Judged, Refusal, SignInOffer, Signature};
use crate::errors::{NonceRanOut, WebdavConnectError};
use crate::propfind::PropfindEntry;
use cmdr_fs::ignore_poison::IgnorePoison;

/// Where a Digest server hands out the nonce to use next (RFC 7616 § 3.5).
const AUTHENTICATION_INFO: HeaderName = HeaderName::from_static("authentication-info");

/// Basic or Digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scheme {
    Basic,
    Digest,
}

/// How this client says who it is. The connect probe decides, and only a
/// [`BasicFallback`] changes it afterwards.
pub(super) enum Auth {
    /// The password on every request, without waiting to be asked.
    Basic,
    /// An answer worked out from the password, the server's nonce, and the
    /// request itself (`digest.rs`).
    Digest(Box<DigestSignIn>),
}

impl Auth {
    /// What the next request goes out with.
    fn scheme(&self) -> Scheme {
        match self {
            Self::Digest(sign_in) if !sign_in.fell_back() => Scheme::Digest,
            Self::Digest(_) | Self::Basic => Scheme::Basic,
        }
    }
}

pub(super) struct DigestSignIn {
    pub(super) session: Mutex<DigestSession>,
    /// The collection the probe signed in at, so a PROPFIND of it again tests the
    /// sign-in and nothing else, where the server judges one.
    proven_at: Url,
    /// ❗ Only where the connect saw the server offer Basic beside Digest. `None`
    /// is a server that never needs to see the password, and never does.
    fallback: Option<BasicFallback>,
}

impl DigestSignIn {
    /// Whether this client is on Basic by now.
    fn fell_back(&self) -> bool {
        self.fallback.as_ref().is_some_and(BasicFallback::is_taken)
    }

    /// Whether a streamed `PUT` goes out over Basic.
    fn streams_over_basic(&self) -> bool {
        self.fallback.as_ref().is_some_and(|fallback| {
            fallback.is_taken() || fallback.refused_streams() >= BasicFallback::STREAMS_IN_A_ROW
        })
    }
}

/// The way back to Basic, for a server that offers both and does Digest badly.
/// Basic only ever goes out after Digest was turned down, and is stayed on only
/// once it got through where Digest hadn't.
#[derive(Default)]
pub(super) struct BasicFallback {
    /// Basic got through, so this client is on it for the rest of its life.
    taken: AtomicBool,
    /// Streamed `PUT`s turned down in a row though Digest gets the same `PUT` past the
    /// server with nothing in it.
    refused_streams: AtomicU8,
}

impl BasicFallback {
    /// How many of those it takes to try one over Basic: a server that judges a nonce
    /// only once the body is in turns down every upload longer than the nonce lives.
    /// ❗ Not the first: a nonce that ran out as the file arrived looks the same.
    const STREAMS_IN_A_ROW: u8 = 2;

    fn is_taken(&self) -> bool {
        self.taken.load(Ordering::Relaxed)
    }

    fn take(&self) {
        if !self.taken.swap(true, Ordering::Relaxed) {
            log::info!(
                target: "volume",
                "webdav: the server turns Digest down where it takes Basic, so this connection stays on Basic"
            );
        }
    }

    fn refused_streams(&self) -> u8 {
        self.refused_streams.load(Ordering::Relaxed)
    }

    /// A `PUT` that went out when `before` had been refused was refused too. ❗ The
    /// ones in flight together count once: one nonce running out under four
    /// parallel uploads is one refusal, ❌ not four in a row.
    fn stream_refused(&self, before: u8) {
        // allowed-discarded-outcome: a miss is another upload that was counted, or taken, meanwhile.
        let _ = self.refused_streams.compare_exchange(
            before,
            before.saturating_add(1),
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
    }

    fn stream_taken(&self) {
        self.refused_streams.store(0, Ordering::Relaxed);
    }
}

/// Which sign-in a volume's last client ended on, for a reconnect to use that one
/// alone. ❗ It's nobody's guess then, so a password changed meanwhile costs one
/// failed sign-in, ❌ not one per scheme.
#[derive(Default)]
pub(crate) struct LastSignIn(Mutex<Option<Arc<Auth>>>);

impl LastSignIn {
    fn scheme(&self) -> Option<Scheme> {
        self.0.lock_ignore_poison().as_ref().map(|auth| auth.scheme())
    }

    /// Remembers `auth`, and what it falls back to later on.
    pub(super) fn follow(&self, auth: &Arc<Auth>) {
        *self.0.lock_ignore_poison() = Some(Arc::clone(auth));
    }

    /// It was turned down, so the next connect finds out from the start.
    pub(super) fn forget(&self) {
        *self.0.lock_ignore_poison() = None;
    }
}

/// How often one request goes out again because the server called its nonce
/// stale: more than once for the servers whose nonces are good for one request
/// each, where parallel ones take them from each other.
const STALE_RESENDS: u32 = 3;

/// The same for the connect probe. ❗ Fewer: it's alone on a nonce handed out a
/// moment ago, so a second `stale` is a server that says it to a wrong password,
/// and every signature a failed sign-in.
const CONNECT_STALE_RESENDS: u32 = 1;

/// The `If` condition (RFC 4918 § 10.4) of a [`write_question`] and an
/// [`upload_question`]: an entity tag no resource has.
const NEVER: &str = r#"(["cmdr-only-asks"])"#;

/// Asks `folder`'s server to judge a WRITE without one happening: a `MKCOL` on a
/// collection that exists, which RFC 4918 § 9.3.1 answers with a 405.
///
/// ❗ [`NEVER`] is for the folder somebody deleted meanwhile, which the `MKCOL`
/// alone would make again (and still does on a server that ignores `If`).
/// `DETAILS.md` § "Digest" has what real servers answer.
fn write_question(client: &reqwest::Client, folder: Url) -> RequestBuilder {
    client
        .request(method("MKCOL"), folder)
        .header("If", NEVER)
        .timeout(REQUEST_BUDGET)
}

/// Asks about one upload, whose `PUT` to `target` was just turned down: the same
/// request with nothing in it. ❗ The upload's own method and name, ❌ not its folder:
/// a file this account may not write, or a name the server won't have, says nothing
/// about the sign-in, and its folder would answer as if all were well.
///
/// ❗ On a server that ignores `If` it leaves an empty file, so only for an upload that
/// failed: its caller removes whatever is at `target`.
fn upload_question(client: &reqwest::Client, target: Url) -> RequestBuilder {
    client
        .request(Method::PUT, target)
        .header("If", NEVER)
        // ❗ Named, or a server that wants a length refuses the question itself.
        .header(CONTENT_LENGTH, 0)
        .timeout(REQUEST_BUDGET)
}

/// The `WWW-Authenticate` headers an answer carries.
fn challenges(response: &Response) -> impl Iterator<Item = &[u8]> {
    response
        .headers()
        .get_all(WWW_AUTHENTICATE)
        .iter()
        .map(HeaderValue::as_bytes)
}

/// Whether `response` turned a sign-in down in a way Basic might get past: a 401
/// that offers it, or a 400, which is what a signed `uri` a proxy rewrote gets.
fn basic_may_help(response: &Response) -> bool {
    match response.status() {
        StatusCode::BAD_REQUEST => true,
        StatusCode::UNAUTHORIZED => SignInOffer::read(challenges(response)).names_basic(),
        _ => false,
    }
}

/// Whether an answer to Basic shows that the server took the sign-in, and judged
/// the request itself. ❗ Only the ones that speak of what's at the path: a 403 may be
/// about the account, a 408 or a 429 comes from a server that never looked, and a 5xx
/// from one that broke. Staying on Basic takes proof.
fn got_through(status: StatusCode) -> bool {
    status.is_success()
        || status.is_redirection()
        || matches!(
            status,
            StatusCode::NOT_FOUND
                | StatusCode::METHOD_NOT_ALLOWED
                | StatusCode::CONFLICT
                | StatusCode::GONE
                | StatusCode::PRECONDITION_FAILED
                | StatusCode::UNSUPPORTED_MEDIA_TYPE
                | StatusCode::RANGE_NOT_SATISFIABLE
                | StatusCode::UNPROCESSABLE_ENTITY
                | StatusCode::LOCKED
                | StatusCode::FAILED_DEPENDENCY
        )
}

impl WebdavClient {
    /// Signs `request`, sends it, and notes the answer's headers as the server
    /// being there. ❗ Every request that expects an answer goes out through here
    /// or through [`Self::propfind`], or it carries no sign-in at all and its
    /// bytes never count against silence.
    ///
    /// Signing waits until here because a Digest answer covers the method and
    /// the request target.
    pub(crate) async fn send(&self, request: RequestBuilder) -> Result<Response, reqwest::Error> {
        let Auth::Digest(sign_in) = &*self.auth else {
            return self.send_basic(request).await;
        };
        let (http, request) = request.build_split();
        let request = request?;
        if request.body().is_some_and(|body| body.as_bytes().is_none()) {
            self.send_streamed(sign_in, http, request).await
        } else {
            self.send_whole(sign_in, &http, request).await
        }
    }

    async fn send_basic(&self, request: RequestBuilder) -> Result<Response, reqwest::Error> {
        let response = request.basic_auth(&self.username, Some(&self.password)).send().await?;
        self.liveness.heard();
        Ok(response)
    }

    /// Sends a request whose body is in memory: over Digest, and where Digest is
    /// turned down for good, once more over Basic if this client has that way back.
    /// If Basic doesn't get through either, Digest's refusal is the answer and the
    /// client stays on Digest.
    async fn send_whole(
        &self,
        sign_in: &DigestSignIn,
        http: &reqwest::Client,
        request: Request,
    ) -> Result<Response, reqwest::Error> {
        let over_basic = |request| self.send_basic(RequestBuilder::from_parts(http.clone(), request));
        let Some(fallback) = &sign_in.fallback else {
            return Ok(self
                .send_signed(&sign_in.session, http, request, STALE_RESENDS)
                .await?
                .0);
        };
        if fallback.is_taken() {
            return over_basic(request).await;
        }
        let again = request.try_clone();
        let (refused, _) = self.send_signed(&sign_in.session, http, request, STALE_RESENDS).await?;
        let Some(again) = again.filter(|_| basic_may_help(&refused)) else {
            return Ok(refused);
        };
        let answer = over_basic(again).await?;
        if got_through(answer.status()) {
            fallback.take();
        }
        // Another request may have settled it meanwhile, and then Basic's is the
        // answer whatever it says.
        Ok(if fallback.is_taken() { answer } else { refused })
    }

    /// Sends a `PUT` whose body streams, which goes out ONCE: ❗ its nonce has to be
    /// good before the first byte does, and a refusal the file can get past is
    /// marked [`NonceRanOut`], for the engine to send it again.
    async fn send_streamed(
        &self,
        sign_in: &DigestSignIn,
        http: reqwest::Client,
        request: Request,
    ) -> Result<Response, reqwest::Error> {
        let DigestSignIn { session, proven_at, .. } = sign_in;
        // ❗ The upload's own folder, ❌ not the root: an account may be let
        // write in one and not in the other. (`join` can't fail on a URL
        // with a host.)
        let folder = request.url().join(".").unwrap_or_else(|_| proven_at.clone());
        let target = request.url().clone();
        if !sign_in.streams_over_basic() && !session.lock_ignore_poison().is_fresh(Instant::now()) {
            let judged = session.lock_ignore_poison().judged();
            let renewal = match judged {
                Judged::Everything => self
                    .propfind_request(proven_at.clone(), Depth::Zero)
                    .timeout(REQUEST_BUDGET),
                Judged::Writes => write_question(&self.http, folder.clone()),
            };
            let renewed = self.send_whole(sign_in, &self.http, renewal.build()?).await?;
            if renewed.status() == StatusCode::UNAUTHORIZED {
                // The account isn't taken any more, and streaming the
                // file at the server would only say so later.
                return Ok(renewed);
            }
            // Read out, so the connection is there for the upload.
            let _ = self.read_body(renewed, MAX_PROBE_BODY).await;
        }
        if sign_in.streams_over_basic() {
            return self.stream_over_basic(sign_in, http, request).await;
        }

        let refused_before = sign_in.fallback.as_ref().map_or(0, BasicFallback::refused_streams);
        let (mut response, refusal) = self.send_signed(session, &http, request, STALE_RESENDS).await?;
        let fallback = sign_in.fallback.as_ref().filter(|_| basic_may_help(&response));
        let worth_another_try = match refusal {
            Some(Refusal::Stale) => true,
            // Digest has said its last word, so only Basic is left to ask.
            Some(Refusal::Final) => match fallback {
                Some(fallback) => self.basic_gets_past(fallback, target).await?,
                None => false,
            },
            // ❗ Expired, or not allowed? The refusal reads the same, and
            // running the file again only helps the first, so the server is
            // asked on the new nonce.
            Some(Refusal::PerhapsExpired) => {
                let question = if sign_in.fallback.is_some() {
                    upload_question(&self.http, target)
                } else {
                    write_question(&self.http, folder)
                };
                let judged = self.send_whole(sign_in, &self.http, question.build()?).await?.status();
                judged != StatusCode::UNAUTHORIZED && !judged.is_server_error()
            }
            // A 400 may be about the signature or about the file. ❗ Only a Basic that
            // gets past it shows the first, and anything else ends it here, so a name
            // the server won't have, or a length it misses (`unknown_length.rs`), never
            // sends the file again.
            None if fallback.is_some() => {
                let question = upload_question(&self.http, target).build()?;
                self.send_whole(sign_in, &self.http, question).await?;
                sign_in.fell_back()
            }
            None => {
                if let Some(fallback) = &sign_in.fallback
                    && !response.status().is_server_error()
                {
                    fallback.stream_taken();
                }
                false
            }
        };
        if worth_another_try {
            if let Some(fallback) = fallback {
                fallback.stream_refused(refused_before);
            }
            response.extensions_mut().insert(NonceRanOut);
        }
        Ok(response)
    }

    /// Streams a `PUT` over Basic: on a client that's on it already, or as the test
    /// of whether Basic gets one past a server that turned
    /// [`BasicFallback::STREAMS_IN_A_ROW`] down over Digest. ❗ If it doesn't, the
    /// refusal is about the file or the account, so the client stays on Digest.
    async fn stream_over_basic(
        &self,
        sign_in: &DigestSignIn,
        http: reqwest::Client,
        request: Request,
    ) -> Result<Response, reqwest::Error> {
        let response = self.send_basic(RequestBuilder::from_parts(http, request)).await?;
        if let Some(fallback) = &sign_in.fallback {
            if got_through(response.status()) {
                fallback.take();
            } else if !response.status().is_server_error() {
                fallback.stream_taken();
            }
        }
        Ok(response)
    }

    /// Whether Basic gets the upload to `target` past the server, asked with nothing in
    /// it ([`upload_question`]). Then this client is on Basic.
    async fn basic_gets_past(&self, fallback: &BasicFallback, target: Url) -> Result<bool, reqwest::Error> {
        let answer = self.send_basic(upload_question(&self.http, target)).await?;
        if got_through(answer.status()) {
            fallback.take();
        }
        Ok(fallback.is_taken())
    }

    /// Sends a Digest-signed `request`, and again when the server only turned its
    /// nonce down: up to `most_stale` times where it says so, ❗ once where it
    /// might also mean the account. The session calls a refusal of a nonce the
    /// server never took [`Refusal::Final`], so a wrong password is one failed
    /// sign-in, never a run of them.
    ///
    /// An answer still stale in the end, or to a body that can't go twice, comes
    /// back marked [`NonceRanOut`].
    async fn send_signed(
        &self,
        session: &Mutex<DigestSession>,
        http: &reqwest::Client,
        mut request: Request,
        most_stale: u32,
    ) -> Result<(Response, Option<Refusal>), reqwest::Error> {
        let mut stale_resends = 0;
        let mut perhaps_resent = false;
        loop {
            let again = request.try_clone();
            let (mut response, refusal) = self.send_signed_once(session, http, request).await?;
            request = match (refusal, again) {
                (Some(Refusal::Stale), Some(again)) if stale_resends < most_stale => {
                    stale_resends += 1;
                    again
                }
                (Some(Refusal::PerhapsExpired), Some(again)) if !perhaps_resent => {
                    perhaps_resent = true;
                    again
                }
                (Some(Refusal::Stale), _) => {
                    response.extensions_mut().insert(NonceRanOut);
                    return Ok((response, refusal));
                }
                _ => return Ok((response, refusal)),
            };
            debug!(target: "volume", "webdav: the Digest nonce ran out, so the request goes again on a new one");
        }
    }

    /// Puts the session's answer to its challenge on `request`.
    pub(super) fn sign(&self, session: &Mutex<DigestSession>, request: &mut Request) -> Signature {
        let account = Account {
            username: &self.username,
            password: &self.password,
        };
        let signature = {
            let target = &request.url()[Position::BeforePath..Position::AfterQuery];
            session
                .lock_ignore_poison()
                .sign(account, request.method().as_str(), target, Instant::now())
        };
        // Can't fail: a signature is made of header bytes. ❌ Never Basic if it
        // somehow did.
        if let Ok(mut value) = HeaderValue::from_bytes(&signature.header) {
            // Kept out of any `Debug` of the request, and out of HTTP/2's
            // header-compression table.
            value.set_sensitive(true);
            request.headers_mut().insert(AUTHORIZATION, value);
        }
        signature
    }

    /// One signed request, and what a 401 to it means.
    async fn send_signed_once(
        &self,
        session: &Mutex<DigestSession>,
        http: &reqwest::Client,
        mut request: Request,
    ) -> Result<(Response, Option<Refusal>), reqwest::Error> {
        let signature = self.sign(session, &mut request);
        let response = http.execute(request).await?;
        self.liveness.heard();
        let refusal = if response.status() == StatusCode::UNAUTHORIZED {
            Some(session.lock_ignore_poison().refused(&signature, challenges(&response)))
        } else {
            // A server that broke may never have looked at the sign-in.
            if !response.status().is_server_error() {
                let info = response.headers().get(AUTHENTICATION_INFO).map(HeaderValue::as_bytes);
                session.lock_ignore_poison().accepted(&signature, info);
            }
            None
        };
        Ok((response, refusal))
    }

    /// Whether the server answers at all, on a fresh connection: an `OPTIONS`
    /// on the base URL, any status counting. The watchdog applies the budget.
    pub(crate) async fn ping(&self) -> bool {
        let options = self.fresh.request(Method::OPTIONS, self.base.clone());
        let options = match self.auth.scheme() {
            Scheme::Basic => options.basic_auth(&self.username, Some(&self.password)),
            // A 401 is an answer too, and an unsigned question can't spend a
            // count another request is waiting on.
            Scheme::Digest => options,
        };
        options.send().await.is_ok()
    }

    /// Makes the Digest nonce look `by` older, for a cell that can't wait it out.
    #[cfg(test)]
    pub(crate) fn age_nonce(&self, by: std::time::Duration) {
        if let Auth::Digest(sign_in) = &*self.auth {
            sign_in.session.lock_ignore_poison().age(by);
        }
    }

    /// The connect probe with NO sign-in on it, and what its refusal asks for.
    /// ❗ Only over plain `http`, where Basic would put the password on the wire
    /// for anyone to read: a server that only takes Digest must never be sent it,
    /// and one that takes either gets Digest first.
    ///
    /// A server that answers the PROPFIND may be open to guests and still want
    /// Digest for a write, so it's asked again with one ([`write_question`]). ❗ One
    /// that offers both there gets Basic: a guest's listing proves nothing for a
    /// Digest sign-in, which it might ignore and show less.
    ///
    /// Anything but a 401 that says Digest leaves Basic in place, so a server that
    /// never said how to sign in is still tried the way it always was. ❗ No answer
    /// at all ends the connect: it's no leave to send the password blind.
    ///
    /// `last` settles only which of two offers to take, ❌ never what a server that
    /// makes one gets.
    async fn ask_how_to_sign_in(&mut self, root_url: &Url, last: Option<Scheme>) -> Result<(), WebdavConnectError> {
        // ❗ Off the pool and the cookie jar: a session a server opened for nobody
        // must not ride the first signed request.
        let ask = async |request: RequestBuilder| request.send().await.map_err(|e| self.connect_error(&e));
        let mut asked = ask(probe_request(&self.fresh, root_url.clone())).await?;
        let mut judged = Judged::Everything;
        if asked.status() == StatusCode::MULTI_STATUS {
            asked = ask(write_question(&self.fresh, root_url.clone())).await?;
            judged = Judged::Writes;
        }
        if asked.status() != StatusCode::UNAUTHORIZED {
            return Ok(());
        }
        match SignInOffer::read(challenges(&asked)) {
            SignInOffer::Basic | SignInOffer::Neither => Ok(()),
            SignInOffer::UnanswerableDigest => Err(WebdavConnectError::AuthMethodUnsupported),
            SignInOffer::Digest(challenge) => {
                self.sign_in_with_digest(challenge, judged, root_url.clone(), None);
                Ok(())
            }
            SignInOffer::BasicOrDigest(challenge) => {
                if judged == Judged::Everything && last != Some(Scheme::Basic) {
                    self.sign_in_with_digest(challenge, judged, root_url.clone(), Some(BasicFallback::default()));
                }
                Ok(())
            }
        }
    }

    /// [`probe`](Self::probe)'s questions and answers, `last` saying which sign-in
    /// a reconnect keeps to.
    pub(super) async fn probe_signed_in(
        &mut self,
        root_url: Url,
        last: &LastSignIn,
    ) -> Result<Vec<PropfindEntry>, WebdavConnectError> {
        let last_scheme = last.scheme();
        if root_url.scheme() == "http" {
            self.ask_how_to_sign_in(&root_url, last_scheme).await?;
        }
        let mut response = self.send_probe(&root_url).await?;
        let auth = Arc::clone(&self.auth);
        match &*auth {
            Auth::Basic if response.status() == StatusCode::UNAUTHORIZED => {
                match SignInOffer::read(challenges(&response)) {
                    SignInOffer::Basic | SignInOffer::BasicOrDigest(_) => {
                        return Err(WebdavConnectError::AuthenticationRejected);
                    }
                    SignInOffer::UnanswerableDigest | SignInOffer::Neither => {
                        return Err(WebdavConnectError::AuthMethodUnsupported);
                    }
                    SignInOffer::Digest(challenge) => {
                        self.sign_in_with_digest(challenge, Judged::Everything, root_url.clone(), None);
                        response = self.send_probe(&root_url).await?;
                    }
                }
            }
            Auth::Digest(sign_in) if sign_in.fallback.is_some() => {
                if last_scheme.is_none() {
                    // ❗ Anything but a listing, and Basic decides. A connection
                    // that broke still ends the connect (the `?`).
                    if let Ok(entries) = self.read_probe(response).await? {
                        return Ok(entries);
                    }
                    debug!(target: "volume", "webdav probe: Digest didn't get a listing, so Basic is asked for one");
                    self.auth = Arc::new(Auth::Basic);
                    response = self.send_probe(&root_url).await?;
                } else if response.status() == StatusCode::BAD_REQUEST {
                    // A reconnect keeps to one sign-in, and a server whose Digest
                    // broke meanwhile would keep this volume down for good: the
                    // next one tries both. ❗ A 400 judged no password.
                    last.forget();
                }
            }
            _ => {}
        }
        self.read_probe(response).await?
    }
    pub(super) fn sign_in_with_digest(
        &mut self,
        challenge: DigestChallenge,
        judged: Judged,
        proven_at: Url,
        fallback: Option<BasicFallback>,
    ) {
        debug!(
            target: "volume",
            "webdav probe: signing in with Digest, algorithm={}",
            challenge.algorithm_family()
        );
        self.auth = Arc::new(Auth::Digest(Box::new(DigestSignIn {
            session: Mutex::new(DigestSession::new(challenge, judged, Instant::now())),
            proven_at,
            fallback,
        })));
    }

    /// Sends the connect probe over the sign-in chosen so far, ❗ with no way back
    /// of its own: the connect settles that.
    async fn send_probe(&self, root_url: &Url) -> Result<Response, WebdavConnectError> {
        let request = probe_request(&self.http, root_url.clone());
        let sent = match &*self.auth {
            Auth::Basic => self.send_basic(request).await,
            Auth::Digest(sign_in) => {
                let (http, request) = request.build_split();
                match request {
                    Ok(request) => self
                        .send_signed(&sign_in.session, &http, request, CONNECT_STALE_RESENDS)
                        .await
                        .map(|(response, _)| response),
                    Err(e) => Err(e),
                }
            }
        };
        sent.map_err(|e| self.connect_error(&e))
    }
}
