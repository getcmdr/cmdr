//! Fitting a result to the caller's context: the one size estimate and the one list
//! fitter every tool shares, host-neutral. The app's tools and its chat budget measure with this estimate,
//! and `cmdr_tools::budget` holds the `MAX_TOOL_RESULT_TOKENS` the app wraps the fitter over.

use serde::Serialize;

/// Rough characters-per-token divisor for every size estimate in the agent: what drives
/// elision, the elision stub's hint, and each tool's self-cap. A heuristic, not a real
/// tokenizer, and deliberately the ONE divisor, so the estimates can't disagree with each
/// other.
pub const CHARS_PER_TOKEN_ESTIMATE: usize = 4;

/// Estimate a string's token size (chars / [`CHARS_PER_TOKEN_ESTIMATE`]).
pub fn estimate_tokens_str(text: &str) -> usize {
    text.len().div_ceil(CHARS_PER_TOKEN_ESTIMATE)
}

/// Estimate what one serializable row costs the model, so a tool can page itself against
/// its result budget. A row that fails to serialize (it won't: these are plain DTOs)
/// counts as free rather than aborting the shaping.
pub fn estimate_serialized_tokens<T: Serialize>(value: &T) -> usize {
    serde_json::to_string(value)
        .map(|json| estimate_tokens_str(&json))
        .unwrap_or(0)
}

/// A page of items cut to fit the tool-result ceiling, with the honest counts beside it.
/// Shape every capped result with `returned` / `total` / `truncated` (the way
/// `list_pane_files` does), so the model can say what it saw and ask for the rest.
#[derive(Debug)]
pub struct FittedItems<T> {
    /// The leading items that fit.
    pub items: Vec<T>,
    /// How many there were before the cut.
    pub total: usize,
    /// Whether the cut dropped any.
    pub truncated: bool,
}

/// Take as many leading `items` as fit `max_tokens`, measured with the one size estimate.
/// Always keeps at least one item, so a caller always learns something concrete about the
/// first row even when that row is enormous.
///
/// Why a ceiling at all: a tool result the model can't be shown is worse than a short one.
/// An `image_facts` call over 200 paths could serialize to ~100k tokens against a prompt
/// budget a fraction of that, which used to push the whole thing (and everything else in the
/// turn) out of context. A visible cut lets the model ask for the next batch instead.
pub fn fit_to_result_budget<T: Serialize>(items: Vec<T>, max_tokens: usize) -> FittedItems<T> {
    let total = items.len();
    let mut spent = 0usize;
    // Capacity for a plausible page, not for the whole input: the caller may hand us a
    // 20k-row listing we'll cut to a few dozen.
    let mut kept: Vec<T> = Vec::with_capacity(total.min(64));
    for item in items {
        let cost = estimate_serialized_tokens(&item);
        if !kept.is_empty() && spent + cost > max_tokens {
            break;
        }
        spent += cost;
        kept.push(item);
    }
    FittedItems {
        truncated: kept.len() < total,
        items: kept,
        total,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_that_fits_is_kept_and_says_so() {
        let fitted = fit_to_result_budget(vec!["a", "b", "c"], 1_000);
        assert_eq!(fitted.items, ["a", "b", "c"]);
        assert_eq!(fitted.total, 3);
        assert!(!fitted.truncated);
    }

    /// Each `"xxxxxxxxxx"` serializes to 12 characters, three tokens.
    #[test]
    fn the_cut_falls_where_the_budget_runs_out() {
        let fitted = fit_to_result_budget(vec!["x".repeat(10); 5], 7);
        assert_eq!(fitted.items.len(), 2);
        assert_eq!(fitted.total, 5);
        assert!(fitted.truncated);
    }

    #[test]
    fn the_first_item_is_kept_however_big() {
        let fitted = fit_to_result_budget(vec!["x".repeat(400), "y".to_string()], 1);
        assert_eq!(fitted.items.len(), 1);
        assert!(fitted.truncated);
    }

    #[test]
    fn an_empty_list_is_whole() {
        let fitted = fit_to_result_budget(Vec::<String>::new(), 10);
        assert_eq!(fitted.total, 0);
        assert!(!fitted.truncated);
    }

    #[test]
    fn the_estimate_rounds_up() {
        assert_eq!(estimate_tokens_str(""), 0);
        assert_eq!(estimate_tokens_str("abcde"), 2);
        assert_eq!(estimate_serialized_tokens(&"ab"), 1);
    }
}
