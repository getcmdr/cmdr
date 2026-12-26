//! The app's side of the file tools: the events they lead to, the files their lists live in, and the
//! one panel they show. The tools say what happened and take whom to tell; the windows are told here.
//! What they need of the running app at launch is `host_wiring/file_tools.rs`.

pub(crate) mod app_picker;
pub(crate) mod open_rules;
pub(crate) mod send_to;
pub(crate) mod state_files;
pub(crate) mod tags;
