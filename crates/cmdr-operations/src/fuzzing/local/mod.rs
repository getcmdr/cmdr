//! The generated sequences on the REAL disk (#881): the same kind of random
//! programs as `../program.rs`, judged by the same step oracle, but driven
//! through the local engines (`transfer/copy/`, `transfer/move_op/`) and
//! undone through the operation log, in a scratch folder of their own.
//!
//! ❗ These programs delete and overwrite real files. What keeps every path
//! inside the scratch folder is `fence.rs`. How it fits together: `DETAILS.md`.

mod fence;
mod fenced_volume;
mod program;
mod run;
mod world;

mod hunt_tests;
mod judge_tests;
mod seeds_tests;
