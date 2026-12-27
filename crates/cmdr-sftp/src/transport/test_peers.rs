//! An SSH server and an ssh-agent that run inside a test, so a cell can assert on
//! what Cmdr OFFERED rather than on what got in.
//!
//! A real `sshd` only shows whether a sign-in worked. Which keys were shown to it,
//! and whether a password ever crossed, are the server's to know, so these cells
//! bring a server that writes them down. In `transport` because they name `russh`.

use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};

use cmdr_fs::ignore_poison::IgnorePoison;
use russh::keys::agent::client::AgentClient;
use russh::keys::{HashAlg, PrivateKey, PublicKey};
use russh::server::{self, Auth, PublicKeyOffer, VerifiedPublicKey};
use russh::{MethodKind, MethodSet};

use super::platform::Connecting;

/// One thing a client did while signing in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Seen {
    /// The method question every sign-in opens with.
    None,
    /// A password, as sent.
    Password(String),
    /// A key shown to the server, by its `SHA256:…` fingerprint.
    KeyOffered(String),
}

/// What the server takes, and who it lets in.
#[derive(Clone, Default)]
pub(crate) struct Door {
    pub methods: Vec<MethodKind>,
    pub password: Option<String>,
    pub key: Option<PublicKey>,
    /// A key gets the client halfway: the server then asks for the password.
    pub key_then_password: bool,
    /// Lets anybody in who asks with `none`.
    pub open: bool,
    /// Serves SFTP this way once somebody is in; `None` turns every channel away.
    pub sftp: Option<FakeSftp>,
}

/// How a [`FakeSftp`] answers a realpath.
#[derive(Clone, Copy, Default)]
pub(crate) enum Realpath {
    /// This path, in the server's own bytes.
    Is(&'static [u8]),
    /// `SSH_FX_OP_UNSUPPORTED`.
    #[default]
    Refused,
    /// Never.
    Silent,
}

/// The least of an SFTP v3 server: it says hello, answers realpath and stat, and turns
/// down everything else. For what no Docker server does, like refusing realpath.
#[derive(Clone, Copy, Default)]
pub(crate) struct FakeSftp {
    pub realpath: Realpath,
    pub folders: &'static [&'static str],
    pub files: &'static [&'static str],
    /// What every folder lists, in the server's own bytes, each a plain file. A name in here
    /// can be removed, renamed, and stat'ed in any folder. ❗ Nothing changes for it.
    pub names: &'static [&'static [u8]],
}

impl FakeSftp {
    /// Whether the path a request's `body` starts with ends in one of [`Self::names`].
    fn lists(&self, body: &[u8]) -> bool {
        let Some((len, rest)) = body.split_first_chunk::<4>() else {
            return false;
        };
        let path = rest.get(..u32::from_be_bytes(*len) as usize).unwrap_or_default();
        path.rsplit(|byte| *byte == b'/')
            .next()
            .is_some_and(|name| self.names.contains(&name))
    }

    /// The reply to one packet (its length prefix taken off), or `None` for silence.
    fn answer(&self, packet: &[u8], listed: &std::cell::Cell<bool>) -> Option<Vec<u8>> {
        const INIT: u8 = 1;
        const REALPATH: u8 = 16;
        const STAT: u8 = 17;
        const LSTAT: u8 = 7;
        const CLOSE: u8 = 4;
        const OPENDIR: u8 = 11;
        const READDIR: u8 = 12;
        const REMOVE: u8 = 13;
        const MKDIR: u8 = 14;
        const RENAME: u8 = 18;
        let (&kind, rest) = packet.split_first()?;
        if kind == INIT {
            return Some(framed(&[&[2], &3u32.to_be_bytes()]));
        }
        let (id, body) = rest.split_at(4);
        // Status code, then an empty message and language.
        let status = |code: u32| framed(&[&[101], id, &code.to_be_bytes(), &[0; 8]]);
        let (ok, end, no_such_file, unsupported) = (0, 1, 2, 8);
        // Each handle names one READDIR's worth: "0" has the names, "1" is spent.
        Some(match kind {
            REALPATH => match self.realpath {
                Realpath::Silent => return None,
                Realpath::Refused => status(unsupported),
                Realpath::Is(path) => {
                    let len = u32::try_from(path.len()).expect("a short path").to_be_bytes();
                    // One name, its long form the same, and no attributes.
                    framed(&[&[104], id, &1u32.to_be_bytes(), &len, path, &len, path, &[0; 4]])
                }
            },
            OPENDIR => framed(&[&[102], id, &1u32.to_be_bytes(), b"0"]),
            READDIR if !listed.replace(true) => {
                let count = u32::try_from(self.names.len()).expect("a few names");
                let mut entries = Vec::new();
                for name in self.names {
                    let len = u32::try_from(name.len()).expect("a short name").to_be_bytes();
                    // The name, its long form the same, and the permissions alone.
                    entries.extend(
                        [
                            &len[..],
                            name,
                            &len,
                            name,
                            &4u32.to_be_bytes(),
                            &0o100_644u32.to_be_bytes(),
                        ]
                        .concat(),
                    );
                }
                framed(&[&[104], id, &count.to_be_bytes(), &entries])
            }
            READDIR => status(end),
            CLOSE => {
                listed.set(false);
                status(ok)
            }
            REMOVE | RENAME if self.lists(body) => status(ok),
            MKDIR => status(ok),
            STAT | LSTAT => {
                let path = std::str::from_utf8(body.get(4..).unwrap_or_default()).unwrap_or_default();
                let mode: u32 = if self.folders.contains(&path) {
                    0o040_755
                } else if self.files.contains(&path) || self.lists(body) {
                    0o100_644
                } else {
                    return Some(status(no_such_file));
                };
                // Attributes holding the permissions alone.
                framed(&[&[105], id, &4u32.to_be_bytes(), &mode.to_be_bytes()])
            }
            _ => status(unsupported),
        })
    }
}

/// One SFTP packet: `parts`, behind their length.
fn framed(parts: &[&[u8]]) -> Vec<u8> {
    let body = parts.concat();
    let mut packet = u32::try_from(body.len())
        .expect("a short packet")
        .to_be_bytes()
        .to_vec();
    packet.extend(body);
    packet
}

/// A server that writes down what it was offered.
pub(crate) struct RecordingServer {
    pub port: u16,
    pub host_key: PrivateKey,
    seen: Arc<Mutex<Vec<Seen>>>,
    packets: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl RecordingServer {
    /// Every SFTP request of `kind` so far, from its request id's end: the path or paths as sent.
    pub(crate) fn requests(&self, kind: u8) -> Vec<Vec<u8>> {
        let packets = self.packets.lock_ignore_poison();
        let of_kind = packets.iter().filter(|packet| packet.first() == Some(&kind));
        of_kind.map(|packet| packet[5..].to_vec()).collect()
    }

    /// Everything offered so far, in order.
    pub(crate) fn seen(&self) -> Vec<Seen> {
        self.seen.lock_ignore_poison().clone()
    }

    pub(crate) fn passwords(&self) -> Vec<String> {
        self.seen()
            .into_iter()
            .filter_map(|seen| match seen {
                Seen::Password(password) => Some(password),
                _ => None,
            })
            .collect()
    }

    pub(crate) fn keys_offered(&self) -> Vec<String> {
        self.seen()
            .into_iter()
            .filter_map(|seen| match seen {
                Seen::KeyOffered(key) => Some(key),
                _ => None,
            })
            .collect()
    }

    /// Starts one on a port of its own.
    pub(crate) async fn start(door: Door) -> Self {
        let host_key = fresh_key();
        let mut config = server::Config {
            methods: MethodSet::from(door.methods.as_slice()),
            keys: vec![host_key.clone()],
            auth_rejection_time: std::time::Duration::ZERO,
            ..server::Config::default()
        };
        config.auth_rejection_time_initial = Some(std::time::Duration::ZERO);
        let config = Arc::new(config);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let port = listener.local_addr().expect("a bound port").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        let sent = Arc::new(Mutex::new(Vec::new()));
        let packets = Arc::clone(&sent);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let handler = Recorder {
                    door: door.clone(),
                    unread: Vec::new(),
                    listed: std::cell::Cell::new(false),
                    packets: Arc::clone(&packets),
                    seen: Arc::clone(&recorded),
                };
                let config = Arc::clone(&config);
                tokio::spawn(async move {
                    if let Ok(session) = server::run_stream(config, stream, handler).await {
                        let _ended = session.await;
                    }
                });
            }
        });
        Self {
            port,
            host_key,
            seen,
            packets: sent,
        }
    }
}

struct Recorder {
    door: Door,
    /// SFTP bytes that don't make a whole packet yet.
    unread: Vec<u8>,
    /// Whether the open folder handed its names out already.
    listed: std::cell::Cell<bool>,
    seen: Arc<Mutex<Vec<Seen>>>,
    packets: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl Recorder {
    fn saw(&self, seen: Seen) {
        self.seen.lock_ignore_poison().push(seen);
    }

    /// A refusal naming the methods this door takes, the way OpenSSH does: russh
    /// itself would drop the method that was just refused from the list.
    fn refuse(&self) -> Auth {
        Auth::Reject {
            proceed_with_methods: Some(MethodSet::from(self.door.methods.as_slice())),
            partial_success: false,
        }
    }
}

impl server::Handler for Recorder {
    type Error = russh::Error;

    async fn channel_open_session(
        &mut self,
        _channel: russh::Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        // Dropping `reply` turns the channel away.
        if self.door.sftp.is_some() {
            reply.accept().await;
        }
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel: russh::ChannelId,
        _name: &str,
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)
    }

    async fn data(
        &mut self,
        channel: russh::ChannelId,
        data: &[u8],
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        let Some(sftp) = self.door.sftp else { return Ok(()) };
        self.unread.extend_from_slice(data);
        while let Some(len) = self
            .unread
            .first_chunk::<4>()
            .map(|len| u32::from_be_bytes(*len) as usize)
        {
            if self.unread.len() < 4 + len {
                break;
            }
            let packet: Vec<u8> = self.unread.drain(..4 + len).skip(4).collect();
            self.packets.lock_ignore_poison().push(packet.clone());
            if let Some(reply) = sftp.answer(&packet, &self.listed) {
                session.data(channel, reply)?;
            }
        }
        Ok(())
    }

    async fn auth_none(&mut self, _user: &str) -> Result<Auth, Self::Error> {
        self.saw(Seen::None);
        Ok(if self.door.open { Auth::Accept } else { self.refuse() })
    }

    async fn auth_password(&mut self, _user: &str, password: &str) -> Result<Auth, Self::Error> {
        self.saw(Seen::Password(password.to_string()));
        Ok(if self.door.password.as_deref() == Some(password) {
            Auth::Accept
        } else {
            self.refuse()
        })
    }

    async fn auth_publickey_offered(&mut self, _user: &str, offer: PublicKeyOffer<'_>) -> Result<Auth, Self::Error> {
        self.saw(Seen::KeyOffered(fingerprint(offer.public_key)));
        Ok(match &self.door.key {
            Some(key) if key.key_data() == offer.public_key.key_data() => Auth::Accept,
            _ => self.refuse(),
        })
    }

    async fn auth_publickey(&mut self, _user: &str, _key: VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
        Ok(if self.door.key_then_password {
            Auth::Reject {
                proceed_with_methods: Some(MethodSet::from([MethodKind::Password].as_slice())),
                partial_success: true,
            }
        } else {
            Auth::Accept
        })
    }
}

/// How a cell names a key.
pub(crate) fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// A key nobody has seen before.
pub(crate) fn fresh_key() -> PrivateKey {
    PrivateKey::from(russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&random_seed()))
}

/// The key in the file at `path`, unlocked with `passphrase`.
pub(crate) fn unlocked(path: &std::path::Path, passphrase: &str) -> PrivateKey {
    russh::keys::load_secret_key(path, Some(passphrase)).expect("a key file and its passphrase")
}

fn random_seed() -> [u8; 32] {
    use std::hash::{BuildHasher, Hasher, RandomState};
    let mut seed = [0; 32];
    for part in seed.chunks_mut(8) {
        // Unique, ❌ not secret: these keys open nothing outside the test.
        part.copy_from_slice(&RandomState::new().build_hasher().finish().to_le_bytes());
    }
    seed
}

/// The port of the agent this process finds, or 0 for none.
static AGENT_PORT: AtomicU16 = AtomicU16::new(0);

/// Starts an ssh-agent holding `keys`, in that order, and makes it the one this
/// process finds. Hold the answer for as long as the agent should run.
///
/// ❗ Process-wide, which is only sound under nextest's process-per-test model. Over
/// loopback TCP rather than the OS's own agent socket, so it runs on every OS.
pub(crate) async fn run_agent_holding(keys: &[PrivateKey]) -> RunningAgent {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a free port");
    let port = listener.local_addr().expect("a bound port").port();
    let connections = futures_util::stream::unfold(listener, |listener| async move {
        let accepted = listener.accept().await.map(|(stream, _)| stream);
        Some((accepted, listener))
    });
    tokio::spawn(russh::keys::agent::server::serve(Box::pin(connections), ()));

    AGENT_PORT.store(port, Ordering::SeqCst);
    let mut client = connect_agent().await.expect("the test agent answers");
    for key in keys {
        client.add_identity(key, &[]).await.expect("the test agent takes a key");
    }
    RunningAgent
}

/// Stands in for `platform::connect_agent` in this crate's tests.
pub(super) fn connect_agent() -> Connecting {
    Box::pin(async {
        let port = AGENT_PORT.load(Ordering::SeqCst);
        if port == 0 {
            return None;
        }
        let stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.ok()?;
        Some(AgentClient::connect(stream).dynamic())
    })
}

/// Takes the test agent away again when dropped.
pub(crate) struct RunningAgent;

impl Drop for RunningAgent {
    fn drop(&mut self) {
        AGENT_PORT.store(0, Ordering::SeqCst);
    }
}
