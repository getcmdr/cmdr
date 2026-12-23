//! How a [`WebdavClient`] says who it is, on every request it sends: Basic, or a
//! Digest answer worked out per request. `digest.rs` does the arithmetic, pure;
//! this sends, reads the refusals, and sends again. `DETAILS.md` § "Digest".

use std::sync::Mutex;
use std::time::Instant;

use log::debug;
use reqwest::header::{AUTHORIZATION, HeaderName, HeaderValue, WWW_AUTHENTICATE};
use reqwest::{Method, Request, RequestBuilder, Response, StatusCode};
use url::{Position, Url};

use super::{Depth, MAX_PROBE_BODY, REQUEST_BUDGET, WebdavClient, method, probe_request};
use crate::digest::{Account, DigestChallenge, DigestSession, Judged, Refusal, SignInOffer, Signature};
use crate::errors::{NonceRanOut, WebdavConnectError};
use cmdr_fs::ignore_poison::IgnorePoison;

/// Where a Digest server hands out the nonce to use next (RFC 7616 § 3.5).
const AUTHENTICATION_INFO: HeaderName = HeaderName::from_static("authentication-info");

/// How this client says who it is. The connect probe decides, once.
pub(super) enum Auth {
    /// The password on every request, without waiting to be asked.
    Basic,
    /// An answer worked out from the password, the server's nonce, and the
    /// request itself (`digest.rs`). ❗ A client that got here never sends Basic
    /// again: this server never needs to see the password.
    Digest(Box<DigestSignIn>),
}

pub(super) struct DigestSignIn {
    pub(super) session: Mutex<DigestSession>,
    /// The collection the probe signed in at, so a PROPFIND of it again tests the
    /// sign-in and nothing else, where the server judges one.
    proven_at: Url,
}

/// How often one request goes out again because the server called its nonce
/// stale: more than once for the servers whose nonces are good for one request
/// each, where parallel ones take them from each other.
const STALE_RESENDS: u32 = 3;

/// The same for the connect probe. ❗ Fewer: it's alone on a nonce handed out a
/// moment ago, so a second `stale` is a server that says it to a wrong password,
/// and every signature a failed sign-in.
const CONNECT_STALE_RESENDS: u32 = 1;

/// The `If` condition (RFC 4918 § 10.4) of a [`write_question`]: an entity tag no
/// resource has.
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

/// The `WWW-Authenticate` headers an answer carries.
pub(super) fn challenges(response: &Response) -> impl Iterator<Item = &[u8]> {
    response
        .headers()
        .get_all(WWW_AUTHENTICATE)
        .iter()
        .map(HeaderValue::as_bytes)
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
        self.send_resending(request, STALE_RESENDS).await
    }

    /// [`send`](Self::send), signing again at most `stale_resends` times while the
    /// server says `stale`.
    async fn send_resending(&self, request: RequestBuilder, stale_resends: u32) -> Result<Response, reqwest::Error> {
        match &self.auth {
            Auth::Basic => {
                let response = request.basic_auth(&self.username, Some(&self.password)).send().await?;
                self.liveness.heard();
                Ok(response)
            }
            Auth::Digest(sign_in) => {
                let DigestSignIn { session, proven_at } = &**sign_in;
                let (http, request) = request.build_split();
                let request = request?;
                // ❗ A streamed body goes out once, so its nonce has to be good
                // BEFORE the first byte does.
                let streams = request.body().is_some_and(|body| body.as_bytes().is_none());
                // ❗ The upload's own folder, ❌ not the root: an account may be let
                // write in one and not in the other. (`join` can't fail on a URL
                // with a host.)
                let folder = request.url().join(".").unwrap_or_else(|_| proven_at.clone());
                if streams && !session.lock_ignore_poison().is_fresh(Instant::now()) {
                    let judged = session.lock_ignore_poison().judged();
                    let renewal = match judged {
                        Judged::Everything => self
                            .propfind_request(proven_at.clone(), Depth::Zero)
                            .timeout(REQUEST_BUDGET),
                        Judged::Writes => write_question(&self.http, folder.clone()),
                    };
                    let (renewed, _) = self
                        .send_signed(session, &self.http, renewal.build()?, stale_resends)
                        .await?;
                    if renewed.status() == StatusCode::UNAUTHORIZED {
                        // The account isn't taken any more, and streaming the
                        // file at the server would only say so later.
                        return Ok(renewed);
                    }
                    // Read out, so the connection is there for the upload.
                    let _ = self.read_body(renewed, MAX_PROBE_BODY).await;
                }
                let (mut response, refusal) = self.send_signed(session, &http, request, stale_resends).await?;
                // ❗ Expired, or not allowed? The refusal reads the same, and
                // running the file again only helps the first, so the folder is
                // asked on the new nonce.
                if streams && refusal == Some(Refusal::PerhapsExpired) {
                    let question = write_question(&self.http, folder).build()?;
                    let (answer, _) = self.send_signed(session, &self.http, question, stale_resends).await?;
                    if answer.status() != StatusCode::UNAUTHORIZED && !answer.status().is_server_error() {
                        response.extensions_mut().insert(NonceRanOut);
                    }
                }
                Ok(response)
            }
        }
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
        let options = match self.auth {
            Auth::Basic => options.basic_auth(&self.username, Some(&self.password)),
            // A 401 is an answer too, and an unsigned question can't spend a
            // count another request is waiting on.
            Auth::Digest(_) => options,
        };
        options.send().await.is_ok()
    }

    /// Makes the Digest nonce look `by` older, for a cell that can't wait it out.
    #[cfg(test)]
    pub(crate) fn age_nonce(&self, by: std::time::Duration) {
        if let Auth::Digest(sign_in) = &self.auth {
            sign_in.session.lock_ignore_poison().age(by);
        }
    }

    /// The connect probe with NO sign-in on it, and what its refusal asks for.
    /// ❗ Only over plain `http`, where Basic would put the password on the wire
    /// for anyone to read: a server that only takes Digest must never be sent it.
    ///
    /// A server that answers the PROPFIND may be open to guests and still want
    /// Digest for a write, so it's asked again with one ([`write_question`]).
    ///
    /// Anything but a 401 that says Digest leaves Basic in place, so a server that
    /// never said how to sign in is still tried the way it always was. ❗ No answer
    /// at all ends the connect: it's no leave to send the password blind.
    pub(super) async fn ask_how_to_sign_in(&mut self, root_url: &Url) -> Result<(), WebdavConnectError> {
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
                self.sign_in_with_digest(challenge, judged, root_url.clone());
                Ok(())
            }
        }
    }

    pub(super) fn sign_in_with_digest(&mut self, challenge: DigestChallenge, judged: Judged, proven_at: Url) {
        debug!(
            target: "volume",
            "webdav probe: signing in with Digest, algorithm={}",
            challenge.algorithm_family()
        );
        self.auth = Auth::Digest(Box::new(DigestSignIn {
            session: Mutex::new(DigestSession::new(challenge, judged, Instant::now())),
            proven_at,
        }));
    }

    pub(super) async fn send_probe(&self, root_url: Url) -> Result<Response, WebdavConnectError> {
        self.send_resending(probe_request(&self.http, root_url), CONNECT_STALE_RESENDS)
            .await
            .map_err(|e| self.connect_error(&e))
    }
}
