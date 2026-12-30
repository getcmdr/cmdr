//! Linux: the clipboard's plain text through `arboard` (`arboard_text.rs`); no file reader or
//! writer yet (`text/uri-list` is the one to add). Files on a server or a phone go through GTK's
//! own clipboard, which takes any MIME type, where `arboard` takes only the ones it knows.
//!
//! ❗ On X11 and Wayland the app that copied keeps the data and answers each paste, so an entry is
//! gone once Cmdr quits, unless the desktop runs a clipboard manager that kept it.

use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::Duration;

use gtk::{Clipboard, TargetEntry, TargetFlags};
use tauri::AppHandle;

use super::super::remote::{CarriedFiles, EntryMark};
use super::super::{ClipboardFilesError, ClipboardIntent, RestIsOn};

pub(crate) use super::arboard_text::{read_text, write_text};
pub(crate) use super::unsupported::{app_text, drop_cut_mark, end_cut, paste_as_file, read_file_urls};

/// The entry's MIME type (`clipboard::remote`). Every Cmdr build shares it.
const REMOTE_ENTRY_TYPE: &str = "application/x-cmdr-remote-files";
/// The types a text field asks for, on X11 and on Wayland.
const TEXT_TYPES: [&str; 4] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING"];
/// Which of the two a paste asked for.
const ENTRY_INFO: u32 = 0;
const TEXT_INFO: u32 = 1;
/// How long the app that owns the clipboard gets to hand its data over.
const ANSWER_BUDGET: Duration = Duration::from_secs(5);

fn unexpected(detail: impl std::fmt::Display) -> ClipboardFilesError {
    ClipboardFilesError::Unexpected {
        detail: detail.to_string(),
    }
}

/// Runs `work` on GTK's main thread and waits for what it sends, bounded: the data can be another
/// app's to answer.
fn on_main<T: Send + 'static>(
    app: &AppHandle,
    work: impl FnOnce(Sender<T>) + Send + 'static,
) -> Result<T, ClipboardFilesError> {
    let (tx, rx) = std::sync::mpsc::channel();
    app.run_on_main_thread(move || work(tx)).map_err(unexpected)?;
    rx.recv_timeout(ANSWER_BUDGET).map_err(|_| ClipboardFilesError::Busy)
}

fn clipboard() -> Clipboard {
    Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD)
}

/// Offers the entry and the names, and answers each paste from the closure until something else is
/// copied. Whether GTK took the clipboard.
fn offer(clipboard: &Clipboard, files: CarriedFiles) -> bool {
    let mut targets = vec![TargetEntry::new(REMOTE_ENTRY_TYPE, TargetFlags::empty(), ENTRY_INFO)];
    targets.extend(TEXT_TYPES.map(|mime| TargetEntry::new(mime, TargetFlags::empty(), TEXT_INFO)));
    let (entry, text) = (files.entry, files.names.join("\n"));
    clipboard.set_with_data(&targets, move |_, selection, info| {
        if info == ENTRY_INFO {
            selection.set(&selection.target(), 8, &entry);
        } else {
            selection.set_text(&text);
        }
    })
}

/// Hands `then` the entry on the clipboard, or `None` when it holds something else.
fn request(clipboard: &Clipboard, then: impl FnOnce(&Clipboard, Option<Vec<u8>>) + 'static) {
    clipboard.request_contents(
        &gtk::gdk::Atom::intern(REMOTE_ENTRY_TYPE),
        move |clipboard, selection| {
            // A type nobody offers answers with a length of -1.
            let entry = (selection.length() >= 0).then(|| selection.data());
            then(clipboard, entry);
        },
    );
}

/// Offers `left` in place of the entry `mark` names if the clipboard still holds it, or empties it
/// for `None`. Empty text, since GTK's `clear` ends only an offer of its own process, and the entry
/// can be another Cmdr's.
fn end_if_held(clipboard: &Clipboard, mark: EntryMark, left: Option<CarriedFiles>, rest_is_on: RestIsOn) {
    request(clipboard, move |clipboard, held| {
        if held.map(|bytes| EntryMark::of(&bytes)) != Some(mark) {
            return;
        }
        match left {
            Some(files) => {
                if offer(clipboard, files) {
                    rest_is_on();
                } else {
                    log::warn!(target: "clipboard", "GTK didn't take the rest of a cut");
                }
            }
            None => clipboard.set_text(""),
        }
    });
}

/// Empties the clipboard if it holds an entry, whoever wrote it, then calls `then`.
fn drop_entry(clipboard: &Clipboard, then: impl FnOnce() + 'static) {
    request(clipboard, move |clipboard, held| {
        if held.is_some() {
            clipboard.set_text("");
        }
        then();
    });
}

/// Local files don't go on the clipboard yet. ❗ But a copy or cut of them ends an entry that's still
/// there: the next paste would transfer those files in place of the ones the person just took.
pub(crate) fn write_file_urls(
    app: AppHandle,
    _paths: Vec<PathBuf>,
    _intent: ClipboardIntent,
) -> Result<(), ClipboardFilesError> {
    on_main(&app, move |tx| {
        drop_entry(&clipboard(), move || {
            let _ = tx.send(());
        });
    })?;
    Err(ClipboardFilesError::NotSupported)
}

/// Takes the clipboard for the entry and the names, on GTK's main thread.
pub(crate) fn write_remote_entry(app: AppHandle, files: CarriedFiles) -> Result<(), ClipboardFilesError> {
    let taken = on_main(&app, move |tx| {
        let _ = tx.send(offer(&clipboard(), files));
    })?;
    if taken {
        Ok(())
    } else {
        Err(unexpected("GTK didn't take the clipboard"))
    }
}

/// Asks the clipboard's owner for the entry, on GTK's main thread.
pub(crate) fn read_remote_entry(app: AppHandle) -> Result<Option<Vec<u8>>, ClipboardFilesError> {
    on_main(&app, move |tx| {
        request(&clipboard(), move |_, entry| {
            let _ = tx.send(entry);
        });
    })
}

/// On GTK's main thread, where it asks the clipboard's owner first.
pub(crate) fn end_remote_cut(app: AppHandle, mark: EntryMark, left: Option<CarriedFiles>, rest_is_on: RestIsOn) {
    if let Err(error) = app.run_on_main_thread(move || end_if_held(&clipboard(), mark, left, rest_is_on)) {
        log::warn!(target: "clipboard", "Couldn't end the cut on the clipboard: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs GTK's loop until `ask`'s answer lands.
    fn answer<T: 'static>(ask: impl FnOnce(Sender<T>)) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        ask(tx);
        loop {
            if let Ok(answer) = rx.try_recv() {
                return answer;
            }
            gtk::main_iteration();
        }
    }

    fn entry_on(clipboard: &Clipboard) -> Option<Vec<u8>> {
        answer(|tx| {
            request(clipboard, move |_, entry| {
                let _ = tx.send(entry);
            })
        })
    }

    fn text_on(clipboard: &Clipboard) -> Option<String> {
        answer(|tx| {
            clipboard.request_text(move |_, text| {
                let _ = tx.send(text.map(str::to_string));
            })
        })
    }

    /// GTK's real clipboard, end to end. It clobbers the clipboard and needs a display, so it runs
    /// where `CI` is set and there is one: `CI=1 xvfb-run cargo nextest run -p cmdr gtk_clipboard`.
    #[test]
    fn an_entry_round_trips_through_the_gtk_clipboard() {
        if std::env::var_os("CI").is_none() || gtk::init().is_err() {
            return;
        }
        let clipboard = clipboard();
        let files = CarriedFiles {
            entry: br#"{"version":1}"#.to_vec(),
            names: vec!["a.jpg".into(), "b 🦀.jpg".into()],
        };
        assert!(offer(&clipboard, files.clone()));
        assert_eq!(entry_on(&clipboard), Some(files.entry.clone()));
        assert_eq!(text_on(&clipboard).as_deref(), Some("a.jpg\nb 🦀.jpg"));

        let rest = CarriedFiles {
            entry: br#"{"version":2}"#.to_vec(),
            names: vec!["b 🦀.jpg".into()],
        };
        end_if_held(
            &clipboard,
            EntryMark::of(b"another"),
            Some(rest.clone()),
            Box::new(|| {}),
        );
        assert_eq!(
            entry_on(&clipboard),
            Some(files.entry.clone()),
            "another entry's end leaves it"
        );
        end_if_held(
            &clipboard,
            EntryMark::of(&files.entry),
            Some(rest.clone()),
            Box::new(|| {}),
        );
        assert_eq!(entry_on(&clipboard), Some(rest.entry.clone()), "the rest of the cut");
        assert_eq!(text_on(&clipboard).as_deref(), Some("b 🦀.jpg"));
        end_if_held(&clipboard, EntryMark::of(&rest.entry), None, Box::new(|| {}));
        assert_eq!(entry_on(&clipboard), None);

        assert!(offer(&clipboard, files.clone()));
        clipboard.set_text("a link");
        assert_eq!(entry_on(&clipboard), None, "plain text replaces it");

        let copy_local_files = || {
            answer(|tx| {
                drop_entry(&clipboard, move || {
                    let _ = tx.send(());
                })
            })
        };
        copy_local_files();
        assert_eq!(text_on(&clipboard).as_deref(), Some("a link"), "text isn't an entry");
        assert!(offer(&clipboard, files));
        copy_local_files();
        assert_eq!(
            entry_on(&clipboard),
            None,
            "a copy of local files ends an earlier entry"
        );
    }
}
