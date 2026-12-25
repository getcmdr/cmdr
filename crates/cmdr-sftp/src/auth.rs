//! Which credential to offer a server, in what order, and what a dropped session
//! may do about it unattended.
//!
//! Pure policy. `transport.rs` is what executes a rung against `russh`; keeping
//! the order and the reconnect rules here means both are readable, and testable,
//! without a server.

use std::path::PathBuf;

use cmdr_fs::volume::{SignInShape, SshAsk};
use serde::{Deserialize, Serialize};

use crate::SftpConnectionParams;

/// The sign-in methods a server says it takes, as far as Cmdr speaks them.
///
/// ❗ The server's own answer, ❌ never a guess: `none` is asked before anything is
/// offered, and every refusal lists what's left
/// (`DETAILS.md` § "What the server takes").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AcceptedMethods {
    /// Keys, from the agent or a file.
    pub public_key: bool,
    /// A password.
    pub password: bool,
    /// The server's own prompts, one of which is usually the password.
    pub keyboard_interactive: bool,
}

impl AcceptedMethods {
    /// Whether a typed password can go anywhere.
    pub(crate) fn takes_typed_password(self) -> bool {
        self.password || self.keyboard_interactive
    }

    /// Whether offering `rung` is a question this server answers.
    pub(crate) fn takes(self, rung: &AuthRung) -> bool {
        match rung {
            AuthRung::Agent | AuthRung::KeyFile(_) => self.public_key,
            AuthRung::Password => self.password,
            AuthRung::KeyboardInteractive => self.keyboard_interactive,
        }
    }

    /// Everything either answer named: some servers drop a method from the list once
    /// it was refused, and it is still one they take.
    pub(crate) fn or(self, other: Self) -> Self {
        Self {
            public_key: self.public_key || other.public_key,
            password: self.password || other.password,
            keyboard_interactive: self.keyboard_interactive || other.keyboard_interactive,
        }
    }
}

/// What a person picked in the sign-in sheet, which is ALL that round offers.
///
/// ❗ Also what says what a typed secret IS: a passphrase is ❌ never sent to a
/// server as a password.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum SignInWith {
    /// The typed password.
    Password,
    /// The typed passphrase, for the key file already saved.
    KeyPassphrase,
    /// The keys in the ssh-agent. ❗ Picking this is the consent to show them to
    /// this server.
    Agent,
    /// This key file, with the typed passphrase when it needs one.
    KeyFile {
        /// Where it is on this machine.
        path: String,
    },
}

/// On the pick rather than on the params, so `params` never has to know this module.
impl SignInWith {
    /// What a round of this pick dials with: the picked key and no other, so a round
    /// that fails says something about the pick.
    #[must_use]
    pub(crate) fn offered_with(&self, mut params: SftpConnectionParams) -> SftpConnectionParams {
        match self {
            Self::Agent => {
                params.use_agent = true;
                params.key_file = None;
            }
            Self::KeyFile { path } => {
                params.use_agent = false;
                params.key_file = Some(cmdr_fs::native_text::os_path(path).to_path_buf());
            }
            Self::Password | Self::KeyPassphrase => {}
        }
        params
    }

    /// What this pick leaves behind once it CONNECTED: the params the next dial uses,
    /// and the ones to save.
    ///
    /// Picking the agent keeps a saved key file, which the ladder only reaches when
    /// the agent's keys stop working. ❗ Picking a key file switches the agent OFF:
    /// its keys go first, and each one a server turns down counts toward the limit
    /// that hangs up before the picked file's turn.
    #[must_use]
    pub(crate) fn kept_in(&self, mut params: SftpConnectionParams) -> SftpConnectionParams {
        match self {
            Self::Agent => {
                params.use_agent = true;
                params
            }
            Self::KeyFile { .. } => self.offered_with(params),
            Self::Password | Self::KeyPassphrase => params,
        }
    }
}

/// One round of a sign-in a person is watching.
///
/// ❌ No `Debug`: it holds a plaintext secret.
#[derive(Clone)]
pub struct SignInRound {
    /// What to offer.
    pub with: SignInWith,
    /// The secret they typed, if they typed one. It stands in for the store's
    /// answer and dies with the dial.
    pub typed_secret: Option<String>,
}

/// Why a server let nobody in, in the terms a sign-in sheet words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SignInReason {
    /// Nothing was offered. ❗ Not a rejection.
    NothingOffered,
    /// The server turned the password down.
    PasswordRejected,
    /// The server turned down every key it was shown.
    KeysRejected,
    /// There is no ssh-agent, or it holds no keys.
    AgentHoldsNoKeys,
    /// The key file is missing, unreadable, or not a private key.
    KeyFileUnreadable,
    /// The key file is encrypted, and nothing unlocked it.
    KeyPassphraseNeeded,
    /// The passphrase somebody typed doesn't unlock the key file.
    KeyPassphraseWrong,
}

impl SignInReason {
    /// Whether a credential was judged and found wrong, as opposed to one still missing.
    pub fn was_turned_down(self) -> bool {
        match self {
            Self::PasswordRejected | Self::KeysRejected | Self::KeyPassphraseWrong => true,
            Self::NothingOffered | Self::AgentHoldsNoKeys | Self::KeyFileUnreadable | Self::KeyPassphraseNeeded => {
                false
            }
        }
    }
}

/// A sign-in the server didn't let in, and what it would take instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignInRefusal {
    /// What the server says it takes.
    pub accepts: AcceptedMethods,
    /// Why this attempt didn't get in.
    pub reason: SignInReason,
    /// Whether the server turned something down, which is a spent attempt on a
    /// server that locks accounts.
    pub spent_an_attempt: bool,
}

impl SignInRefusal {
    /// What to ask the person for.
    pub fn shape(&self) -> SignInShape {
        let password_accepted = self.accepts.takes_typed_password();
        if !self.accepts.public_key {
            return if password_accepted {
                SignInShape::Password
            } else {
                SignInShape::Nothing
            };
        }
        let ask = match self.reason {
            SignInReason::KeyPassphraseNeeded | SignInReason::KeyPassphraseWrong => SshAsk::KeyPassphrase,
            SignInReason::KeysRejected | SignInReason::AgentHoldsNoKeys | SignInReason::KeyFileUnreadable => {
                SshAsk::Keys
            }
            SignInReason::NothingOffered | SignInReason::PasswordRejected if password_accepted => SshAsk::Password,
            SignInReason::NothingOffered | SignInReason::PasswordRejected => SshAsk::Keys,
        };
        SignInShape::Ssh { ask, password_accepted }
    }
}

/// What a sign-in on a session `rung` built would ask for, before any later dial
/// was turned down (a [`SignInRefusal`] knows better once there is one).
pub(crate) fn shape_of_rung(rung: AuthRungUsed, accepts: AcceptedMethods) -> SignInShape {
    match rung {
        AuthRungUsed::NoCredential
        | AuthRungUsed::Agent
        | AuthRungUsed::KeyFileThroughAgent
        | AuthRungUsed::KeyFile {
            passphrase_protected: false,
        } => SignInShape::Nothing,
        AuthRungUsed::KeyFile {
            passphrase_protected: true,
        } => SignInShape::Ssh {
            ask: SshAsk::KeyPassphrase,
            password_accepted: accepts.takes_typed_password(),
        },
        AuthRungUsed::Password | AuthRungUsed::KeyboardInteractive if accepts.public_key => SignInShape::Ssh {
            ask: SshAsk::Password,
            password_accepted: true,
        },
        AuthRungUsed::Password | AuthRungUsed::KeyboardInteractive => SignInShape::Password,
    }
}

/// What the rungs of one dial ran into, which adds up to its [`SignInReason`].
#[derive(Debug, Default)]
pub(crate) struct Tally {
    pub(crate) agent: Option<AgentTrouble>,
    pub(crate) key_file: Option<KeyFileTrouble>,
    pub(crate) password_rejected: bool,
}

/// Why the agent rung didn't get in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AgentTrouble {
    /// No agent, or an empty one.
    NoKeys,
    /// The server turned its keys down.
    Rejected,
}

/// Why the key-file rung didn't get in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyFileTrouble {
    /// Missing, unreadable, or not a private key.
    Unreadable,
    /// Encrypted, and nobody typed a passphrase.
    PassphraseNeeded,
    /// Encrypted, and the typed passphrase doesn't unlock it.
    PassphraseWrong,
    /// The server turned the key down.
    Rejected,
}

impl Tally {
    /// The refusal these add up to, on a server taking `accepts`.
    pub(crate) fn refusal(&self, accepts: AcceptedMethods, with: Option<&SignInWith>) -> SignInRefusal {
        SignInRefusal {
            accepts,
            reason: self.reason(accepts, with),
            spent_an_attempt: self.password_rejected
                || self.agent == Some(AgentTrouble::Rejected)
                || self.key_file == Some(KeyFileTrouble::Rejected),
        }
    }

    fn reason(&self, accepts: AcceptedMethods, with: Option<&SignInWith>) -> SignInReason {
        if self.password_rejected && matches!(with, Some(SignInWith::Password)) {
            return SignInReason::PasswordRejected;
        }
        // The key file first: somebody picked it for this server, so its trouble is
        // the one worth fixing.
        match self.key_file {
            Some(KeyFileTrouble::PassphraseWrong) => return SignInReason::KeyPassphraseWrong,
            Some(KeyFileTrouble::PassphraseNeeded) => return SignInReason::KeyPassphraseNeeded,
            _ if self.password_rejected => return SignInReason::PasswordRejected,
            Some(KeyFileTrouble::Unreadable) => return SignInReason::KeyFileUnreadable,
            Some(KeyFileTrouble::Rejected) => return SignInReason::KeysRejected,
            None => {}
        }
        // ❗ Agent keys that don't fit are nothing to report on a server that takes a
        // password nobody has typed yet: that's every password account of somebody
        // who also uses keys elsewhere.
        if with.is_none() && accepts.takes_typed_password() {
            return SignInReason::NothingOffered;
        }
        match self.agent {
            Some(AgentTrouble::Rejected) => SignInReason::KeysRejected,
            Some(AgentTrouble::NoKeys) => SignInReason::AgentHoldsNoKeys,
            None => SignInReason::NothingOffered,
        }
    }
}

/// One way of proving who we are, in the order the ladder tries them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AuthRung {
    /// The running ssh-agent signs for us. Nothing is stored and nothing is
    /// prompted, which is why it goes first.
    Agent,
    /// A private key file the user picked. Its PATH is a connection parameter;
    /// its passphrase, if it has one, is a secret and comes from the store.
    KeyFile(PathBuf),
    /// A password from the secret store.
    Password,
    /// The server drives the prompts. This is where 2FA lives.
    KeyboardInteractive,
}

/// The rung a live session was actually built on.
///
/// Recorded because it, not the ladder, decides what a dropped session may do on
/// its own: see [`reconnect_policy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthRungUsed {
    /// The server asked for nothing at all.
    NoCredential,
    /// The ssh-agent signed.
    Agent,
    /// The key file is encrypted and the ssh-agent, which holds the same key, signed
    /// for it. ❗ Its own rung rather than a protected [`Self::KeyFile`]: no secret was
    /// needed, so it comes back the way [`Self::Agent`] does.
    KeyFileThroughAgent,
    /// A key file, and whether unlocking it took a passphrase.
    KeyFile {
        /// `true` when the file was encrypted, so reconnecting needs a secret
        /// that is deliberately no longer held.
        passphrase_protected: bool,
    },
    /// A password from the store.
    Password,
    /// The server's own prompts.
    KeyboardInteractive,
}

impl AuthRungUsed {
    /// Whether the session was opened WITH a secret, which is what a sign-in needs to
    /// know before it writes one down: a session the agent, an unencrypted key file, or
    /// an open door let in proves nothing about a typed one.
    pub fn took_a_secret(self) -> bool {
        match self {
            Self::NoCredential
            | Self::Agent
            | Self::KeyFileThroughAgent
            | Self::KeyFile {
                passphrase_protected: false,
            } => false,
            Self::Password
            | Self::KeyboardInteractive
            | Self::KeyFile {
                passphrase_protected: true,
            } => true,
        }
    }
}

/// What a session built on a given rung may do when it drops, ❗ once the
/// per-server auto-reconnect toggle has already said yes.
///
/// ❗ This is the SECOND gate, never the first. [`unattended_reconnect`] is where
/// the toggle is asked, and a toggle that is off outranks every row here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReconnectPolicy {
    /// Rebuild the session as often as the backoff says. Nothing has to be
    /// asked, so nothing can be locked out.
    Freely,
    /// Re-read the secret store (the secret may have changed) and try ONCE. ❌
    /// Never a loop: repeated refusals lock accounts and trip rate limiters.
    RetryOnceFromStore,
    /// Only the user can move this forward. Report it and stop.
    NeedsCredentials,
}

/// Whether an unattended reconnect can actually happen, as this volume stands.
///
/// ❗ **The backend answers this so the frontend never infers it.** The two
/// toggles are independent — "remember the secret" is exactly "put it in the
/// Keychain", and "reconnect automatically" is exactly "may Cmdr redial
/// unattended" — but their COMBINATION has a real precondition, and this enum is
/// where it's stated: two rungs redial out of the secret store and can't do it
/// with nothing in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnattendedReconnect {
    /// The toggle is off. ❌ Nothing redials on its own, whatever is stored and
    /// whatever rung proved the session.
    TurnedOff,
    /// On, and it works: this rung needs no stored secret, or needs one and has
    /// it.
    Ready,
    /// ❗ On, and it cannot do anything: this rung redials out of the secret
    /// store and nothing is stored. This is the state a UI warns about, and the
    /// only honest way out is remembering the secret.
    NeedsStoredSecret,
    /// On, but this rung can never redial unattended however full the store is:
    /// the server asks the questions and there is nobody to answer them. ❌ Not
    /// [`Self::NeedsStoredSecret`], which would send the user off to remember a
    /// secret that still wouldn't buy a reconnect.
    RungCannot,
}

/// The rungs to offer, in order, on a server taking `accepts`.
///
/// A dial nobody is watching: agent first because it costs the user nothing, then
/// the key file they picked, then the two that need a secret. A server that refuses
/// a rung simply moves the ladder along; only running out of rungs is a failure.
///
/// A round of the sign-in sheet offers what the person picked and nothing else.
/// ❗ A typed password still goes behind the saved keys where the server takes no
/// password YET: that's a server that wants a key and then a password.
pub(crate) fn ladder(
    params: &SftpConnectionParams,
    with: Option<&SignInWith>,
    accepts: AcceptedMethods,
) -> Vec<AuthRung> {
    let agent = params.use_agent.then_some(AuthRung::Agent);
    let key_file = params.key_file.clone().map(AuthRung::KeyFile);
    let passwords = [AuthRung::Password, AuthRung::KeyboardInteractive];
    match with {
        None => agent.into_iter().chain(key_file).chain(passwords).collect(),
        Some(SignInWith::Password) if accepts.takes_typed_password() => passwords.to_vec(),
        Some(SignInWith::Password | SignInWith::Agent) => agent.into_iter().chain(key_file).collect(),
        Some(SignInWith::KeyPassphrase | SignInWith::KeyFile { .. }) => key_file.into_iter().collect(),
    }
}

/// What a dropped session built on `rung` may do unattended, ❗ asked only after
/// the toggle already said yes.
///
/// The two secret-backed rungs share a row on purpose: a password and a key
/// passphrase both come out of the same store, the store is re-read on every
/// dial, and a refusal on either one is a spent authentication attempt. So both
/// get exactly one try and then wait for a person.
pub(crate) fn reconnect_policy(rung: AuthRungUsed) -> ReconnectPolicy {
    match rung {
        // A vanished agent socket or a removed identity surfaces as a refusal on
        // the retry, which the reconnect loop reports as needing credentials.
        AuthRungUsed::NoCredential | AuthRungUsed::Agent => ReconnectPolicy::Freely,
        // The agent holds the unlocked key, so nothing has to be asked. An agent that
        // let go of it falls back to the stored passphrase on the retry, and to a
        // person after that.
        AuthRungUsed::KeyFileThroughAgent => ReconnectPolicy::Freely,
        AuthRungUsed::KeyFile {
            passphrase_protected: false,
        } => ReconnectPolicy::Freely,
        AuthRungUsed::KeyFile {
            passphrase_protected: true,
        }
        | AuthRungUsed::Password => ReconnectPolicy::RetryOnceFromStore,
        // The server asks the questions, so there is nobody to answer them.
        AuthRungUsed::KeyboardInteractive => ReconnectPolicy::NeedsCredentials,
    }
}

/// Whether an unattended reconnect can happen at all, given both toggles and the
/// rung the live session was built on.
///
/// ❗ **The toggle is asked first.** Off means off, so the rung and the store
/// never enter into it; that's what keeps neither toggle from silently changing
/// the other's meaning.
///
/// `secret_stored` is "the Keychain holds a secret for this account", which is
/// the whole meaning of the "remember the secret" toggle. ❗ Read it lazily: only
/// the two rungs that redial out of the store care, and a needless read is a
/// needless Keychain prompt.
pub(crate) fn unattended_reconnect(
    auto_reconnect: bool,
    rung: AuthRungUsed,
    secret_stored: bool,
) -> UnattendedReconnect {
    if !auto_reconnect {
        return UnattendedReconnect::TurnedOff;
    }
    match reconnect_policy(rung) {
        ReconnectPolicy::Freely => UnattendedReconnect::Ready,
        ReconnectPolicy::RetryOnceFromStore if secret_stored => UnattendedReconnect::Ready,
        ReconnectPolicy::RetryOnceFromStore => UnattendedReconnect::NeedsStoredSecret,
        ReconnectPolicy::NeedsCredentials => UnattendedReconnect::RungCannot,
    }
}

/// Whether a rung's unattended reconnect reads the secret store to do its work.
///
/// The lazy half of [`unattended_reconnect`]: a caller asks this before paying
/// for a Keychain read that only two rungs can use.
pub(crate) fn redials_from_the_store(rung: AuthRungUsed) -> bool {
    matches!(reconnect_policy(rung), ReconnectPolicy::RetryOnceFromStore)
}

#[cfg(test)]
#[path = "auth_test.rs"]
mod auth_test;
