use std::cell::RefCell;

use super::super::request::JumpTask;
use super::*;

fn link() -> ShellRequest {
    ShellRequest::Link {
        link: "cmdr://settings/a.b".to_string(),
    }
}

const SETTINGS: ShellRequest = ShellRequest::Task {
    task: JumpTask::Settings,
};

/// Hands `request` to a running Cmdr that answers each attempt with the next of `answers`. Gives
/// back what `hand_over` said, and what was sent.
fn hand_over_to(request: &ShellRequest, answers: &[Sent]) -> (bool, Vec<ShellRequest>) {
    let sent = RefCell::new(Vec::new());
    let taken = hand_over(request, |attempt| {
        sent.borrow_mut().push(attempt.clone());
        answers[sent.borrow().len() - 1]
    });
    (taken, sent.into_inner())
}

#[test]
fn a_running_cmdr_that_reads_the_request_gets_it_once() {
    assert_eq!(hand_over_to(&link(), &[Sent::Taken]), (true, vec![link()]));
}

/// A link to a Cmdr from before links: it opens Settings, as a link it can't place would.
#[test]
fn an_older_cmdr_that_refuses_a_link_opens_settings() {
    assert_eq!(
        hand_over_to(&link(), &[Sent::Refused, Sent::Taken]),
        (true, vec![link(), SETTINGS])
    );
}

/// One that's exiting refuses everything, so the launch becomes the next Cmdr, link and all.
#[test]
fn an_exiting_cmdr_leaves_the_link_to_the_next_one() {
    assert_eq!(
        hand_over_to(&link(), &[Sent::Refused, Sent::Refused]),
        (false, vec![link(), SETTINGS])
    );
}

#[test]
fn nothing_is_asked_twice_when_nobody_answers_or_nothing_is_nearer() {
    assert_eq!(hand_over_to(&link(), &[Sent::Unanswered]), (false, vec![link()]));
    for request in [ShellRequest::Raise, ShellRequest::Background, SETTINGS] {
        assert_eq!(hand_over_to(&request, &[Sent::Refused]), (false, vec![request.clone()]));
    }
}

/// The running Cmdr's end of one connection holding `bytes`: what it took, and what it wrote back.
async fn served(bytes: &[u8], still_answering: bool) -> (Option<Launch>, Vec<u8>) {
    let (mut launch_end, cmdr_end) = tokio::io::duplex(wire::MAX_MESSAGE_BYTES + 4);
    launch_end
        .write_all(bytes)
        .await
        .expect("the pipe holds a whole message");
    launch_end.shutdown().await.expect("the launch is done writing");
    let taken = take_launch(cmdr_end, || still_answering).await;
    let mut reply = Vec::new();
    launch_end.read_to_end(&mut reply).await.expect("the other end closed");
    (taken, reply)
}

#[tokio::test]
async fn a_launch_is_acked_and_taken() {
    let launch = Launch::from(link());
    assert_eq!(
        served(&wire::frame(&launch), true).await,
        (Some(launch), vec![wire::ACK])
    );
}

#[tokio::test]
async fn an_exiting_cmdr_takes_nothing_and_says_nothing() {
    assert_eq!(served(&wire::frame(&link().into()), false).await, (None, vec![]));
}

/// The one test that touches the process's own switch: the others pass theirs in.
#[test]
fn an_exiting_cmdr_stops_answering() {
    assert!(answering());
    stop_answering();
    assert!(!answering());
}

/// What an older Cmdr does with a newer launch's kind: no ack, so the launch can fall back.
#[tokio::test]
async fn a_kind_this_build_doesnt_know_is_dropped_unacked() {
    let body = br#"{"v":1,"kind":"someday"}"#;
    let mut message = u32::try_from(body.len()).expect("short").to_le_bytes().to_vec();
    message.extend_from_slice(body);
    assert_eq!(served(&message, true).await, (None, vec![]));
    assert_eq!(served(&[0xff; 4], true).await, (None, vec![]), "an absurd length");
    assert_eq!(served(&message[..9], true).await, (None, vec![]), "cut short");
}

/// A stand-in for a connection: takes any message, then answers with `reply` and closes.
struct Peer {
    reply: std::io::Cursor<Vec<u8>>,
}

impl Read for Peer {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        Read::read(&mut self.reply, buf)
    }
}

impl Write for Peer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn the_ack_alone_means_taken() {
    let answered = |reply: Vec<u8>| {
        let peer = Peer {
            reply: std::io::Cursor::new(reply),
        };
        exchange(peer, &link().into(), ACK_TIMEOUT)
    };
    assert_eq!(answered(vec![wire::ACK]), Sent::Taken);
    assert_eq!(answered(vec![0]), Sent::Refused);
    assert_eq!(answered(vec![]), Sent::Refused);
}
