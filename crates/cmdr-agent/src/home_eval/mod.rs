//! The cleanup eval: whole Ask Cmdr turns and wakes over a synthetic messy home, and a plain-code score of what they
//! staged. Compiled for tests alone (`DETAILS.md` § The cleanup eval).
//!
//! - `tree`: the one description of a home (every file, its bytes, its age, and what a good cleanup does with it), and
//!   the tree read from it.
//! - `homes`: the homes themselves.
//! - `ground`: a home laid out for the tools: a fake index and search, an in-memory volume, a `main.db`, a notes
//!   folder.
//! - `dispatcher`: the fixture `ToolDispatcher`, which runs the shipped tools over a ground.
//! - `run`: one whole turn, asked for or woken, and the record it leaves.
//! - `score`: what the record got right and wrong, in plain code.
//! - `script`: a cleanup done right, for the fake model.

pub mod dispatcher;
pub mod ground;
pub mod homes;
pub mod run;
pub mod score;
pub mod script;
pub mod tree;

#[cfg(test)]
mod tests;
