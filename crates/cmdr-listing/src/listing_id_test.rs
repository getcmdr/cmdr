//! What a [`ListingId`] refuses to be.

use super::listing_id::ListingId;

/// Fails to COMPILE when `$ty` implements `$bound`: with the bound met, two impls of
/// `Ambiguous` apply and the `_` can't be inferred.
macro_rules! assert_not_impl {
    ($ty:ty: $($bound:tt)+) => {
        const _: fn() = || {
            trait Ambiguous<A> {
                fn answer() {}
            }
            impl<T: ?Sized> Ambiguous<()> for T {}
            #[allow(dead_code, reason = "only names the second impl")]
            struct Met;
            impl<T: ?Sized + $($bound)+> Ambiguous<Met> for T {}
            let _ = <$ty as Ambiguous<_>>::answer;
        };
    };
}

// The doors that must stay shut. Each would let other text pass as a listing's id, or an id
// pass as any text, without a name a reviewer can search for.
assert_not_impl!(ListingId: From<String>);
assert_not_impl!(ListingId: From<&'static str>);
assert_not_impl!(ListingId: From<cmdr_fs::volume::VolumeId>);
assert_not_impl!(ListingId: std::str::FromStr);
assert_not_impl!(ListingId: Default);
assert_not_impl!(ListingId: serde::de::DeserializeOwned);
assert_not_impl!(ListingId: std::ops::Deref);
assert_not_impl!(ListingId: AsRef<str>);
assert_not_impl!(ListingId: std::borrow::Borrow<str>);
assert_not_impl!(ListingId: PartialEq<str>);
assert_not_impl!(String: From<ListingId>);

/// The id the frontend sent is the id its events carry back.
#[test]
fn an_id_comes_back_as_the_text_it_was_adopted_from() {
    let id = ListingId::from_wire("6f1c-pane");
    assert_eq!(id.as_str(), "6f1c-pane");
    assert_eq!(id.to_string(), "6f1c-pane");
}
