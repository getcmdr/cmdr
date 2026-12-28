//! The structural shrinker: a failing [`Program`] made as small as it stays
//! failing the same way. It works on the decoded program, never on bytes (a
//! deleted byte re-frames every later step), and judges a candidate by the
//! clause its failure names (`DETAILS.md` § "Shrinking").

use super::personality::Pair;
use super::program::{InterruptKind, Layout, Program, ZipOn, every_k};
use crate::transfer::volume::messages;

/// A program that still fails, and the message it fails with.
#[derive(Debug)]
pub(crate) struct Shrunk<P = Program> {
    pub(crate) program: P,
    pub(crate) message: String,
}

/// What a failure is matched by: the oracle clause it names (its message's
/// fixed start), else the whole message. Paths and bytes in a clause's
/// message change as the tree shrinks; the clause doesn't.
pub(crate) fn failure_key(message: &str) -> &str {
    messages::ALL
        .iter()
        .copied()
        // allowed-error-string-match: a panic carries only its text, and these are the oracle's own fixed messages (`messages`), which the shrinker matches a finding by
        .find(|clause| message.starts_with(clause))
        .unwrap_or(message)
}

/// Shrinks `program`, which `fails` answers with its failure's message (or
/// `None` when it passes): drops steps, lowers each interrupt's `k`, clears
/// interrupts, source picks, and personality bits, and reduces the world,
/// keeping each change whose failure has the original's [`failure_key`],
/// until a whole pass keeps none. `None` when the original passes.
pub(crate) fn shrink(program: &Program, fails: &dyn Fn(&Program) -> Option<String>) -> Option<Shrunk> {
    shrink_through(program, &candidates, fails)
}

/// [`shrink`] over any kind of program: `candidates` lists every
/// one-change-smaller one, the biggest cuts first.
pub(crate) fn shrink_through<P: Clone>(
    program: &P,
    candidates: &dyn Fn(&P) -> Vec<P>,
    fails: &dyn Fn(&P) -> Option<String>,
) -> Option<Shrunk<P>> {
    let message = fails(program)?;
    let key = failure_key(&message).to_owned();
    let mut best = Shrunk {
        program: program.clone(),
        message,
    };
    loop {
        let mut kept = false;
        for candidate in candidates(&best.program) {
            if let Some(message) = fails(&candidate)
                && failure_key(&message) == key
            {
                best = Shrunk {
                    program: candidate,
                    message,
                };
                kept = true;
                // The candidates were read off the old program.
                break;
            }
        }
        if !kept {
            return Some(best);
        }
    }
}

/// The candidates one program gives: each the whole with one change, in the
/// order they were cut.
pub(crate) struct Cuts<'a, P> {
    whole: &'a P,
    pub(crate) out: Vec<P>,
}

impl<'a, P: Clone + PartialEq> Cuts<'a, P> {
    pub(crate) fn of(whole: &'a P) -> Self {
        Self { whole, out: Vec::new() }
    }

    /// Adds the program `change` makes, unless it changes nothing.
    pub(crate) fn cut(&mut self, change: impl FnOnce(&mut P)) {
        let mut candidate = self.whole.clone();
        change(&mut candidate);
        if candidate != *self.whole {
            self.out.push(candidate);
        }
    }
}

/// Every one-change-smaller program, the biggest cuts first.
fn candidates(program: &Program) -> Vec<Program> {
    let mut cuts = Cuts::of(program);
    let mut with = |change: &dyn Fn(&mut Program)| cuts.cut(change);
    for at in (0..program.steps.len()).rev() {
        with(&|p| {
            p.steps.remove(at);
        });
    }
    for at in 0..program.steps.len() {
        let interrupt = program.steps[at].interrupt;
        if interrupt.kind != InterruptKind::None {
            for k in every_k().into_iter().filter(|&k| k < interrupt.k) {
                with(&|p| p.steps[at].interrupt.k = k);
            }
            with(&|p| {
                p.steps[at].interrupt.kind = InterruptKind::None;
                p.steps[at].interrupt.k = 0;
            });
        }
        for bit in 0..8 {
            if program.steps[at].sources & (1 << bit) != 0 {
                with(&|p| p.steps[at].sources &= !(1 << bit));
            }
        }
    }
    let (a, b, same) = program.world.pair.encode();
    for bit in 0..16 {
        if a & (1 << bit) != 0 {
            with(&|p| p.world.pair = Pair::normalize(a & !(1 << bit), b, same));
        }
        if b & (1 << bit) != 0 {
            with(&|p| p.world.pair = Pair::normalize(a, b & !(1 << bit), same));
        }
    }
    with(&|p| p.world.zip = ZipOn::Neither);
    with(&|p| p.world.layout = Layout::Flat);
    if program.world.files > 1 {
        with(&|p| p.world.files -= 1);
    }
    with(&|p| p.world.carries_on = false);
    with(&|p| p.world.seed = 0);
    cuts.out
}

#[cfg(test)]
#[path = "shrink_tests.rs"]
mod tests;
