//! Tests for a viewer window's way through its folder's files, on test listings.

use cmdr_fs::entry::FileEntry;
use cmdr_listing::ListingId;
use cmdr_listing::testing::{TestEngine, TestListing, TestListingGuard, publish_replacement};

use super::stepping::{ViewerCanStep, ViewerStepDirection, ViewerStepError, ViewerStepping};

const WINDOW: &str = "viewer-1";

fn entries(names: &[&str]) -> Vec<FileEntry> {
    names
        .iter()
        .map(|name| FileEntry::test_row(name, format!("/dir/{name}"), false, false))
        .collect()
}

/// A pane on `/dir`, listing `names`.
fn pane(engine: &TestEngine, tag: &str, names: &[&str]) -> TestListingGuard {
    TestListing::new()
        .volume("test")
        .path("/dir")
        .entries(entries(names))
        .insert(engine, tag)
}

/// A window opened from `pane` on `name`.
fn window_on(pane: &TestListingGuard, name: &str) -> ViewerStepping {
    let stepping = ViewerStepping::default();
    stepping.register(pane.engine(), WINDOW, pane.id().clone(), name.to_string(), None);
    stepping
}

/// Steps and answers the path the window shows next.
fn step(
    stepping: &ViewerStepping,
    engine: &TestEngine,
    direction: ViewerStepDirection,
) -> Result<String, ViewerStepError> {
    stepping.step(engine, WINDOW, direction).map(|(step, _)| step.path)
}

use ViewerStepDirection::{Next, Previous};

#[test]
fn each_step_starts_where_the_last_one_landed() {
    let engine = TestEngine::new();
    let pane = pane(&engine, "stepping-walk", &["a.txt", "b.txt", "c.txt"]);
    let stepping = window_on(&pane, "a.txt");

    assert_eq!(step(&stepping, &engine, Next).as_deref(), Ok("/dir/b.txt"));
    assert_eq!(step(&stepping, &engine, Next).as_deref(), Ok("/dir/c.txt"));
    assert_eq!(
        step(&stepping, &engine, Next),
        Err(ViewerStepError::AtEnd { among_selected: false })
    );
    // The refused step moved nothing.
    assert_eq!(step(&stepping, &engine, Previous).as_deref(), Ok("/dir/b.txt"));
}

#[test]
fn a_step_tells_the_pane_that_lists_the_file() {
    let engine = TestEngine::new();
    let pane = pane(&engine, "stepping-event", &["a.txt", "b.txt"]);
    let stepping = window_on(&pane, "a.txt");

    let (step, stepped) = stepping.step(&engine, WINDOW, Next).expect("b.txt is next");

    assert_eq!(stepped.listing_id, pane.id().as_str());
    assert_eq!(stepped.name, "b.txt");
    assert_eq!(
        step.can_step,
        ViewerCanStep {
            previous: true,
            next: false
        }
    );
}

#[test]
fn another_pane_on_the_folder_takes_over_when_the_first_one_leaves() {
    let engine = TestEngine::new();
    let origin = pane(&engine, "stepping-origin", &["a.txt", "b.txt", "c.txt"]);
    let other = pane(&engine, "stepping-other", &["a.txt", "b.txt", "c.txt"]);
    let stepping = window_on(&origin, "a.txt");
    engine.end(origin.id());

    let (step, stepped) = stepping.step(&engine, WINDOW, Next).expect("the other pane shows it");

    assert_eq!(step.path, "/dir/b.txt");
    assert_eq!(stepped.listing_id, other.id().as_str());
}

#[test]
fn a_folder_no_pane_shows_has_no_order_to_step_in() {
    let engine = TestEngine::new();
    let origin = pane(&engine, "stepping-gone", &["a.txt", "b.txt"]);
    let elsewhere = TestListing::new()
        .volume("test")
        .path("/elsewhere")
        .entries(entries(&["x.txt"]))
        .insert(&engine, "stepping-elsewhere");
    let stepping = window_on(&origin, "a.txt");
    engine.end(origin.id());

    assert_eq!(step(&stepping, &engine, Next), Err(ViewerStepError::FolderGone));
    assert_eq!(stepping.can_step(&engine, WINDOW), ViewerCanStep::default());

    // The pane comes back to the folder: the window goes on from where it was.
    let _back = pane(&engine, "stepping-back", &["a.txt", "b.txt"]);
    assert_eq!(step(&stepping, &engine, Next).as_deref(), Ok("/dir/b.txt"));
    drop(elsewhere);
}

#[test]
fn the_file_in_the_window_being_deleted_doesnt_end_the_trip() {
    let engine = TestEngine::new();
    let pane = pane(&engine, "stepping-deleted", &["a.txt", "b.txt", "c.txt"]);
    let stepping = window_on(&pane, "b.txt");
    publish_replacement(&engine, pane.id(), entries(&["a.txt", "c.txt"]), 0);

    assert_eq!(
        stepping.can_step(&engine, WINDOW),
        ViewerCanStep {
            previous: true,
            next: true
        }
    );
    assert_eq!(step(&stepping, &engine, Next).as_deref(), Ok("/dir/c.txt"));
}

#[test]
fn a_window_nobody_registered_or_that_closed_steps_nowhere() {
    let engine = TestEngine::new();
    let pane = pane(&engine, "stepping-forget", &["a.txt", "b.txt"]);
    let stepping = window_on(&pane, "a.txt");
    assert_eq!(
        stepping.step(&engine, "viewer-2", Next).map(|_| ()),
        Err(ViewerStepError::NotStepping)
    );

    stepping.forget(WINDOW);
    assert_eq!(step(&stepping, &engine, Next), Err(ViewerStepError::NotStepping));
    assert_eq!(stepping.can_step(&engine, WINDOW), ViewerCanStep::default());
}

#[test]
fn a_listing_that_is_gone_already_registers_nothing() {
    let engine = TestEngine::new();
    let stepping = ViewerStepping::default();
    stepping.register(
        &engine,
        WINDOW,
        ListingId::from_wire("never-listed"),
        "a.txt".to_string(),
        None,
    );

    assert_eq!(step(&stepping, &engine, Next), Err(ViewerStepError::NotStepping));
}

#[test]
fn a_window_opened_on_selected_files_steps_among_those_alone() {
    let engine = TestEngine::new();
    let pane = pane(
        &engine,
        "stepping-among",
        &["a.jpg", "b.txt", "c.jpg", "d.txt", "e.jpg"],
    );
    let stepping = ViewerStepping::default();
    let photos = ["a.jpg", "c.jpg", "e.jpg"].map(String::from).to_vec();
    stepping.register(&engine, WINDOW, pane.id().clone(), "a.jpg".to_string(), Some(photos));

    assert_eq!(step(&stepping, &engine, Next).as_deref(), Ok("/dir/c.jpg"));
    // One of them goes, and a file nobody selected arrives.
    publish_replacement(
        &engine,
        pane.id(),
        entries(&["a.jpg", "b.txt", "c.jpg", "d.jpg", "d.txt"]),
        0,
    );
    assert_eq!(
        stepping.can_step(&engine, WINDOW),
        ViewerCanStep {
            previous: true,
            next: false
        }
    );
    assert_eq!(
        step(&stepping, &engine, Next),
        Err(ViewerStepError::AtEnd { among_selected: true })
    );
    assert_eq!(step(&stepping, &engine, Previous).as_deref(), Ok("/dir/a.jpg"));
}
