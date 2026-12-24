# Listing host

The app's one listing engine: `listings()` hands it out, and `directory_changed` is where every directory change enters.
`../host_wiring/listing/` builds it at the top of `setup()` and answers the engine's questions.

## Must-knows

- **Every directory change enters through the composer, `directory_changed`**: index, then cloud badges, then panes.
  ❌ Never call `Listings::directory_changed` directly from app code: the index and the badges would miss the change.
- **This module names no other part of the app** but the log: what it needs is handed in at `install`. ❌ A `crate::`
  path to a subsystem here ties every caller to it (`module-pairs`).
- **A read before `install` is loud** (`log_error!`, a separate detached engine), so the slot stays free. Only the test
  binary builds its engine on first read (`test_listings`).
- **App-side tests share ONE engine**, so they keep unique ids (`TestListing` derives one); a cell that reads reports
  builds its own with `engine_reporting_to`.

## Module map

- `mod.rs`: `install`, `listings()`, the composer. `tests/`: the app-side cells.

The composer's order, a read before `install`, and the tests: `DETAILS.md`. Read it before any non-trivial work here:
editing, planning, reorganizing, or advising. The adapters, the wire payloads, and the observers:
`../host_wiring/CLAUDE.md`.
