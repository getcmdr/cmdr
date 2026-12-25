//! What a second launch sends the running Cmdr, over Windows' named pipe and Linux's Unix socket
//! alike.
//!
//! Pure, so every host tests it. One message per connection: a 4-byte little-endian length,
//! then that many bytes of JSON, answered with one [`ACK`] byte. The server treats it as untrusted:
//! any process of this user can connect, so a message can only ever do what its launch could (show
//! a path, run a task, open a settings link, raise the window), and a malformed or oversized one is
//! dropped whole.

use serde::{Deserialize, Serialize};

use super::request::{MAX_PATHS, ShellRequest};

/// The one wire version. A message stamped otherwise is refused, not guessed at.
///
/// ❌ Don't raise it for a new request kind: a Cmdr that doesn't know the kind refuses it unacked,
/// and the sender falls back (`super::handoff::hand_over`). Raising it would lose every request,
/// the ones an older Cmdr reads fine included.
const VERSION: u32 = 1;

/// The largest message the server reads. A real launch carries one path, which fits many times
/// over; the cap only bounds what a stranger can make the server buffer.
pub(crate) const MAX_MESSAGE_BYTES: usize = 64 * 1024;

/// The server's answer once it took a message: the sender may exit.
pub(crate) const ACK: u8 = 1;

/// The longest activation token passed on. Real ones are under 100 bytes.
const MAX_TOKEN_BYTES: usize = 512;

/// A launch as it travels: what it asks for, and the desktop's leave to come forward.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Launch {
    pub(crate) request: ShellRequest,
    /// Linux: the token the desktop gave this launch (`XDG_ACTIVATION_TOKEN`), which the running
    /// Cmdr needs to raise its window under Wayland. Windows passes that right on by process id.
    pub(crate) activation_token: Option<String>,
}

impl From<ShellRequest> for Launch {
    fn from(request: ShellRequest) -> Self {
        Self {
            request,
            activation_token: None,
        }
    }
}

/// Whether the byte the sender read back (`None`: nothing came) is the server's [`ACK`].
pub(crate) fn is_ack(reply: Option<u8>) -> bool {
    reply == Some(ACK)
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    v: u32,
    /// Added after the first release: a Cmdr that doesn't know it ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    activation_token: Option<String>,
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
pub(crate) fn encode(launch: &Launch) -> Vec<u8> {
    let envelope = Envelope {
        v: VERSION,
        activation_token: launch.activation_token.clone().and_then(usable_token),
        request: launch.request.clone(),
    };
    // A `ShellRequest` is strings and unit variants: serializing it can't fail.
    serde_json::to_vec(&envelope).expect("a ShellRequest always serializes")
}

/// The whole message the sender writes: the length header, then [`encode`]'s bytes.
pub(crate) fn frame(launch: &Launch) -> Vec<u8> {
    let body = encode(launch);
    let len = u32::try_from(body.len()).unwrap_or(u32::MAX);
    let mut framed = len.to_le_bytes().to_vec();
    framed.extend(body);
    framed
}

/// A token worth passing on: short, and plain visible ASCII, since it goes into C strings.
fn usable_token(token: String) -> Option<String> {
    let plain = token.bytes().all(|byte| byte.is_ascii_graphic());
    (plain && !token.is_empty() && token.len() <= MAX_TOKEN_BYTES).then_some(token)
}

/// How many body bytes follow a length header, or why the server won't read them.
pub(crate) fn body_len(header: [u8; 4]) -> Result<usize, WireRefusal> {
    let len = usize::try_from(u32::from_le_bytes(header)).map_err(|_| WireRefusal::TooLarge)?;
    if len > MAX_MESSAGE_BYTES {
        return Err(WireRefusal::TooLarge);
    }
    Ok(len)
}

/// The launch in `bytes`, or why it was dropped.
pub(crate) fn decode(bytes: &[u8]) -> Result<Launch, WireRefusal> {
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
    Ok(Launch {
        request: envelope.request,
        activation_token: envelope.activation_token.and_then(usable_token),
    })
}

#[cfg(test)]
mod tests {
    use super::super::request::JumpTask;
    use super::*;

    #[test]
    fn every_request_round_trips() {
        for request in [
            ShellRequest::Raise,
            ShellRequest::Background,
            ShellRequest::Task {
                task: JumpTask::LatestDownload,
            },
            ShellRequest::Link {
                link: "cmdr://settings/\"a\\ü/a.b".to_string(),
            },
            ShellRequest::Open {
                paths: vec![r"C:\Users\test_user_1\Ünïcode \ x".to_string(), r"C:\".to_string()],
            },
        ] {
            let launch = Launch::from(request);
            assert_eq!(decode(&encode(&launch)), Ok(launch));
        }
    }

    #[test]
    fn a_token_travels_and_an_unusable_one_is_dropped() {
        let with = |token: &str| Launch {
            request: ShellRequest::Raise,
            activation_token: Some(token.to_string()),
        };
        let real = with("gnome-shell/Files/4242-0-testnas_TIME123456");
        assert_eq!(decode(&encode(&real)), Ok(real));
        let long = "t".repeat(MAX_TOKEN_BYTES + 1);
        for unusable in ["", "a b", "a\0b", "é", long.as_str()] {
            assert_eq!(decode(&encode(&with(unusable))), Ok(ShellRequest::Raise.into()));
            let sent = serde_json::json!({ "v": 1, "kind": "raise", "activationToken": unusable });
            assert_eq!(decode(sent.to_string().as_bytes()), Ok(ShellRequest::Raise.into()));
        }
    }

    /// What lets a launch carry something new to a Cmdr that's a version behind.
    #[test]
    fn a_field_this_build_doesnt_know_is_ignored() {
        assert_eq!(
            decode(br#"{"v":1,"someday":true,"kind":"raise"}"#),
            Ok(ShellRequest::Raise.into())
        );
    }

    #[test]
    fn only_the_ack_byte_lets_the_sender_go() {
        assert!(is_ack(Some(ACK)));
        assert!(!is_ack(Some(0)));
        assert!(!is_ack(None));
    }

    #[test]
    fn a_frame_carries_its_body_length() {
        let launch = Launch::from(ShellRequest::Raise);
        let framed = frame(&launch);
        let header: [u8; 4] = framed[..4].try_into().expect("four bytes");
        assert_eq!(body_len(header), Ok(framed.len() - 4));
        assert_eq!(decode(&framed[4..]), Ok(launch));
        let too_long = u32::try_from(MAX_MESSAGE_BYTES + 1).expect("fits").to_le_bytes();
        assert_eq!(body_len(too_long), Err(WireRefusal::TooLarge));
    }

    #[test]
    fn the_wire_shape_is_stable() {
        let task = ShellRequest::Task {
            task: JumpTask::Settings,
        };
        let link = ShellRequest::Link {
            link: "cmdr://settings".to_string(),
        };
        for (request, json) in [
            (task, r#"{"v":1,"kind":"task","task":"settings"}"#),
            (link, r#"{"v":1,"kind":"link","link":"cmdr://settings"}"#),
        ] {
            assert_eq!(String::from_utf8(encode(&request.into())).expect("utf-8"), json);
        }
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
            decode(&encode(&ShellRequest::Open { paths }.into())),
            Err(WireRefusal::TooManyPaths)
        );
        assert_eq!(decode(&vec![b' '; MAX_MESSAGE_BYTES + 1]), Err(WireRefusal::TooLarge));
    }
}
