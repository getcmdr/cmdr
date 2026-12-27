//! The lifecycle for a backend with no secret at all (NFS's `AUTH_SYS`): it
//! dials unattended with nothing to offer, and never rests in
//! `NeedsCredentials`.

use crate::testing::test_volume_id;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::volume::Retirement;
use crate::volume::host;
use crate::volume::host::credentials::CredentialStore;

struct NoSecretClient {
    liveness: Arc<Liveness>,
}

impl SessionClient for NoSecretClient {
    fn liveness(&self) -> &Arc<Liveness> {
        &self.liveness
    }

    async fn ping(&self) -> bool {
        true
    }
}

struct NoSecretBackend {
    session: HttpSession<NoSecretBackend>,
    host: VolumeHost,
    /// Every secret a dial was handed.
    dialed_with: Mutex<Vec<String>>,
    /// The runtime the last dial ran on.
    dialed_on: Mutex<Option<tokio::runtime::Id>>,
}

impl Retires for NoSecretBackend {
    fn retirement(&self) -> &Retirement {
        self.session.connection().retirement()
    }
}

impl HttpBackend for NoSecretBackend {
    type Client = NoSecretClient;

    const BACKEND: &'static str = "test";

    fn session(&self) -> &HttpSession<Self> {
        &self.session
    }

    fn host(&self) -> &VolumeHost {
        &self.host
    }

    fn credential_key(&self) -> Option<CredentialKey> {
        None
    }

    async fn dial(&self, secret: &str) -> Result<NoSecretClient, DialRefusal> {
        self.dialed_with.lock().unwrap().push(secret.to_string());
        *self.dialed_on.lock().unwrap() = Some(tokio::runtime::Handle::current().id());
        Ok(NoSecretClient {
            liveness: Arc::new(Liveness::new()),
        })
    }
}

/// A store that counts every read, so a cell can say none happened.
#[derive(Default)]
struct CountingStore {
    reads: AtomicUsize,
}

impl CredentialStore for CountingStore {
    fn credentials(&self, _service: &str, _scope: Option<&str>) -> Option<host::credentials::StoredCredentials> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        None
    }

    fn save_credentials(
        &self,
        _service: &str,
        _scope: Option<&str>,
        _credentials: &host::credentials::StoredCredentials,
    ) -> Result<(), host::credentials::CredentialsNotStored> {
        Ok(())
    }

    fn forget_credentials(
        &self,
        _service: &str,
        _scope: Option<&str>,
    ) -> Result<(), host::credentials::CredentialsNotForgotten> {
        Ok(())
    }
}

fn backend(store: Arc<CountingStore>) -> Arc<NoSecretBackend> {
    let host = VolumeHost::builder().credentials(store).build();
    Arc::new_cyclic(|me| NoSecretBackend {
        session: HttpSession::new(me, &test_volume_id("test-volume"), &host, None, true),
        host,
        dialed_with: Mutex::new(Vec::new()),
        dialed_on: Mutex::new(None),
    })
}

#[tokio::test]
async fn a_backend_with_no_secret_redials_unattended_without_reading_the_store() {
    let store = Arc::new(CountingStore::default());
    let backend = backend(Arc::clone(&store));

    backend.attempt_reconnect().await.expect("a no-secret backend redials");

    assert_eq!(*backend.dialed_with.lock().unwrap(), vec![String::new()]);
    assert_eq!(
        store.reads.load(Ordering::SeqCst),
        0,
        "nothing to read, so no Keychain prompt"
    );
    assert_eq!(backend.session().connection().state(), HttpConnectionState::Connected);
}

#[tokio::test]
async fn a_backend_with_no_secret_can_always_reconnect_unattended_while_its_switch_is_on() {
    let store = Arc::new(CountingStore::default());
    let backend = backend(Arc::clone(&store));

    assert_eq!(backend.unattended_reconnect().await, UnattendedReconnect::Possible);
    backend.set_auto_reconnect(false);
    assert_eq!(backend.unattended_reconnect().await, UnattendedReconnect::SwitchOff);
    assert_eq!(store.reads.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_backend_with_no_secret_refuses_a_sign_in_without_dialing_or_filing_it() {
    let store = Arc::new(CountingStore::default());
    let backend = backend(Arc::clone(&store));
    let sign_in = SignIn {
        username: String::new(),
        secret: "hunter2".to_string(),
        remember: true,
    };

    let refused = backend.remember_sign_in(sign_in).await;

    assert!(
        matches!(refused, Err(VolumeError::NotSupported)),
        "no account to sign in to"
    );
    assert!(backend.dialed_with.lock().unwrap().is_empty());
    assert_eq!(store.reads.load(Ordering::SeqCst), 0);
}

#[test]
fn a_session_takes_the_backends_own_silence_ladder() {
    let store = Arc::new(CountingStore::default());
    let host = VolumeHost::builder().credentials(store).build();
    let quick = Timings {
        quiet: std::time::Duration::from_secs(5),
        probe_budget: std::time::Duration::from_secs(5),
        unanswered_limit: 2,
    };
    let backend: Arc<NoSecretBackend> = Arc::new_cyclic(|me| NoSecretBackend {
        session: HttpSession::new(me, &test_volume_id("test-volume"), &host, None, true).with_silence_timings(quick),
        host: host.clone(),
        dialed_with: Mutex::new(Vec::new()),
        dialed_on: Mutex::new(None),
    });
    assert_eq!(backend.session().silence_timings(), quick);
}

/// A request that opens a pooled connection leaves the HTTP client's own task
/// behind, and so does a redial. Both have to survive a caller whose runtime ends
/// (an Ask Cmdr turn's).
#[test]
fn what_a_call_leaves_behind_lives_on_the_hosts_runtime() {
    let build = || tokio::runtime::Runtime::new().expect("a runtime builds");
    let (app, turn) = (build(), build());
    let host = VolumeHost::builder().runtime(app.handle().clone()).build();
    let backend = Arc::new_cyclic(|me| NoSecretBackend {
        session: HttpSession::new(me, &test_volume_id("test-volume"), &host, None, true),
        host,
        dialed_with: Mutex::new(Vec::new()),
        dialed_on: Mutex::new(None),
    });

    turn.block_on(backend.attempt_reconnect()).expect("redials");
    let worked_on = turn
        .block_on(backend.noting(async { Ok(tokio::runtime::Handle::current().id()) }))
        .expect("runs");

    assert_eq!(*backend.dialed_on.lock().unwrap(), Some(app.handle().id()));
    assert_eq!(worked_on, app.handle().id());
}
