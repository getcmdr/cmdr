//! What dispatching a command costs the thread it arrives on, which is the main thread: 1 MB on
//! Windows, where macOS and Linux give 8 MB and hide a deep one.
//!
//! An async command's body runs on a worker, but its whole future is built on the main thread
//! first, and moved by value through every frame between Tauri's wrapper and tokio's task cell
//! (about eight, each with a copy of its own in an unoptimized build). So a dispatch costs a multiple
//! of the future's size, and that size is what's held here. `commands/DETAILS.md` § "What a
//! dispatch costs the main thread".

use std::future::Future;
use std::sync::mpsc;

use cmdr_operation_log::types::Initiator;

/// The largest future a command may hand the dispatch, in bytes, in this unoptimized build.
///
/// ❌ Don't raise it for one command: box what makes its future big, usually by handing the work to a
/// `cmdr_fs::deadline` helper, which boxes it (`crates/cmdr-fs/src/deadline/DETAILS.md` § "The work
/// is boxed").
const COMMAND_FUTURE_MAX: usize = 8 * 1024;

/// Windows' main thread, which macOS and Linux exceed eight times over.
const WINDOWS_MAIN_STACK: usize = 1024 * 1024;

/// What a dispatch gets here: far under [`WINDOWS_MAIN_STACK`], since WebView2, the window
/// procedures, and Tauri's own message handling are already on that stack when a command arrives.
const DISPATCH_STACK: usize = 128 * 1024;

/// How many bytes a command's call returns: its future when it's async, its answer when it's sync.
/// The argument bound is Tauri's own, so a command generic over its runtime reads as the app's.
trait Command<Args> {
    fn returned_bytes(&self) -> usize;
}

macro_rules! command_of_arity {
    ($($arg:ident)*) => {
        impl<F, Returned, $($arg),*> Command<($($arg,)*)> for F
        where
            F: Fn($($arg),*) -> Returned,
            $($arg: tauri::ipc::CommandArg<'static, tauri::Wry>),*
        {
            fn returned_bytes(&self) -> usize {
                size_of::<Returned>()
            }
        }
    };
}
command_of_arity!();
command_of_arity!(A);
command_of_arity!(A B);
command_of_arity!(A B C);
command_of_arity!(A B C D);
command_of_arity!(A B C D E);
command_of_arity!(A B C D E G);
command_of_arity!(A B C D E G H);
command_of_arity!(A B C D E G H I);
command_of_arity!(A B C D E G H I J);
command_of_arity!(A B C D E G H I J K);
command_of_arity!(A B C D E G H I J K L);
command_of_arity!(A B C D E G H I J K L M);
command_of_arity!(A B C D E G H I J K L M N);

fn returned_bytes<Args>(command: impl Command<Args>) -> usize {
    command.returned_bytes()
}

/// Expands the manifest into every command this build answers, with what its call returns.
macro_rules! define_returned_bytes {
    ($(
        cfg($cfg:meta) {
            typed $(unless cfg($held_back:meta))?: [$($($typed:ident)::+,)*]
            dispatch_only: [$($($dispatch_only:ident)::+,)*]
            $(stand_ins: [$($stand_in:ident),*])?
        }
    )*) => {
        fn every_command() -> Vec<(&'static str, usize)> {
            let mut all = vec![];
            $(
                #[cfg($cfg)]
                {
                    $(all.push((stringify!($($typed)::+), returned_bytes($($typed)::+)));)*
                    $(all.push((stringify!($($dispatch_only)::+), returned_bytes($($dispatch_only)::+)));)*
                }
            )*
            all
        }
    };
}
ipc_command_manifest!(define_returned_bytes);

#[test]
fn every_commands_future_is_small_enough_to_dispatch() {
    let commands = every_command();
    assert!(!commands.is_empty(), "the manifest expanded to no command");
    let mut too_big: Vec<_> = commands
        .into_iter()
        .filter(|(_, bytes)| *bytes > COMMAND_FUTURE_MAX)
        .collect();
    too_big.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
    assert!(
        too_big.is_empty(),
        "these commands return a future over the {COMMAND_FUTURE_MAX}-byte cap (name, bytes): {too_big:#?}\n\
         What to do: in each command, box the big call it awaits, so `work(a, b).await` becomes \
         `Box::pin(work(a, b)).await`. Don't raise the cap: a dispatch copies the whole future about eight times \
         on the main thread's stack, which is 1 MB on Windows. More: \
         `apps/desktop/src-tauri/src/commands/DETAILS.md` § \"What a dispatch costs the main thread\"."
    );
}

/// Runs `work` on a thread with `stack` bytes. An overflow aborts the whole test process.
fn on_a_stack_of<T: Send + 'static>(stack: usize, work: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(stack)
        .spawn(work)
        .expect("the thread starts")
        .join()
        .expect("the work ends without a panic")
}

/// What a release build's `InvokeResolver::respond_async_serialized` does with a command: the
/// wrapper's future inside the responder's, spawned by value. (A build with debug assertions boxes
/// it first, so it would show less.)
fn dispatch<T: Send + 'static>(command: impl Future<Output = T> + Send + 'static) -> mpsc::Receiver<T> {
    let (answer, answered) = mpsc::channel();
    tauri::async_runtime::spawn(async move {
        let _ = answer.send(command.await);
    });
    answered
}

/// `rename_file` itself, its arguments included. The app handle never comes (a test has no
/// `AppHandle<Wry>`), so this is the dispatch alone, which is all the main thread runs.
#[test]
fn dispatching_a_rename_fits_a_small_stack() {
    let _answered = on_a_stack_of(DISPATCH_STACK, || {
        dispatch(async {
            let app = std::future::pending::<tauri::AppHandle>().await;
            let result = crate::commands::rename::rename_file(
                app,
                "/docs/old.txt".to_string(),
                "new.txt".to_string(),
                false,
                None,
                Initiator::User,
            );
            result.await
        })
    });
}

/// The whole rename, dispatch and work, on one thread the size of Windows' main one.
#[test]
fn a_whole_rename_fits_windows_main_stack() {
    let dir = crate::test_support::TestDir::on_system_drive("rename_small_stack");
    crate::test_support::ensure_system_drive_root_volume();
    std::fs::write(dir.join("old.txt"), "content").expect("the fixture is written");
    let from = crate::test_support::native_app_path(dir.join("old.txt"))
        .wire()
        .into_owned();

    let reply = on_a_stack_of(WINDOWS_MAIN_STACK, move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("the runtime starts")
            .block_on(crate::commands::rename::rename_file_replying(
                from,
                "new.txt".to_string(),
                false,
                None,
                Initiator::User,
                |_| {},
            ))
    });

    assert_eq!(reply.expect("the rename lands"), cmdr_operations::MutationReply::Done);
    assert!(dir.join("new.txt").exists());
    assert!(!dir.join("old.txt").exists());
}
