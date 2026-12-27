//! The assistant's cells that need the running app: its write engine with every hook, its volume registry, its saved
//! servers, its log file, its consent for cloud AI. The assistant is `cmdr-agent`; each cell sits here under its
//! module's name there, and reaches what a build doesn't through `cmdr_agent::testing`. A cell that needs none of this
//! belongs beside its code.

mod compact_tests;
mod home_eval_test;
mod store_tests;
mod wake_tap_tests;

mod chat {
    mod capability_tests;
    mod class_smoke_tests;
    mod consent_tests;
}
mod suggestion_answers {
    mod bridge_tests;
    mod server_tests;
}
