//! `photoDates` over real archives on disk: dates from names first, else from the EXIF in a
//! bounded prefix of each photo; GPS only when `fields` names it; the gate, the encrypted
//! flag, and the caps before any byte; and every cut said out loud.

#![cfg(unix)] // POSIX-only cells: `LocalPosixVolume`, as `archive_tests.rs` (windows-port plan, task 35).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ::exif::{Field, In, Rational, Tag, Value};
use cmdr_archive::test_fixtures::{
    build_solid_7z, build_zip, build_zipcrypto_zip, deflated, encrypted_entry, plain_entry, stored,
};
use cmdr_local::LocalPosixVolume;
use cmdr_media_meta::test_fixtures::exif_jpeg;
use serde_json::{Value as Json, json};

use cmdr_fs::app_path::AppPath;
use cmdr_tools::testing::read::inspect::exif::{ExifField, ExifFields};
use cmdr_tools::testing::read::inspect::fixture::assert_text_only;
use cmdr_tools::testing::read::inspect::params::parse_params;
use cmdr_tools::testing::read::inspect::photo_dates::{DateSource, Limits, PhotoDates, StopReason, Unread, summarize};
use cmdr_tools::testing::read::inspect::*;

use crate::file_viewer::materialize::{PREVIEW_CAP_BYTES, extract_if_routed_with};
use crate::test_support::TestDir;
use crate::volume_registry::get_volume_manager;

// ── Fixtures ──────────────────────────────────────────────────────────────────

fn ensure_root_volume() {
    get_volume_manager().register_if_absent(
        &cmdr_fs::testing::test_volume_id("root"),
        Arc::new(LocalPosixVolume::local_folder(
            "Test root",
            "/",
            crate::volume_host::host(),
        )),
    );
}

fn ascii(tag: Tag, text: &str) -> Field {
    Field {
        tag,
        ifd_num: In::PRIMARY,
        value: Value::Ascii(vec![text.as_bytes().to_vec()]),
    }
}

fn rationals(tag: Tag, pairs: &[(u32, u32)]) -> Field {
    Field {
        tag,
        ifd_num: In::PRIMARY,
        value: Value::Rational(pairs.iter().map(|&(num, denom)| Rational { num, denom }).collect()),
    }
}

/// A photo from a test camera, taken at `taken`, at a made-up position.
fn shot(taken: &str) -> Vec<u8> {
    exif_jpeg(&[
        ascii(Tag::Make, "Test Maker"),
        ascii(Tag::Model, "Test Camera"),
        ascii(Tag::DateTimeOriginal, taken),
        ascii(Tag::GPSLatitudeRef, "N"),
        rationals(Tag::GPSLatitude, &[(12, 1), (34, 1), (56, 1)]),
        ascii(Tag::GPSLongitudeRef, "E"),
        rationals(Tag::GPSLongitude, &[(65, 1), (43, 1), (21, 1)]),
    ])
}

/// A JPEG with no EXIF at all.
fn bare_jpeg() -> Vec<u8> {
    vec![
        0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x08, 1, 1, 0, 0, 63, 0, 0x55, 0x55, 0xFF, 0xD9,
    ]
}

/// One event's zip: two photos their names date, one its EXIF dates, one with neither,
/// a video, and two files that aren't photos or videos.
fn event_zip(dir: &TestDir) -> PathBuf {
    write(
        dir,
        "test_event_1.zip",
        &build_zip(&[
            stored("Party/IMG_20261128_143012.jpg", bare_jpeg()),
            stored("Party/IMG-20261129-WA0001.jpg", bare_jpeg()),
            deflated("Party/DSC_0001.jpg", shot("2026:11:28 20:00:00")),
            stored("Party/DSC_0002.jpg", bare_jpeg()),
            stored("Party/VID_0003.mp4", b"not really a movie".to_vec()),
            stored("notes.txt", b"bring snacks".to_vec()),
            stored("song.mp3", b"not really a song".to_vec()),
        ]),
    )
}

fn write(dir: &TestDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn wire(path: &Path) -> String {
    crate::test_support::native_app_path(path).wire().into_owned()
}

fn media(fields: Option<&[ExifField]>) -> MediaAsk {
    MediaAsk {
        fields: fields.map(|f| ExifFields::of(f.iter().copied())),
        photo_dates: true,
    }
}

/// The archive row for `path`, through the whole per-path read.
fn inspect_with(path: &Path, media: MediaAsk) -> FileRow {
    ensure_root_volume();
    let extract_dir = TestDir::new("inspect_photo_dates_extract");
    let extract = |requested: &AppPath, volume_id: &str, _cancel: &AtomicBool| {
        extract_if_routed_with(requested, volume_id, &extract_dir, PREVIEW_CAP_BYTES)
    };
    let ask = Ask {
        text: TextAsk::Window(WindowOpts::default()),
        media,
        sheet: None,
        offset: 0,
        held: None,
    };
    inspect_path_with(&wire(path), &ask, &AtomicBool::new(false), &extract)
}

fn dates_of(row: &FileRow) -> &PhotoDates {
    match row {
        FileRow::Ok(file) => match &file.content {
            Content::Archive(archive) => archive.photo_dates.as_ref().expect("photoDates was asked for"),
            other => panic!("expected an archive row, got {other:?}"),
        },
        other => panic!("expected an ok row, got {other:?}"),
    }
}

/// The section for `path` (an archive or a folder inside one) under `limits`, with `cancel`.
fn summarize_at(path: &Path, media: MediaAsk, cancel: bool, limits: Limits) -> PhotoDates {
    ensure_root_volume();
    let route = archive::resolve_archive(&wire(path), "root").expect("the zip routes");
    let volume = route.archive().expect("an archive volume");
    let index = tauri::async_runtime::block_on(volume.index()).expect("the index parses");
    summarize(volume, &index, &route.inner, media, &AtomicBool::new(cancel), limits)
}

fn entry<'a>(dates: &'a PhotoDates, path: &str) -> &'a PhotoEntry {
    dates
        .entries
        .iter()
        .find(|e| e.path == path)
        .unwrap_or_else(|| panic!("no entry {path} in {:?}", dates.entries))
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[test]
fn every_photo_is_dated_by_its_name_or_its_exif_in_one_row() {
    let dir = TestDir::new("photo_dates_event");
    let zip = event_zip(&dir);
    let row = inspect_with(&zip, media(None));
    let dates = dates_of(&row);

    assert_eq!(
        dates.media, 5,
        "four photos and a video; the text and the song don't count"
    );
    assert_eq!((dates.dated, dates.from_name, dates.from_exif), (3, 2, 1));
    assert_eq!(dates.earliest.as_deref(), Some("2026-11-28"));
    assert_eq!(dates.latest.as_deref(), Some("2026-11-29"));
    let days: Vec<(&str, usize)> = dates.days.iter().map(|d| (d.date.as_str(), d.count)).collect();
    assert_eq!(days, [("2026-11-28", 2), ("2026-11-29", 1)]);
    assert_eq!((dates.returned, dates.truncated, dates.stopped), (5, false, None));

    let named = entry(dates, "Party/IMG_20261128_143012.jpg");
    assert_eq!(named.date_taken.as_deref(), Some("2026-11-28T14:30:12"));
    assert_eq!(named.source, Some(DateSource::Name));
    let day_only = entry(dates, "Party/IMG-20261129-WA0001.jpg");
    assert_eq!(
        day_only.date_taken.as_deref(),
        Some("2026-11-29"),
        "a day, never a midnight"
    );
    let from_exif = entry(dates, "Party/DSC_0001.jpg");
    assert_eq!(from_exif.date_taken.as_deref(), Some("2026-11-28T20:00:00"));
    assert_eq!(from_exif.source, Some(DateSource::Exif));
    assert_eq!(from_exif.exif, None, "with no fields an entry carries its date alone");
    let undated = entry(dates, "Party/DSC_0002.jpg");
    assert_eq!((undated.date_taken.as_deref(), undated.unread), (None, None));
    let video = entry(dates, "Party/VID_0003.mp4");
    assert_eq!((video.date_taken.as_deref(), video.unread), (None, None));

    let json = serde_json::to_value(&row).unwrap();
    assert_text_only(&json, "row");
    let text = json.to_string();
    for leak in ["gps", "latitude", "longitude", "12.5", "65.7"] {
        assert!(!text.contains(leak), "{leak} egressed without being asked for: {text}");
    }
    assert_eq!(json["content"]["photoDates"]["fromExif"], 1);
    let first = &json["content"]["photoDates"]["entries"][0];
    assert_eq!(
        (first["path"].as_str(), first["source"].as_str()),
        (Some("Party/DSC_0001.jpg"), Some("exif"))
    );
}

#[test]
fn a_day_only_name_gives_way_to_exif_but_a_camera_names_moment_stands() {
    // A WhatsApp name is the day the photo ARRIVED, not the day it was taken, so the
    // photo's own EXIF wins when it carries a date. A camera's name with a time is the
    // shot itself, so it stands, and its bytes aren't read for the date.
    let dir = TestDir::new("photo_dates_whatsapp");
    let zip = write(
        &dir,
        "test_whatsapp.zip",
        &build_zip(&[
            deflated("IMG-20261129-WA0001.jpg", shot("2010:07:21 18:00:00")),
            stored("IMG-20261129-WA0002.jpg", bare_jpeg()),
            deflated("IMG_20261128_143012.jpg", shot("1999:01:01 00:00:00")),
        ]),
    );
    let dates = dates_of(&inspect_with(&zip, media(None))).clone();

    let with_exif = entry(&dates, "IMG-20261129-WA0001.jpg");
    assert_eq!(with_exif.date_taken.as_deref(), Some("2010-07-21T18:00:00"));
    assert_eq!(with_exif.source, Some(DateSource::Exif));
    let stripped = entry(&dates, "IMG-20261129-WA0002.jpg");
    assert_eq!(
        stripped.date_taken.as_deref(),
        Some("2026-11-29"),
        "no EXIF: the name's day is all there is"
    );
    assert_eq!(stripped.source, Some(DateSource::Name));
    let camera = entry(&dates, "IMG_20261128_143012.jpg");
    assert_eq!(camera.date_taken.as_deref(), Some("2026-11-28T14:30:12"));
    assert_eq!(camera.source, Some(DateSource::Name));
    assert_eq!((dates.from_name, dates.from_exif), (2, 1));
}

#[test]
fn fields_add_exif_keys_to_each_entry_and_gps_only_when_named() {
    let dir = TestDir::new("photo_dates_fields");
    let zip = event_zip(&dir);

    let camera = summarize_at(
        &zip,
        media(Some(&[ExifField::DateTaken, ExifField::CameraModel])),
        false,
        Limits::DEFAULT,
    );
    let shot = entry(&camera, "Party/DSC_0001.jpg");
    let exif = shot.exif.as_ref().expect("a named field rides along");
    assert_eq!(exif.camera_model.as_deref(), Some("Test Camera"));
    assert_eq!((exif.gps.as_ref(), exif.camera_make.as_deref()), (None, None));
    assert_eq!(exif.date_taken, None, "the date is the entry's own dateTaken");

    let located = summarize_at(&zip, media(Some(&[ExifField::Gps])), false, Limits::DEFAULT);
    let gps = entry(&located, "Party/DSC_0001.jpg")
        .exif
        .as_ref()
        .and_then(|e| e.gps.as_ref())
        .expect("asked for by name");
    assert_eq!(gps.latitude.get(), 12.582222);

    let dates_only = summarize_at(&zip, media(Some(&[ExifField::DateTaken])), false, Limits::DEFAULT);
    assert!(dates_only.entries.iter().all(|e| e.exif.is_none()));
}

#[test]
fn a_folder_inside_the_archive_covers_only_what_is_under_it() {
    let dir = TestDir::new("photo_dates_inner");
    let zip = write(
        &dir,
        "two_events.zip",
        &build_zip(&[
            stored("Dinner/IMG_20261128_190000.jpg", bare_jpeg()),
            stored("Hike/IMG_20261201_090000.jpg", bare_jpeg()),
            stored("Hike/Summit/IMG_20261201_120000.jpg", bare_jpeg()),
        ]),
    );
    let row = inspect_with(&zip.join("Hike"), media(None));
    let dates = dates_of(&row);
    assert_eq!(dates.media, 2);
    let paths: Vec<&str> = dates.entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["IMG_20261201_090000.jpg", "Summit/IMG_20261201_120000.jpg"]);
    assert_eq!(dates.earliest.as_deref(), Some("2026-12-01"));
}

#[test]
fn a_row_without_photo_dates_carries_no_section() {
    let dir = TestDir::new("photo_dates_absent");
    let zip = event_zip(&dir);
    let row = inspect_with(
        &zip,
        MediaAsk {
            fields: None,
            photo_dates: false,
        },
    );
    let json = serde_json::to_value(&row).unwrap();
    assert!(json["content"].get("photoDates").is_none(), "{json}");
}

#[test]
fn an_encrypted_photo_is_never_read_and_says_so() {
    let dir = TestDir::new("photo_dates_encrypted");
    let zip = write(
        &dir,
        "locked.zip",
        &build_zipcrypto_zip(
            &[
                encrypted_entry("DSC_0001.jpg", shot("2026:11:28 20:00:00")),
                plain_entry("DSC_0002.jpg", shot("2026:11:29 08:00:00")),
            ],
            "test_password_1",
        ),
    );
    let dates = summarize_at(&zip, media(None), false, Limits::DEFAULT);
    let locked = entry(&dates, "DSC_0001.jpg");
    assert_eq!(
        (locked.date_taken.as_deref(), locked.unread),
        (None, Some(Unread::Encrypted))
    );
    assert_eq!(
        entry(&dates, "DSC_0002.jpg").date_taken.as_deref(),
        Some("2026-11-29T08:00:00")
    );
}

#[test]
fn a_photo_under_a_protected_folder_is_never_read_but_its_name_still_dates_it() {
    let dir = TestDir::new("photo_dates_protected");
    let zip = write(
        &dir,
        "home_backup.zip",
        &build_zip(&[
            stored(".ssh/DSC_0001.jpg", shot("2026:11:28 20:00:00")),
            stored(".ssh/IMG_20261128_143012.jpg", bare_jpeg()),
        ]),
    );
    let dates = summarize_at(&zip, media(None), false, Limits::DEFAULT);
    let refused = entry(&dates, ".ssh/DSC_0001.jpg");
    assert_eq!(
        (refused.date_taken.as_deref(), refused.unread),
        (None, Some(Unread::Protected))
    );
    assert_eq!(
        entry(&dates, ".ssh/IMG_20261128_143012.jpg").source,
        Some(DateSource::Name),
        "a name is free to read where the bytes aren't"
    );
}

#[test]
fn a_cancelled_read_stops_says_why_and_keeps_what_names_say() {
    let dir = TestDir::new("photo_dates_cancelled");
    let zip = event_zip(&dir);
    let dates = summarize_at(&zip, media(None), true, Limits::DEFAULT);
    let stopped = dates.stopped.expect("the stop is said");
    assert_eq!(stopped.reason, StopReason::TimeLimit);
    assert_eq!(stopped.unread, 2, "DSC_0001 and DSC_0002 were never read");
    assert_eq!(entry(&dates, "Party/DSC_0001.jpg").unread, Some(Unread::Stopped));
    assert_eq!(dates.from_name, 2, "names cost nothing and still date their entries");
}

#[test]
fn the_byte_budget_stops_reading_and_says_so() {
    let dir = TestDir::new("photo_dates_bytes");
    let zip = event_zip(&dir);
    let limits = Limits {
        prefix_bytes: 4096,
        total_bytes: 4096,
        ..Limits::DEFAULT
    };
    let dates = summarize_at(&zip, media(None), false, limits);
    assert_eq!(dates.stopped.map(|s| s.reason), Some(StopReason::ByteLimit));
    assert_eq!(dates.from_exif, 1, "the first photo fit the budget");
    assert_eq!(entry(&dates, "Party/DSC_0002.jpg").unread, Some(Unread::Stopped));
}

#[test]
fn exif_past_the_prefix_reads_as_undated_never_guessed() {
    let dir = TestDir::new("photo_dates_prefix");
    // An APP0 segment of 2 KiB in front of the EXIF.
    let mut padded = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x08, 0x02];
    padded.extend(vec![0u8; 0x0800]);
    padded.extend(&shot("2026:11:28 20:00:00")[2..]);
    let zip = write(&dir, "padded.zip", &build_zip(&[stored("DSC_0001.jpg", padded)]));

    let short = Limits {
        prefix_bytes: 1024,
        ..Limits::DEFAULT
    };
    let dates = summarize_at(&zip, media(None), false, short);
    let photo = entry(&dates, "DSC_0001.jpg");
    assert_eq!((photo.date_taken.as_deref(), photo.unread), (None, None));

    let dates = summarize_at(&zip, media(None), false, Limits::DEFAULT);
    assert_eq!(
        entry(&dates, "DSC_0001.jpg").date_taken.as_deref(),
        Some("2026-11-28T20:00:00")
    );
}

#[test]
fn an_entry_over_the_extract_cap_is_never_read() {
    let dir = TestDir::new("photo_dates_cap");
    let zip = write(
        &dir,
        "big.zip",
        &build_zip(&[stored("DSC_0001.jpg", shot("2026:11:28 20:00:00"))]),
    );
    let tiny_cap = Limits {
        entry_cap: 8,
        ..Limits::DEFAULT
    };
    let dates = summarize_at(&zip, media(None), false, tiny_cap);
    assert_eq!(entry(&dates, "DSC_0001.jpg").unread, Some(Unread::TooLargeToExtract));
}

#[test]
fn the_entry_cap_stops_the_walk_and_the_list_is_cut_to_its_characters() {
    let dir = TestDir::new("photo_dates_caps");
    let files: Vec<_> = (0..40)
        .map(|i| stored(format!("IMG_202611{:02}_1200{i:02}.jpg", i % 28 + 1), bare_jpeg()))
        .collect();
    let zip = write(&dir, "many.zip", &build_zip(&files));

    let capped = summarize_at(
        &zip,
        media(None),
        false,
        Limits {
            media_entries: 10,
            ..Limits::DEFAULT
        },
    );
    assert_eq!(capped.media, 10);
    assert_eq!(capped.stopped.map(|s| s.reason), Some(StopReason::EntryLimit));

    let cut = summarize_at(
        &zip,
        media(None),
        false,
        Limits {
            chars: 1500,
            days: 5,
            ..Limits::DEFAULT
        },
    );
    assert_eq!(cut.media, 40);
    assert_eq!(cut.dated, 40, "the counts cover every entry");
    assert!(cut.truncated && cut.returned < 40 && cut.returned > 0, "{cut:?}");
    assert_eq!(cut.returned, cut.entries.len());
    assert!(cut.days_truncated && cut.days.len() == 5);
    assert_eq!(
        cut.latest.as_deref(),
        Some("2026-11-28"),
        "earliest and latest still cover all"
    );
    let json = serde_json::to_string(&cut).unwrap();
    assert!(json.chars().count() <= 1500, "{} chars", json.chars().count());
}

#[test]
fn a_solid_7z_is_decoded_once_for_all_its_photos() {
    let dir = TestDir::new("photo_dates_7z");
    let first = shot("2026:11:28 20:00:00");
    let second = shot("2026:11:29 21:00:00");
    let archive = write(
        &dir,
        "event.7z",
        &build_solid_7z(&[("DSC_0001.jpg", &first), ("DSC_0002.jpg", &second)]),
    );
    let dates = summarize_at(&archive, media(None), false, Limits::DEFAULT);
    assert_eq!((dates.media, dates.from_exif, dates.stopped), (2, 2, None));
    assert_eq!(
        entry(&dates, "DSC_0002.jpg").date_taken.as_deref(),
        Some("2026-11-29T21:00:00")
    );
}

#[test]
fn params_take_fields_and_photo_dates_and_refuse_what_they_cant_read() {
    let p = parse_params(&json!({ "paths": ["/a.zip"], "photoDates": true, "fields": ["dateTaken", "gps"] })).unwrap();
    assert!(p.media.photo_dates);
    let fields = p.media.fields.expect("fields parsed");
    assert!(fields.contains(ExifField::Gps) && !fields.contains(ExifField::Lens));

    let p = parse_params(&json!({ "paths": ["/a.zip"] })).unwrap();
    assert_eq!(p.media, MediaAsk::default());

    for bad in [
        json!({ "paths": ["/a"], "fields": [] }),
        json!({ "paths": ["/a"], "fields": ["shutter"] }),
        json!({ "paths": ["/a"], "fields": "dateTaken" }),
        json!({ "paths": ["/a"], "photoDates": "yes" }),
    ] {
        assert!(parse_params(&bad).is_err(), "{bad}");
    }
    let err = parse_params(&json!({ "paths": ["/a"], "fields": ["shutter"] })).unwrap_err();
    assert!(
        format!("{err:?}").contains("dateTaken"),
        "the refusal names the valid fields: {err:?}"
    );
}

#[test]
fn every_exif_field_has_its_facts_key_as_its_wire_name() {
    // A filter by a name the facts don't serialize under would silently keep nothing.
    let all = ExifFacts {
        date_taken: Some("d".into()),
        camera_make: Some("m".into()),
        camera_model: Some("m".into()),
        lens: Some("l".into()),
        orientation: None,
        exposure_time: Some("e".into()),
        f_number: Some("f".into()),
        iso: Some("i".into()),
        focal_length: Some("f".into()),
        gps: None,
    };
    let keys: Vec<String> = match serde_json::to_value(&all).unwrap() {
        Json::Object(map) => map.keys().cloned().collect(),
        other => panic!("{other}"),
    };
    for key in &keys {
        assert!(ExifField::parse(key).is_some(), "{key} has no field");
    }
    for field in ExifField::ALL {
        assert_eq!(ExifField::parse(field.wire()), Some(field));
    }
    assert_eq!(
        ExifField::ALL.len(),
        keys.len() + 2,
        "orientation and gps were left empty above"
    );
}
