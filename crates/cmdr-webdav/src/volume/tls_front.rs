//! TLS in front of [`AuthGate`](super::auth_gate::AuthGate), for the cells about
//! `https`: it takes a request off the encrypted connection, passes it on in the
//! clear, and hands the answer back. No Docker, unlike `webdav-fixture-tls`,
//! which offers one sign-in and can't say what it was sent.
//!
//! The certificate is self-signed, so a volume behind it pins it. It and its key
//! are test data (`test-fixtures/tls-front/`, `openssl req -x509` for
//! `127.0.0.1`), and guard nothing.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, Stream};

use super::auth_gate::request_end;

const CERTIFICATE: &[u8] = include_bytes!("../../test-fixtures/tls-front/certificate.der");
const KEY: &[u8] = include_bytes!("../../test-fixtures/tls-front/key.der");

/// Starts one in front of `upstream`, and says which port it's on. On threads of
/// its own, one per connection, which end with the test's process.
pub(super) fn start(upstream: u16) -> u16 {
    let config = ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("the provider speaks TLS 1.2 and 1.3")
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(CERTIFICATE)],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY)),
        )
        .expect("the key is the certificate's");
    let config = Arc::new(config);
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("binding the TLS front");
    let port = listener.local_addr().expect("the front's address").port();
    std::thread::spawn(move || {
        while let Ok((socket, _)) = listener.accept() {
            let config = Arc::clone(&config);
            std::thread::spawn(move || pass_on(socket, config, upstream));
        }
    });
    port
}

/// One connection, one request. A client that goes first (a refused certificate)
/// just ends it.
fn pass_on(mut socket: TcpStream, config: Arc<ServerConfig>, upstream: u16) {
    let mut tls = ServerConnection::new(config).expect("a connection off a checked config");
    let mut client = Stream::new(&mut tls, &mut socket);
    let mut request = Vec::new();
    let mut piece = [0u8; 16 * 1024];
    while request_end(&request).is_none() {
        match client.read(&mut piece) {
            Ok(read) if read > 0 => request.extend_from_slice(&piece[..read]),
            _ => return,
        }
    }
    let mut server = TcpStream::connect(("127.0.0.1", upstream)).expect("the gate behind the front");
    let mut answer = Vec::new();
    server.write_all(&request).expect("passing the request on");
    let _ = server.read_to_end(&mut answer);
    let _ = client.write_all(&answer);
    tls.send_close_notify();
    let _ = tls.complete_io(&mut socket);
}
