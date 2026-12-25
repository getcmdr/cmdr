//! The last try of everything something else still held after its tries on the spot
//! (`DETAILS.md` § "An item something else holds").

use super::super::store::ROLLBACK_PAGE;
use super::super::types::{OpKind, OperationId, SkipReason};
use super::ItemResult;
use super::bookkeeping::RunAcc;
use super::in_use::HeldBack;
use super::inverse::reverse_item;
use super::last_try::LastTry;
use super::rotation::Hands;
use super::runner::{ProgressStand, credits_progress};

/// Tries each of `held_back` once more, after one wait, and books it. Answers whether it got
/// through them all: after a stop, or when the run `stopped` before, nothing is tried any more,
/// but each was found in use, so each is recorded as that.
#[must_use]
pub(super) async fn run(
    kind: OpKind,
    held_back: HeldBack,
    stopped: bool,
    inverse_op_id: &OperationId,
    hands: Hands<'_, '_, '_>,
    stand: &mut ProgressStand,
    acc: &mut RunAcc,
) -> bool {
    let Some(first) = held_back.first_name() else {
        return true;
    };
    let runner = hands.runner;
    let mut trying = !stopped && hands.waits.settle(first, &|| runner.should_stop()).await;
    // Whatever the earlier tries saw of the links on the way, they saw before that wait.
    hands.originals.links.forget();
    for (tried, (mut unit, mut last_try, held_for)) in held_back.into_units().into_iter().enumerate() {
        if tried > 0 && tried % ROLLBACK_PAGE as usize == 0 {
            acc.flush(hands.writer, inverse_op_id, hands.original_op_id);
        }
        // What a try saw before that wait is no longer on the spot.
        unit.came_home = last_try.came_home.take().or(unit.came_home);
        // These few go one by one.
        last_try.may_wait = false;
        let held = |last_try: &LastTry| {
            ItemResult::Skipped(match last_try.came_home {
                Some(_) => SkipReason::MovedCopyInUse,
                None => held_for,
            })
        };
        let mut result = held(&last_try);
        if trying {
            runner.wait_while_paused().await;
            trying = !runner.should_stop();
        }
        if trying {
            let credits = credits_progress(kind, &unit);
            if credits {
                stand.announce(runner, Some(&unit));
            }
            result = reverse_item(hands.volumes, runner, kind, &unit, hands.originals, &mut last_try).await;
            if matches!(result, ItemResult::Skipped(_)) && runner.should_stop() {
                // The stop answered, not the item.
                trying = false;
                result = held(&last_try);
            } else if credits {
                stand.credit(&unit);
            }
        }
        unit.came_home = last_try.came_home.or(unit.came_home);
        acc.record(&unit, result);
    }
    acc.flush(hands.writer, inverse_op_id, hands.original_op_id);
    trying
}
