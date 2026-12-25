//! Walking the auth ladder against a live server.
//!
//! What to offer and in what order is `crate::auth`'s; this asks the server what it
//! takes, offers only that, and keeps the reason nobody got in.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::volume::host::VolumeHost;
use russh::MethodSet;
use russh::client::{self, AuthResult, KeyboardInteractiveAuthResponse};
use russh::keys::agent::AgentIdentity;
use russh::keys::{Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey};

use super::{TrustHandler, platform};
use crate::auth::{
    AcceptedMethods, AgentTrouble, AuthRung, AuthRungUsed, KeyFileTrouble, SignInRound, SignInWith, Tally, ladder,
};
use crate::errors::SftpConnectError;
use crate::params::SftpConnectionParams;

type Session = client::Handle<TrustHandler>;

/// A sign-in that worked.
#[derive(Debug)]
pub(super) struct Entered {
    /// The rung that got in.
    pub(super) rung: AuthRungUsed,
    /// What the server says it takes.
    pub(super) accepts: AcceptedMethods,
}

/// What one rung of the ladder came to.
enum Attempt {
    /// Nothing to offer. The server was never asked.
    NotOffered,
    /// Offered and turned down.
    Refused(Answer),
    /// Offered and accepted.
    Accepted(AuthRungUsed),
}

/// The server's no.
struct Answer {
    /// What it takes from here.
    takes: AcceptedMethods,
    /// The credential was right, and the server wants a second one on top.
    halfway: bool,
    /// It hung up with the refusal, so there is nothing left to ask: OpenSSH does
    /// after `MaxAuthTries`, which an agent full of keys reaches on its own.
    hung_up: bool,
}

/// Walks the ladder, stopping at the first rung the server accepts.
///
/// ❗ Opens with `none`, which every server answers with the methods it takes, and
/// which OpenSSH doesn't count as an attempt. Only a rung the server takes is then
/// offered, so ❌ a password never reaches one that wouldn't use it.
pub(super) async fn authenticate(
    session: &mut Session,
    params: &SftpConnectionParams,
    host: &VolumeHost,
    round: Option<&SignInRound>,
) -> Result<Entered, SftpConnectError> {
    let with = round.map(|round| &round.with);
    let asked = session
        .authenticate_none(params.username.clone())
        .await
        .map_err(broken)?;
    let mut takes = match answer(session, asked) {
        None => {
            return Ok(Entered {
                rung: AuthRungUsed::NoCredential,
                accepts: AcceptedMethods::default(),
            });
        }
        Some(Answer { hung_up: true, .. }) => {
            return Err(SftpConnectError::Transport(
                "the server hung up before anything was offered".to_string(),
            ));
        }
        Some(answer) => answer.takes,
    };
    let mut accepts = takes;
    let mut secrets = Secrets::new(params, host, round);
    let mut tally = Tally::default();
    let mut waiting = ladder(params, with, takes);
    let mut tried: Vec<AuthRung> = Vec::new();

    while let Some(at) = waiting.iter().position(|rung| takes.takes(rung)) {
        let rung = waiting.remove(at);
        let attempt = match &rung {
            AuthRung::Agent => try_agent(session, params, &mut tally).await,
            AuthRung::KeyFile(path) => try_key_file(session, params, path, &mut secrets, &mut tally).await?,
            AuthRung::Password => match secrets.password().await {
                Some(password) => try_password(session, params, password).await?,
                None => Attempt::NotOffered,
            },
            AuthRung::KeyboardInteractive => match secrets.password().await {
                Some(password) => try_keyboard_interactive(session, params, &password).await?,
                None => Attempt::NotOffered,
            },
        };
        match attempt {
            Attempt::Accepted(used) => return Ok(Entered { rung: used, accepts }),
            Attempt::NotOffered => tried.push(rung),
            Attempt::Refused(answer) if answer.halfway => {
                // Right so far. What got this far is spent, and everything else gets
                // its turn at what the server wants on top.
                tried.push(rung);
                tally = Tally::default();
                takes = answer.takes;
                accepts = takes;
                waiting = ladder(params, None, takes);
                waiting.retain(|rung| !tried.contains(rung));
            }
            Attempt::Refused(answer) => {
                match &rung {
                    AuthRung::Agent => tally.agent = Some(AgentTrouble::Rejected),
                    AuthRung::KeyFile(_) => tally.key_file = Some(KeyFileTrouble::Rejected),
                    AuthRung::Password | AuthRung::KeyboardInteractive => tally.password_rejected = true,
                }
                if answer.hung_up {
                    break;
                }
                tried.push(rung);
                takes = answer.takes;
                accepts = accepts.or(takes);
            }
        }
    }
    let refusal = tally.refusal(accepts, with);
    // allowed-log-private: our own reason enum and three method flags, nothing of the user's
    log::info!(target: "volume", "sftp sign-in refused: {:?}, the server takes {:?}", refusal.reason, refusal.accepts);
    Err(SftpConnectError::SignInRefused(refusal))
}

/// The server's refusal, or `None` when it let us in.
fn answer(session: &Session, result: AuthResult) -> Option<Answer> {
    match result {
        AuthResult::Success => None,
        AuthResult::Failure {
            remaining_methods,
            partial_success,
        } => Some(refusal(session, &remaining_methods, partial_success)),
    }
}

fn refusal(session: &Session, remaining: &MethodSet, halfway: bool) -> Answer {
    use russh::MethodKind;
    Answer {
        takes: AcceptedMethods {
            public_key: remaining.contains(&MethodKind::PublicKey),
            password: remaining.contains(&MethodKind::Password),
            keyboard_interactive: remaining.contains(&MethodKind::KeyboardInteractive),
        },
        halfway,
        // `russh` answers a session that ended mid-question with an empty refusal.
        hung_up: remaining.is_empty() && session.is_closed(),
    }
}

fn attempt(session: &Session, result: AuthResult, rung: AuthRungUsed) -> Attempt {
    match answer(session, result) {
        None => Attempt::Accepted(rung),
        Some(answer) => Attempt::Refused(answer),
    }
}

fn broken(error: russh::Error) -> SftpConnectError {
    SftpConnectError::Transport(error.to_string())
}

/// The one secret this dial has, and what it may be used as.
///
/// ❗ A typed secret is exactly what the sheet asked for: a passphrase never goes out
/// as a password, and a password is never tried on a key file. The STORED one could
/// be either (one entry per account), so it's tried as both, until it turns out to
/// be the passphrase.
struct Secrets<'a> {
    params: &'a SftpConnectionParams,
    host: &'a VolumeHost,
    round: Option<&'a SignInRound>,
    /// The store's answer, once asked. Read at most once per dial.
    stored: Option<Option<String>>,
    /// The stored secret unlocked the key file, so it is no password.
    is_the_passphrase: bool,
}

impl<'a> Secrets<'a> {
    fn new(params: &'a SftpConnectionParams, host: &'a VolumeHost, round: Option<&'a SignInRound>) -> Self {
        Self {
            params,
            host,
            round,
            stored: None,
            is_the_passphrase: false,
        }
    }

    fn typed(&self) -> Option<(&'a SignInWith, &'a str)> {
        let round = self.round?;
        Some((&round.with, round.typed_secret.as_deref()?))
    }

    async fn password(&mut self) -> Option<String> {
        match self.typed() {
            Some((SignInWith::Password, password)) => Some(password.to_string()),
            Some(_) => None,
            None if self.is_the_passphrase => None,
            None => self.stored().await,
        }
    }

    /// A passphrase to try, and whether somebody just typed it.
    async fn passphrase(&mut self) -> Option<(String, bool)> {
        match self.typed() {
            Some((SignInWith::Password, _)) => None,
            Some((_, passphrase)) => Some((passphrase.to_string(), true)),
            None => self.stored().await.map(|secret| (secret, false)),
        }
    }

    /// ❗ The store may block on a Keychain prompt, so it goes to a blocking task. ❌
    /// Never held past the dial.
    async fn stored(&mut self) -> Option<String> {
        if self.stored.is_none() {
            let host = self.host.clone();
            let service = self.params.credential_service();
            let scope = self.params.username.clone();
            let read = tokio::task::spawn_blocking(move || host.credentials().credentials(&service, Some(&scope)))
                .await
                .ok()
                .flatten();
            self.stored = Some(read.map(|stored| stored.secret));
        }
        self.stored.clone().flatten()
    }
}

/// Shows the server every key the agent holds, until one gets in.
async fn try_agent(session: &mut Session, params: &SftpConnectionParams, tally: &mut Tally) -> Attempt {
    // No agent running, an agent that doesn't answer, and an agent holding nothing
    // are one thing: there are no keys to show.
    let keys = agent_with_keys().await;
    let Some((mut agent, keys)) = keys.filter(|(_, keys)| !keys.is_empty()) else {
        tally.agent = Some(AgentTrouble::NoKeys);
        return Attempt::NotOffered;
    };
    let mut last = None;
    for key in keys {
        // An agent that won't sign (locked, or the person said no) is this key's
        // problem; the next one may still work.
        let Some(result) = offer_through(session, params, &mut agent, key).await else {
            continue;
        };
        match answer(session, result) {
            None => return Attempt::Accepted(AuthRungUsed::Agent),
            Some(answer) => {
                let done = answer.halfway || answer.hung_up || !answer.takes.public_key;
                last = Some(answer);
                if done {
                    break;
                }
            }
        }
    }
    match last {
        Some(answer) => Attempt::Refused(answer),
        None => {
            tally.agent = Some(AgentTrouble::NoKeys);
            Attempt::NotOffered
        }
    }
}

/// The user's agent and the keys in it, or `None` when there isn't one to ask.
async fn agent_with_keys() -> Option<(platform::Agent, Vec<PublicKey>)> {
    let mut agent = connect_agent().await?;
    let identities = agent.request_identities().await.ok()?;
    let keys = identities
        .into_iter()
        .filter_map(|identity| match identity {
            AgentIdentity::PublicKey { key, .. } => Some(key),
            // ❌ Certificates aren't offered: validating one needs the CA half of
            // host trust, which this backend deliberately doesn't do.
            AgentIdentity::Certificate { .. } => None,
        })
        .collect();
    Some((agent, keys))
}

/// ❗ A test reaches the agent it started and ❌ never the developer's own.
#[cfg(test)]
use super::test_peers::connect_agent;
#[cfg(not(test))]
use platform::connect_agent;

/// Shows the server `key`, signing through `agent`. `None` when the agent didn't sign.
async fn offer_through(
    session: &mut Session,
    params: &SftpConnectionParams,
    agent: &mut platform::Agent,
    key: PublicKey,
) -> Option<AuthResult> {
    let hash_alg = rsa_hash_alg(key.algorithm());
    session
        .authenticate_publickey_with(params.username.clone(), key, hash_alg, agent)
        .await
        .ok()
}

/// The key file somebody picked for this server.
///
/// An encrypted one is offered through the ssh-agent first, which is how `ssh` itself
/// uses an `IdentityFile` whose key was `ssh-add`ed. ❗ Whatever `use_agent` says, and
/// that is no contradiction: the switch is about showing the server keys nobody picked
/// for it, and this shows it THE picked key and ❌ no other.
async fn try_key_file(
    session: &mut Session,
    params: &SftpConnectionParams,
    path: &Path,
    secrets: &mut Secrets<'_>,
    tally: &mut Tally,
) -> Result<Attempt, SftpConnectError> {
    let path = expanded(path);
    // Tried unlocked first so an unencrypted key never reaches for a secret it
    // doesn't need, which keeps its reconnect policy honest.
    let public = match read_key(path.clone(), None).await {
        KeyFile::Open(key) => return offer_file(session, params, *key, false).await,
        KeyFile::Locked(public) => public,
        KeyFile::Unreadable => {
            tally.key_file = Some(KeyFileTrouble::Unreadable);
            return Ok(Attempt::NotOffered);
        }
    };
    if let Some(public) = public
        && let Some(result) = offer_agents_copy(session, params, &public).await
    {
        // ❗ A no here is final for this rung: unlocking the file would show the server
        // the same key again.
        return Ok(attempt(session, result, AuthRungUsed::KeyFileThroughAgent));
    }
    let Some((passphrase, typed)) = secrets.passphrase().await else {
        tally.key_file = Some(KeyFileTrouble::PassphraseNeeded);
        return Ok(Attempt::NotOffered);
    };
    match read_key(path, Some(passphrase)).await {
        KeyFile::Open(key) => {
            secrets.is_the_passphrase = true;
            offer_file(session, params, *key, true).await
        }
        KeyFile::Locked(_) | KeyFile::Unreadable => {
            // ❗ "Wrong" only for one somebody typed: the stored secret may be this
            // account's password, and nobody asked for it to open a key.
            tally.key_file = Some(if typed {
                KeyFileTrouble::PassphraseWrong
            } else {
                KeyFileTrouble::PassphraseNeeded
            });
            Ok(Attempt::NotOffered)
        }
    }
}

/// Shows the server `public` through the agent, only if the agent holds that very key.
async fn offer_agents_copy(
    session: &mut Session,
    params: &SftpConnectionParams,
    public: &PublicKey,
) -> Option<AuthResult> {
    let (mut agent, keys) = agent_with_keys().await?;
    let key = keys.into_iter().find(|key| key.key_data() == public.key_data())?;
    offer_through(session, params, &mut agent, key).await
}

async fn offer_file(
    session: &mut Session,
    params: &SftpConnectionParams,
    key: PrivateKey,
    passphrase_protected: bool,
) -> Result<Attempt, SftpConnectError> {
    let hash_alg = rsa_hash_alg(key.algorithm());
    let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash_alg);
    let result = session
        .authenticate_publickey(params.username.clone(), key)
        .await
        .map_err(broken)?;
    Ok(attempt(session, result, AuthRungUsed::KeyFile { passphrase_protected }))
}

/// What a private key file turned out to be.
enum KeyFile {
    /// A key we can sign with. Boxed: an RSA one is a few hundred bytes.
    Open(Box<PrivateKey>),
    /// Encrypted, or not unlocked by this passphrase. The public half where the
    /// format leaves it readable, which OpenSSH's own does.
    Locked(Option<PublicKey>),
    /// Missing, not ours to read, or not a private key.
    Unreadable,
}

/// Reads the key at `path`, on a blocking task: it's a disk read, and unlocking runs a
/// deliberately slow key derivation.
async fn read_key(path: PathBuf, passphrase: Option<String>) -> KeyFile {
    tokio::task::spawn_blocking(move || {
        let Ok(text) = std::fs::read_to_string(&path) else {
            return KeyFile::Unreadable;
        };
        match russh::keys::decode_secret_key(&text, passphrase.as_deref()) {
            Ok(key) => KeyFile::Open(Box::new(key)),
            Err(_) if passphrase.is_some() => KeyFile::Locked(None),
            Err(russh::keys::Error::KeyIsEncrypted) => KeyFile::Locked(public_half(&text)),
            Err(_) if is_marked_encrypted(&text) => KeyFile::Locked(None),
            Err(_) => KeyFile::Unreadable,
        }
    })
    .await
    .unwrap_or(KeyFile::Unreadable)
}

/// The public key an encrypted OpenSSH private key file carries in the open.
fn public_half(text: &str) -> Option<PublicKey> {
    let key = PrivateKey::from_openssh(text).ok()?;
    Some(PublicKey::new(key.public_key().key_data().clone(), ""))
}

/// Whether the file SAYS it's encrypted, in the headers of the formats whose decoder
/// answers something vaguer than `KeyIsEncrypted` without a passphrase: PEM, PKCS#8,
/// and PuTTY's.
fn is_marked_encrypted(text: &str) -> bool {
    text.lines().any(|line| {
        line.starts_with("-----BEGIN ENCRYPTED PRIVATE KEY")
            || line.starts_with("Proc-Type: 4,ENCRYPTED")
            || line
                .strip_prefix("Encryption: ")
                .is_some_and(|cipher| cipher.trim() != "none")
    })
}

/// `path` with a leading `~` resolved: people type `~/.ssh/id_ed25519`, and only a shell
/// knows what that means.
fn expanded(path: &Path) -> PathBuf {
    match path.to_str() {
        Some(text) if text.starts_with('~') => {
            cmdr_fs::native_text::os_path(&cmdr_fs::tilde::expand_tilde(text)).to_path_buf()
        }
        _ => path.to_path_buf(),
    }
}

async fn try_password(
    session: &mut Session,
    params: &SftpConnectionParams,
    password: String,
) -> Result<Attempt, SftpConnectError> {
    let result = session
        .authenticate_password(params.username.clone(), password)
        .await
        .map_err(broken)?;
    Ok(attempt(session, result, AuthRungUsed::Password))
}

/// The non-interactive half of keyboard-interactive: a server that asks exactly
/// one hidden question is asking for the password, which is the common
/// `PasswordAuthentication no` + `KbdInteractiveAuthentication yes` shape.
///
/// Anything longer is real 2FA and needs a human, so it stops here rather than
/// guessing and burning an attempt.
async fn try_keyboard_interactive(
    session: &mut Session,
    params: &SftpConnectionParams,
    password: &str,
) -> Result<Attempt, SftpConnectError> {
    let mut response = session
        .authenticate_keyboard_interactive_start(params.username.clone(), None)
        .await
        .map_err(broken)?;
    loop {
        match response {
            KeyboardInteractiveAuthResponse::Success => {
                return Ok(Attempt::Accepted(AuthRungUsed::KeyboardInteractive));
            }
            KeyboardInteractiveAuthResponse::Failure {
                remaining_methods,
                partial_success,
            } => return Ok(Attempt::Refused(refusal(session, &remaining_methods, partial_success))),
            KeyboardInteractiveAuthResponse::InfoRequest { ref prompts, .. } => {
                let answers = match prompts.len() {
                    0 => Vec::new(),
                    1 => vec![password.to_string()],
                    // Real 2FA. Guessing burns an attempt and can lock an
                    // account, so this stops and waits for a human.
                    _ => return Ok(Attempt::NotOffered),
                };
                response = session
                    .authenticate_keyboard_interactive_respond(answers)
                    .await
                    .map_err(broken)?;
            }
        }
    }
}

/// RSA keys need an explicit modern hash; every other type ignores the argument.
///
/// SHA-512 rather than the crate's `None` default, which maps to the legacy
/// SHA-1 `ssh-rsa` that OpenSSH has refused since 8.8.
fn rsa_hash_alg(algorithm: Algorithm) -> Option<HashAlg> {
    algorithm.is_rsa().then_some(HashAlg::Sha512)
}

#[cfg(test)]
#[path = "sign_in_test.rs"]
mod sign_in_test;
