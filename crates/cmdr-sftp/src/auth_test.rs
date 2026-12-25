//! The ladder's order, and the per-rung reconnect rules.

use super::*;

/// A stock server: keys and a password.
const BOTH: AcceptedMethods = AcceptedMethods {
    public_key: true,
    password: true,
    keyboard_interactive: false,
};
const KEYS_ONLY: AcceptedMethods = AcceptedMethods {
    public_key: true,
    password: false,
    keyboard_interactive: false,
};
const PASSWORD_ONLY: AcceptedMethods = AcceptedMethods {
    public_key: false,
    password: true,
    keyboard_interactive: false,
};

fn params() -> SftpConnectionParams {
    SftpConnectionParams::new("testnas", 22, "test_user_1", "/srv/data")
}

#[test]
fn the_ladder_starts_with_what_costs_the_user_nothing() {
    let rungs = ladder(&params().with_key_file("/home/test_user_1/.ssh/id_ed25519"), None, BOTH);
    assert_eq!(
        rungs,
        vec![
            AuthRung::Agent,
            AuthRung::KeyFile(PathBuf::from("/home/test_user_1/.ssh/id_ed25519")),
            AuthRung::Password,
            AuthRung::KeyboardInteractive,
        ]
    );
}

#[test]
fn a_rung_with_nothing_behind_it_is_left_out() {
    // No agent and no key file means the two secret-backed rungs are the whole
    // ladder, which is what a fixture exercising password auth needs.
    let rungs = ladder(&params().without_agent(), None, BOTH);
    assert_eq!(rungs, vec![AuthRung::Password, AuthRung::KeyboardInteractive]);
}

#[test]
fn a_passphrase_protected_key_gets_the_same_one_try_a_password_does() {
    // The passphrase comes from the same store the password does, and the store
    // is re-read on every dial, so there is nothing about this rung that a single
    // unattended try can't carry. One try rather than a loop: a refused key is a
    // spent authentication attempt like any other.
    assert_eq!(
        reconnect_policy(AuthRungUsed::KeyFile {
            passphrase_protected: true
        }),
        ReconnectPolicy::RetryOnceFromStore
    );
}

#[test]
fn an_unencrypted_key_and_the_agent_reconnect_freely() {
    assert_eq!(
        reconnect_policy(AuthRungUsed::KeyFile {
            passphrase_protected: false
        }),
        ReconnectPolicy::Freely
    );
    assert_eq!(reconnect_policy(AuthRungUsed::Agent), ReconnectPolicy::Freely);
}

#[test]
fn a_password_gets_exactly_one_fresh_read_from_the_store() {
    // Once, because the password may have been changed since; not in a loop,
    // because repeated wrong passwords lock accounts.
    assert_eq!(
        reconnect_policy(AuthRungUsed::Password),
        ReconnectPolicy::RetryOnceFromStore
    );
}

#[test]
fn keyboard_interactive_never_reconnects_unattended() {
    // This is where 2FA lives: there is nobody to answer the server's prompts.
    assert_eq!(
        reconnect_policy(AuthRungUsed::KeyboardInteractive),
        ReconnectPolicy::NeedsCredentials
    );
}

// ── The two toggles, and the precondition between them ───────────────

#[test]
fn the_toggle_being_off_outranks_every_rung() {
    // "Never redial unattended" means exactly that, whatever is stored and
    // whatever proved the last session. ❗ The toggle is asked FIRST, so the
    // answer never depends on the rung when it's off.
    for rung in [
        AuthRungUsed::Agent,
        AuthRungUsed::KeyFile {
            passphrase_protected: false,
        },
        AuthRungUsed::KeyFile {
            passphrase_protected: true,
        },
        AuthRungUsed::Password,
        AuthRungUsed::KeyboardInteractive,
    ] {
        for secret_stored in [false, true] {
            assert_eq!(
                unattended_reconnect(false, rung, secret_stored),
                UnattendedReconnect::TurnedOff,
                "{rung:?} with secret_stored={secret_stored}"
            );
        }
    }
}

#[test]
fn the_rungs_that_need_no_secret_are_ready_with_an_empty_store() {
    // Nothing has to be read for either of these, so an empty store says nothing
    // about whether they can come back.
    for rung in [
        AuthRungUsed::Agent,
        AuthRungUsed::KeyFile {
            passphrase_protected: false,
        },
    ] {
        assert_eq!(unattended_reconnect(true, rung, false), UnattendedReconnect::Ready);
    }
}

#[test]
fn a_toggle_that_is_on_and_cannot_work_says_so_rather_than_reading_as_ready() {
    // ❗ The precondition, stated instead of implied: the two rungs that redial
    // out of the secret store can't do it with nothing in it. The frontend must
    // be able to warn about this rather than infer it.
    for rung in [
        AuthRungUsed::Password,
        AuthRungUsed::KeyFile {
            passphrase_protected: true,
        },
    ] {
        assert_eq!(
            unattended_reconnect(true, rung, false),
            UnattendedReconnect::NeedsStoredSecret,
            "{rung:?}"
        );
        assert_eq!(
            unattended_reconnect(true, rung, true),
            UnattendedReconnect::Ready,
            "{rung:?}"
        );
    }
}

#[test]
fn keyboard_interactive_says_the_toggle_cannot_help_it() {
    // The server asks the questions and there is nobody to answer them, so a
    // stored secret changes nothing. ❌ Never `NeedsStoredSecret`: that would send
    // the user off to remember a secret that still wouldn't buy a reconnect.
    for secret_stored in [false, true] {
        assert_eq!(
            unattended_reconnect(true, AuthRungUsed::KeyboardInteractive, secret_stored),
            UnattendedReconnect::RungCannot
        );
    }
}

// ── What a person picked ─────────────────────────────────────────────

fn key_file(path: &str) -> SignInWith {
    SignInWith::KeyFile { path: path.to_string() }
}

/// A round offers what was picked and nothing beside it: an agent's keys in front of a
/// picked file, or a stored password behind it, spend attempts nobody asked for.
#[test]
fn a_round_offers_only_what_was_picked() {
    let saved = params().with_key_file("/keys/saved");
    let rungs = |with: SignInWith| ladder(&with.offered_with(saved.clone()), Some(&with), BOTH);

    assert_eq!(rungs(SignInWith::Agent), vec![AuthRung::Agent]);
    assert_eq!(
        rungs(key_file("/keys/picked")),
        vec![AuthRung::KeyFile(PathBuf::from("/keys/picked"))]
    );
    assert_eq!(
        rungs(SignInWith::KeyPassphrase),
        vec![AuthRung::KeyFile(PathBuf::from("/keys/saved"))]
    );
    assert_eq!(
        rungs(SignInWith::Password),
        vec![AuthRung::Password, AuthRung::KeyboardInteractive]
    );
}

/// The pick that connected is what the next dial uses, and picking the agent doesn't
/// throw a saved key file away.
#[test]
fn a_pick_that_connected_changes_the_next_dial() {
    let saved = params().without_agent().with_key_file("/keys/saved");

    let agent = SignInWith::Agent.kept_in(saved.clone());
    assert!(agent.use_agent);
    assert_eq!(agent.key_file, Some(PathBuf::from("/keys/saved")));

    let picked = key_file("/keys/picked").kept_in(params());
    assert!(
        !picked.use_agent,
        "its keys would go first and use up the server's attempts"
    );
    assert_eq!(picked.key_file, Some(PathBuf::from("/keys/picked")));

    let password = SignInWith::Password.kept_in(saved);
    assert!(
        !password.use_agent,
        "typing a password is no consent to show agent keys"
    );
}

// ── Why nobody got in ────────────────────────────────────────────────

#[test]
fn the_reason_names_what_the_person_can_fix() {
    use AgentTrouble as Agent;
    use KeyFileTrouble as File;
    let tally = |agent, key_file, password_rejected| Tally {
        agent,
        key_file,
        password_rejected,
    };
    let typed = Some(SignInWith::Password);
    for (what, tally, accepts, with, expected) in [
        (
            "nothing to offer",
            tally(None, None, false),
            KEYS_ONLY,
            None,
            SignInReason::NothingOffered,
        ),
        (
            "an empty agent, keys only",
            tally(Some(Agent::NoKeys), None, false),
            KEYS_ONLY,
            None,
            SignInReason::AgentHoldsNoKeys,
        ),
        (
            "keys that don't fit, keys only",
            tally(Some(Agent::Rejected), None, false),
            KEYS_ONLY,
            None,
            SignInReason::KeysRejected,
        ),
        // Every password account of somebody who uses keys elsewhere looks like this.
        (
            "keys that don't fit, a password would",
            tally(Some(Agent::Rejected), None, false),
            BOTH,
            None,
            SignInReason::NothingOffered,
        ),
        (
            "the agent, picked",
            tally(Some(Agent::Rejected), None, false),
            BOTH,
            Some(SignInWith::Agent),
            SignInReason::KeysRejected,
        ),
        (
            "an empty agent, picked",
            tally(Some(Agent::NoKeys), None, false),
            BOTH,
            Some(SignInWith::Agent),
            SignInReason::AgentHoldsNoKeys,
        ),
        (
            "a locked key file behind the agent",
            tally(Some(Agent::Rejected), Some(File::PassphraseNeeded), false),
            KEYS_ONLY,
            None,
            SignInReason::KeyPassphraseNeeded,
        ),
        (
            "a key file that went missing",
            tally(None, Some(File::Unreadable), false),
            BOTH,
            None,
            SignInReason::KeyFileUnreadable,
        ),
        (
            "a stored password behind a key file that went missing",
            tally(None, Some(File::Unreadable), true),
            BOTH,
            None,
            SignInReason::PasswordRejected,
        ),
        (
            "a typed password beside a locked key",
            tally(None, Some(File::PassphraseNeeded), true),
            BOTH,
            typed,
            SignInReason::PasswordRejected,
        ),
    ] {
        assert_eq!(tally.refusal(accepts, with.as_ref()).reason, expected, "{what}");
    }
}

/// What the sheet asks for: ❌ never a password on a server that takes none, and a
/// passphrase by its own name.
#[test]
fn the_shape_asks_for_what_the_server_takes() {
    let shape = |accepts, reason| {
        SignInRefusal {
            accepts,
            reason,
            spent_an_attempt: false,
        }
        .shape()
    };
    let ssh = |ask, password_accepted| SignInShape::Ssh { ask, password_accepted };

    assert_eq!(shape(KEYS_ONLY, SignInReason::NothingOffered), ssh(SshAsk::Keys, false));
    assert_eq!(shape(BOTH, SignInReason::NothingOffered), ssh(SshAsk::Password, true));
    assert_eq!(shape(BOTH, SignInReason::KeysRejected), ssh(SshAsk::Keys, true));
    assert_eq!(
        shape(KEYS_ONLY, SignInReason::KeyPassphraseNeeded),
        ssh(SshAsk::KeyPassphrase, false)
    );
    assert_eq!(
        shape(PASSWORD_ONLY, SignInReason::NothingOffered),
        SignInShape::Password
    );
    assert_eq!(shape(PASSWORD_ONLY, SignInReason::KeysRejected), SignInShape::Password);
    assert_eq!(
        shape(AcceptedMethods::default(), SignInReason::NothingOffered),
        SignInShape::Nothing,
        "a server taking nothing we speak has nothing to ask a person for"
    );
}

/// The agent signed for the encrypted file, so no secret stands between a dropped
/// session and the next one.
#[test]
fn an_encrypted_key_the_agent_signs_for_reconnects_freely() {
    assert_eq!(
        reconnect_policy(AuthRungUsed::KeyFileThroughAgent),
        ReconnectPolicy::Freely
    );
    assert_eq!(
        unattended_reconnect(true, AuthRungUsed::KeyFileThroughAgent, false),
        UnattendedReconnect::Ready
    );
    assert_eq!(
        shape_of_rung(AuthRungUsed::KeyFileThroughAgent, KEYS_ONLY),
        SignInShape::Nothing
    );
}

/// A password session on a server that also takes keys offers the switch to one.
#[test]
fn a_password_session_offers_keys_where_the_server_takes_them() {
    assert_eq!(
        shape_of_rung(AuthRungUsed::Password, BOTH),
        SignInShape::Ssh {
            ask: SshAsk::Password,
            password_accepted: true
        }
    );
    assert_eq!(
        shape_of_rung(AuthRungUsed::Password, PASSWORD_ONLY),
        SignInShape::Password
    );
}
