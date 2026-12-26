//! What a consumer's tests take from here. Its schema helpers (`MIGRATIONS`, `run_migrations`) sit at the
//! crate root, behind the same feature.

use std::collections::HashSet;

/// Assert every token round-trips through `as_token`/`from_token` and the tokens are
/// distinct — the invariant that keeps the two directions from drifting.
pub fn assert_token_round_trip<T>(
    variants: &[T],
    token_of: impl Fn(&T) -> &'static str,
    parse: impl Fn(&str) -> Option<T>,
) where
    T: std::fmt::Debug + PartialEq,
{
    let mut seen = HashSet::new();
    for variant in variants {
        let token = token_of(variant);
        assert!(seen.insert(token), "duplicate token {token:?}");
        assert_eq!(
            parse(token).as_ref(),
            Some(variant),
            "token {token:?} must round-trip to its variant"
        );
    }
    assert!(parse("nope-not-a-token").is_none(), "an unknown token parses to None");
}
