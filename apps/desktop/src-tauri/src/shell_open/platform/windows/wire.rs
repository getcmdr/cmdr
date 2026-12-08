//! What a second launch sends the running Cmdr over the named pipe, and the pipe's name.
//!
//! Pure, so every host tests it. One message per connection: a 4-byte little-endian length,
//! then that many bytes of JSON, answered with one [`ACK`] byte. The server treats it as untrusted: any process of this user can
//! connect, so a message can only ever do what its launch could (show a path, run a task,
//! raise the window), and a malformed or oversized one is dropped whole.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::request::{MAX_PATHS, ShellRequest};

/// The one wire version. A message stamped otherwise is refused, not guessed at.
const VERSION: u32 = 1;

/// The largest message the server reads. A real launch carries one path, which fits many times
/// over; the cap only bounds what a stranger can make the server buffer.
pub(crate) const MAX_MESSAGE_BYTES: usize = 64 * 1024;

/// The server's answer once it took a message: the sender may exit.
pub(crate) const ACK: u8 = 1;

/// Whether the byte the sender read back (`None`: nothing came) is the server's [`ACK`].
pub(crate) fn is_ack(reply: Option<u8>) -> bool {
    reply == Some(ACK)
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    v: u32,
    #[serde(flatten)]
    request: ShellRequest,
}

/// Why the server dropped a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum WireRefusal {
    // allowed-pluralize-noun: the cap is a constant far above one
    #[error("the message is over {MAX_MESSAGE_BYTES} bytes")]
    TooLarge,
    #[error("the message isn't a request this build reads")]
    Malformed,
    #[error("the message carries an unknown wire version")]
    UnknownVersion,
    // allowed-pluralize-noun: the cap is a constant far above one
    #[error("the message carries more than {MAX_PATHS} paths")]
    TooManyPaths,
}

/// The bytes the sender writes.
pub(crate) fn encode(request: &ShellRequest) -> Vec<u8> {
    let envelope = Envelope {
        v: VERSION,
        request: request.clone(),
    };
    // A `ShellRequest` is strings and unit variants: serializing it can't fail.
    serde_json::to_vec(&envelope).expect("a ShellRequest always serializes")
}

/// The whole message the sender writes: the length header, then [`encode`]'s bytes.
pub(crate) fn frame(request: &ShellRequest) -> Vec<u8> {
    let body = encode(request);
    let len = u32::try_from(body.len()).unwrap_or(u32::MAX);
    let mut framed = len.to_le_bytes().to_vec();
    framed.extend(body);
    framed
}

/// How many body bytes follow a length header, or why the server won't read them.
pub(crate) fn body_len(header: [u8; 4]) -> Result<usize, WireRefusal> {
    let len = usize::try_from(u32::from_le_bytes(header)).map_err(|_| WireRefusal::TooLarge)?;
    if len > MAX_MESSAGE_BYTES {
        return Err(WireRefusal::TooLarge);
    }
    Ok(len)
}

/// The request in `bytes`, or why it was dropped.
pub(crate) fn decode(bytes: &[u8]) -> Result<ShellRequest, WireRefusal> {
    if bytes.len() > MAX_MESSAGE_BYTES {
        return Err(WireRefusal::TooLarge);
    }
    let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| WireRefusal::Malformed)?;
    if envelope.v != VERSION {
        return Err(WireRefusal::UnknownVersion);
    }
    if let ShellRequest::Open { paths } = &envelope.request
        && paths.len() > MAX_PATHS
    {
        return Err(WireRefusal::TooManyPaths);
    }
    Ok(envelope.request)
}

/// The pipe a Cmdr on `data_dir` listens on.
///
/// One per data dir, the instance lock's own unit (`crate::instance_lock`), so a dev build, a
/// worktree build, and the installed app each answer only their own launches. Hashed, because
/// a pipe name can't hold a path's `\`; lowercased first, since Windows paths are
/// case-insensitive and Explorer and the jump list may spell the same dir two ways.
pub(crate) fn pipe_name(data_dir: &Path) -> String {
    let key = data_dir.to_string_lossy().to_lowercase();
    let digest = <sha2::Sha256 as sha2::Digest>::digest(key.as_bytes());
    let hex: String = digest.iter().take(16).map(|byte| format!("{byte:02x}")).collect();
    format!(r"\\.\pipe\cmdr-shell-open-{hex}")
}

#[cfg(test)]
mod tests {
    use super::super::request::JumpTask;
    use super::*;

    #[test]
    fn every_request_round_trips() {
        for request in [
            ShellRequest::Raise,
            ShellRequest::Task {
                task: JumpTask::LatestDownload,
            },
            ShellRequest::Open {
                paths: vec![r"C:\Users\test_user_1\Ünïcode \ x".to_string(), r"C:\".to_string()],
            },
        ] {
            assert_eq!(decode(&encode(&request)), Ok(request));
        }
    }

    #[test]
    fn only_the_ack_byte_lets_the_sender_go() {
        assert!(is_ack(Some(ACK)));
        assert!(!is_ack(Some(0)));
        assert!(!is_ack(None));
    }

    #[test]
    fn a_frame_carries_its_body_length() {
        let request = ShellRequest::Raise;
        let framed = frame(&request);
        let header: [u8; 4] = framed[..4].try_into().expect("four bytes");
        assert_eq!(body_len(header), Ok(framed.len() - 4));
        assert_eq!(decode(&framed[4..]), Ok(request));
        let too_long = u32::try_from(MAX_MESSAGE_BYTES + 1).expect("fits").to_le_bytes();
        assert_eq!(body_len(too_long), Err(WireRefusal::TooLarge));
    }

    #[test]
    fn the_wire_shape_is_stable() {
        let bytes = encode(&ShellRequest::Task {
            task: JumpTask::Settings,
        });
        assert_eq!(
            String::from_utf8(bytes).expect("utf-8"),
            r#"{"v":1,"kind":"task","task":"settings"}"#
        );
    }

    #[test]
    fn junk_and_other_versions_are_refused() {
        assert_eq!(decode(b"not json"), Err(WireRefusal::Malformed));
        assert_eq!(decode(br#"{"v":1,"kind":"format"}"#), Err(WireRefusal::Malformed));
        assert_eq!(decode(br#"{"kind":"raise"}"#), Err(WireRefusal::Malformed));
        assert_eq!(decode(br#"{"v":2,"kind":"raise"}"#), Err(WireRefusal::UnknownVersion));
    }

    #[test]
    fn oversized_messages_are_refused() {
        let paths = vec!["C:\\a".to_string(); MAX_PATHS + 1];
        assert_eq!(
            decode(&encode(&ShellRequest::Open { paths })),
            Err(WireRefusal::TooManyPaths)
        );
        assert_eq!(decode(&vec![b' '; MAX_MESSAGE_BYTES + 1]), Err(WireRefusal::TooLarge));
    }

    #[test]
    fn the_pipe_is_per_data_dir_and_ignores_case() {
        let a = pipe_name(Path::new(r"C:\Users\test_user_1\AppData\Roaming\com.veszelovszki.cmdr"));
        let b = pipe_name(Path::new(r"c:\users\TEST_USER_1\appdata\roaming\com.veszelovszki.cmdr"));
        let dev = pipe_name(Path::new(
            r"C:\Users\test_user_1\AppData\Roaming\com.veszelovszki.cmdr-dev",
        ));
        assert_eq!(a, b);
        assert_ne!(a, dev);
        assert!(a.starts_with(r"\\.\pipe\cmdr-shell-open-"));
        assert!(!a["\\\\.\\pipe\\".len()..].contains('\\'));
    }
}
