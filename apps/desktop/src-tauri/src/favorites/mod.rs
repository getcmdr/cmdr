//! User-editable favorites.
//!
//! Owns the ordered `favorites.json` store that backs the frontend's favorites menu (⌃D), and what
//! a favorite row tells the frontend about where it points. Discovery (each `crates/cmdr-volumes/src/discovery/platform/`
//! arm's `get_favorites`) maps each stored entry to a `LocationInfo` with
//! `category: Favorite` (`crates/cmdr-volumes/src/discovery/favorite_probe.rs`), and the listing's reach pass (`reach.rs`) decides whether a
//! pick can get there. Mutations go through the IPC commands in `commands/favorites.rs`, and an add
//! through `favorite_gate.rs`; both re-emit `volumes-changed` so both panes' menus update live.
//!
//! See `favorites/CLAUDE.md` for the seed-once contract and the read side's rules.

pub(crate) mod letters;
mod model;
mod platform;
pub(crate) mod reach;
pub mod store;

/// What a favorite's picker row id starts with: the row of favorite `x` is `fav-x`.
pub(crate) const FAVORITE_ROW_PREFIX: &str = "fav-";
