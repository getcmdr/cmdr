use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

use super::{Builder, Runtime, run_on};

fn runtime() -> Runtime {
    Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("a runtime builds")
}

/// A socket belongs to the runtime that dialed it, so one dialed through
/// `run_on` outlives the runtime that asked for it.
#[test]
fn a_socket_dialed_through_it_outlives_the_runtime_that_asked() {
    let host = runtime();
    let listener = host.block_on(TcpListener::bind("127.0.0.1:0")).expect("binds");
    let address = listener.local_addr().expect("bound");
    host.spawn(async move {
        let (mut peer, _) = listener.accept().await.expect("accepts");
        let mut byte = [0u8; 1];
        peer.read_exact(&mut byte).await.expect("reads");
        peer.write_all(&byte).await.expect("answers");
    });

    let turn = runtime();
    let mut socket = turn
        .block_on(run_on(host.handle().clone(), TcpStream::connect(address)))
        .expect("connects");
    drop(turn);

    let answered = runtime().block_on(async {
        socket.write_all(b"x").await.expect("sends");
        let mut byte = [0u8; 1];
        tokio::time::timeout(Duration::from_secs(10), socket.read_exact(&mut byte))
            .await
            .expect("answers in time")
            .expect("reads");
        byte
    });
    assert_eq!(&answered, b"x");
}

/// What a protocol crate spawns by itself inside the dial lands on the host's
/// runtime too.
#[test]
fn a_task_spawned_inside_it_outlives_the_runtime_that_asked() {
    let host = runtime();
    let turn = runtime();
    let (ask, asked) = oneshot::channel::<()>();
    let (answer, answered) = oneshot::channel::<()>();
    turn.block_on(run_on(host.handle().clone(), async move {
        tokio::spawn(async move {
            let _ = asked.await;
            let _ = answer.send(());
        });
    }));
    drop(turn);

    ask.send(()).expect("the task still runs");
    host.block_on(answered).expect("and answers");
}
