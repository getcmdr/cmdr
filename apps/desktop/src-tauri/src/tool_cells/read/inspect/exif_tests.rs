//! Tests for the EXIF of an image row: the pure shaper over an authored block, and the
//! container path on a hand-assembled JPEG (alone, without a block, with a broken one,
//! and inside a zip). HEIF isn't authored here: `exif::experimental::Writer` writes TIFF
//! blocks, not ISO-BMFF boxes, so the HEIC container rides `kamadak-exif`'s own tests.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

// `::exif` is the crate; a bare `exif` here is the sibling module the glob import brings in.
use ::exif::experimental::Writer;
use ::exif::{Field, In, Rational, Tag, Value};

use cmdr_fs::app_path::AppPath;
use cmdr_tools::testing::read::inspect::exif::{ExifField, ExifFields, exif_facts};
use cmdr_tools::testing::read::inspect::fixture::assert_text_only;
use cmdr_tools::testing::read::inspect::*;

use crate::file_viewer::materialize::{PREVIEW_CAP_BYTES, extract_if_routed_with};
use crate::test_support::TestDir;
use crate::volume_registry::get_volume_manager;
use cmdr_archive::test_fixtures::{build_zip, stored};
use cmdr_local::LocalVolume;

// ── Fixtures ──────────────────────────────────────────────────────────────────

fn ascii(tag: Tag, text: &str) -> Field {
    Field {
        tag,
        ifd_num: In::PRIMARY,
        value: Value::Ascii(vec![text.as_bytes().to_vec()]),
    }
}

fn rational(tag: Tag, pairs: &[(u32, u32)]) -> Field {
    Field {
        tag,
        ifd_num: In::PRIMARY,
        value: Value::Rational(pairs.iter().map(|&(num, denom)| Rational { num, denom }).collect()),
    }
}

fn short(tag: Tag, n: u16) -> Field {
    Field {
        tag,
        ifd_num: In::PRIMARY,
        value: Value::Short(vec![n]),
    }
}

/// An EXIF block (a TIFF structure) holding `fields`, as a camera would embed it.
fn exif_blob(fields: &[Field]) -> Vec<u8> {
    let mut writer = Writer::new();
    for field in fields {
        writer.push_field(field);
    }
    let mut buf = std::io::Cursor::new(Vec::new());
    writer.write(&mut buf, false).unwrap();
    buf.into_inner()
}

/// `fields` as a camera would embed them in a JPEG, read by the one EXIF reader
/// (`cmdr_media_meta::read_photo`) and shaped.
fn shaped(fields: &[Field]) -> Option<ExifFacts> {
    let facts = cmdr_media_meta::read_photo(&mut std::io::Cursor::new(jpeg_with_exif(fields))).unwrap();
    exif_facts(&facts)
}

/// Every field the shaper reads, shot at 59° 20' 45.31" N, 18° 3' 55.2" E.
fn full_shot(lat_ref: &str, long_ref: &str) -> Vec<Field> {
    vec![
        ascii(Tag::Make, "Canon"),
        ascii(Tag::Model, "Canon EOS R6"),
        short(Tag::Orientation, 6),
        ascii(Tag::DateTime, "2026:08:30 10:00:00"),
        ascii(Tag::DateTimeOriginal, "2026:08:29 18:42:07"),
        ascii(Tag::LensModel, "RF50mm F1.8 STM"),
        rational(Tag::ExposureTime, &[(1, 250)]),
        rational(Tag::FNumber, &[(28, 10)]),
        short(Tag::PhotographicSensitivity, 400),
        rational(Tag::FocalLength, &[(50, 1)]),
        ascii(Tag::GPSLatitudeRef, lat_ref),
        rational(Tag::GPSLatitude, &[(59, 1), (20, 1), (4531, 100)]),
        ascii(Tag::GPSLongitudeRef, long_ref),
        rational(Tag::GPSLongitude, &[(18, 1), (3, 1), (552, 10)]),
    ]
}

/// SOI, one APP1 segment carrying `Exif\0\0` + the block, EOI. Enough for the magic
/// check, the classifier, and `kamadak-exif`; there are no pixels to have a size.
fn jpeg_with_app1(payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE1];
    let len = u16::try_from(payload.len() + 2).unwrap();
    bytes.extend_from_slice(&len.to_be_bytes());
    bytes.extend_from_slice(payload);
    bytes.extend_from_slice(&[0xFF, 0xD9]);
    bytes
}

fn jpeg_with_exif(fields: &[Field]) -> Vec<u8> {
    let mut payload = b"Exif\0\0".to_vec();
    payload.extend(exif_blob(fields));
    jpeg_with_app1(&payload)
}

fn write_bytes(dir: &TestDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn inspect(path: &Path) -> FileRow {
    inspect_path(
        &crate::test_support::native_app_path(path).wire(),
        &TextAsk::Window(WindowOpts::default()),
        &AtomicBool::new(false),
    )
}

fn image_of(row: &FileRow) -> &ImageContent {
    match row {
        FileRow::Ok(file) => match &file.content {
            Content::Image(image) => image,
            other => panic!("expected an image row, got {other:?}"),
        },
        other => panic!("expected an ok row, got {other:?}"),
    }
}

// ── The shaper ────────────────────────────────────────────────────────────────

#[test]
fn every_field_is_shaped_and_spoken() {
    let facts = shaped(&full_shot("N", "E")).expect("a full block has facts");
    assert_eq!(
        facts.date_taken.as_deref(),
        Some("2026:08:29 18:42:07"),
        "DateTimeOriginal wins over DateTime"
    );
    assert_eq!(facts.camera_make.as_deref(), Some("Canon"));
    assert_eq!(facts.camera_model.as_deref(), Some("Canon EOS R6"));
    assert_eq!(facts.lens.as_deref(), Some("RF50mm F1.8 STM"));
    assert_eq!(
        facts.orientation,
        Some(Orientation {
            value: 6,
            spoken: "rotated 90° clockwise",
        })
    );
    assert_eq!(facts.exposure_time.as_deref(), Some("1/250 s"));
    assert_eq!(facts.f_number.as_deref(), Some("f/2.8"));
    assert_eq!(facts.iso.as_deref(), Some("400"));
    assert_eq!(facts.focal_length.as_deref(), Some("50 mm"));
    let gps = facts.gps.expect("both coordinates were written");
    assert_eq!(gps.latitude.get(), 59.345919);
    assert_eq!(gps.longitude.get(), 18.065333);
}

#[test]
fn gps_south_and_west_are_negative() {
    let facts = shaped(&full_shot("S", "W")).unwrap();
    let gps = facts.gps.unwrap();
    assert_eq!(gps.latitude.get(), -59.345919);
    assert_eq!(gps.longitude.get(), -18.065333);
}

#[test]
fn date_taken_falls_back_to_date_time_and_a_blank_date_is_absent() {
    let facts = shaped(&[ascii(Tag::DateTime, "2026:08:30 10:00:00")]).unwrap();
    assert_eq!(facts.date_taken.as_deref(), Some("2026:08:30 10:00:00"));

    // The spec's "unknown" spelling: spaces where the digits go.
    let blank = shaped(&[
        ascii(Tag::DateTimeOriginal, "    :  :     :  :  "),
        ascii(Tag::Make, "Canon"),
    ])
    .unwrap();
    assert_eq!(blank.date_taken, None);
}

#[test]
fn a_lone_coordinate_or_a_zero_denominator_gives_no_gps() {
    let lone = shaped(&[
        ascii(Tag::Make, "Canon"),
        ascii(Tag::GPSLatitudeRef, "N"),
        rational(Tag::GPSLatitude, &[(59, 1), (20, 1), (0, 1)]),
    ])
    .unwrap();
    assert_eq!(lone.gps, None, "a latitude without a longitude is not a place");

    let broken = shaped(&[
        ascii(Tag::Make, "Canon"),
        ascii(Tag::GPSLatitudeRef, "N"),
        rational(Tag::GPSLatitude, &[(59, 1), (20, 0), (0, 1)]),
        ascii(Tag::GPSLongitudeRef, "E"),
        rational(Tag::GPSLongitude, &[(18, 1), (3, 1), (0, 1)]),
    ])
    .unwrap();
    assert_eq!(broken.gps, None, "a zero denominator is not a coordinate");
}

#[test]
fn an_orientation_outside_the_table_is_absent() {
    let facts = shaped(&[ascii(Tag::Make, "Canon"), short(Tag::Orientation, 9)]).unwrap();
    assert_eq!(facts.orientation, None);
}

#[test]
fn a_block_with_none_of_the_fields_is_no_facts() {
    let facts = shaped(&[ascii(Tag::ImageDescription, "a picture")]);
    assert_eq!(facts, None, "an empty struct would only cost tokens");
}

#[test]
fn date_taken_falls_back_to_date_time_digitized_before_date_time() {
    let facts = shaped(&[
        ascii(Tag::DateTimeDigitized, "2026:08:29 18:42:08"),
        ascii(Tag::DateTime, "2026:08:30 10:00:00"),
    ])
    .unwrap();
    assert_eq!(facts.date_taken.as_deref(), Some("2026:08:29 18:42:08"));
}

#[test]
fn a_phone_focal_length_keeps_its_decimals() {
    let facts = shaped(&[rational(Tag::FocalLength, &[(6765, 1000)])]).unwrap();
    assert_eq!(facts.focal_length.as_deref(), Some("6.765 mm"));
}

#[test]
fn fields_keep_only_the_keys_named_and_nothing_left_is_no_facts() {
    let full = shaped(&full_shot("N", "E")).unwrap();
    let dated = ExifFields::of([ExifField::DateTaken]).keep(full.clone()).unwrap();
    assert_eq!(dated.date_taken.as_deref(), Some("2026:08:29 18:42:07"));
    assert_eq!((dated.camera_make.as_deref(), dated.gps.as_ref()), (None, None));

    let without_gps = ExifFields::of(ExifField::ALL.into_iter().filter(|f| *f != ExifField::Gps))
        .keep(full.clone())
        .unwrap();
    assert_eq!(without_gps.gps, None);
    assert_eq!(without_gps.lens.as_deref(), Some("RF50mm F1.8 STM"));

    let lensless = shaped(&[ascii(Tag::Make, "Canon")]).unwrap();
    assert_eq!(
        ExifFields::of([ExifField::Lens]).keep(lensless),
        None,
        "an empty object only costs tokens"
    );
}

#[test]
fn an_image_row_keeps_only_the_fields_the_call_named() {
    let dir = TestDir::new("inspect_exif_fields");
    let jpeg = write_bytes(&dir, "shot.jpg", &jpeg_with_exif(&full_shot("N", "E")));
    let ask = Ask {
        text: TextAsk::Window(WindowOpts::default()),
        media: MediaAsk {
            fields: Some(ExifFields::of([ExifField::DateTaken, ExifField::CameraModel])),
            photo_dates: false,
        },
        sheet: None,
        offset: 0,
        held: None,
    };
    let row = inspect_path_asking(
        &crate::test_support::native_app_path(&jpeg).wire(),
        &ask,
        &AtomicBool::new(false),
    );
    let json = serde_json::to_value(&row).unwrap();
    let exif = json["content"]["exif"].as_object().expect("the named keys are there");
    let mut keys: Vec<&str> = exif.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["cameraModel", "dateTaken"]);
}

// ── The container path ────────────────────────────────────────────────────────

#[test]
fn a_jpeg_with_an_exif_block_carries_it_and_the_row_is_text_only() {
    let dir = TestDir::new("inspect_exif_jpeg");
    let jpeg = write_bytes(&dir, "shot.jpg", &jpeg_with_exif(&full_shot("N", "E")));
    let row = inspect(&jpeg);
    let image = image_of(&row);
    assert_eq!(image.format, "image/jpeg");
    let facts = image.exif.as_ref().expect("the APP1 block is read");
    assert_eq!(facts.camera_model.as_deref(), Some("Canon EOS R6"));
    assert_eq!(facts.gps.as_ref().map(|g| g.latitude.get()), Some(59.345919));

    let json = serde_json::to_value(&row).unwrap();
    assert_text_only(&json, "row");
    assert_eq!(json["content"]["exif"]["gps"]["latitude"], 59.345919);
    assert_eq!(json["content"]["exif"]["orientation"]["value"], 6);
    assert!(json["content"]["exif"].get("lens").is_some());
    assert!(json["content"].get("width").is_none(), "no SOF, no dimensions, no key");
}

/// A loose photo in a container the viewer doesn't render (Canon CR3, Fuji RAF, JPEG
/// XL, AVIF, Olympus ORF) is an image row with its EXIF, read by the same reader as
/// Multi-Rename's. Regression: each was a `binary` row with no EXIF (#2054's follow-up).
#[test]
fn a_loose_raw_jpeg_xl_or_avif_is_an_image_row_with_its_exif() {
    use cmdr_media_meta::test_fixtures::{exif_cr3, exif_jxl, exif_raf, exif_tiff, ftyp};
    let dir = TestDir::new("inspect_exif_new_containers");
    let shot = [
        ascii(Tag::Make, "Test Maker"),
        ascii(Tag::Model, "Test Camera"),
        ascii(Tag::DateTimeOriginal, "2026:11:28 14:30:12"),
    ];
    let mut orf = exif_tiff(&shot);
    orf[2..4].copy_from_slice(b"OR");
    for (name, bytes, format) in [
        ("shot.cr3", exif_cr3(&shot[..2], &shot[2..]), "image/x-canon-cr3"),
        ("shot.raf", exif_raf(&shot), "image/x-fuji-raf"),
        ("shot.jxl", exif_jxl(&shot), "image/jxl"),
        ("shot.orf", orf, "image/x-olympus-orf"),
    ] {
        let row = inspect(&write_bytes(&dir, name, &bytes));
        let image = image_of(&row);
        assert_eq!(image.format, format, "{name}");
        let facts = image
            .exif
            .as_ref()
            .unwrap_or_else(|| panic!("no EXIF read from {name}"));
        assert_eq!(facts.camera_model.as_deref(), Some("Test Camera"), "{name}");
        assert_eq!(facts.date_taken.as_deref(), Some("2026:11:28 14:30:12"), "{name}");
    }
    // An AVIF with no EXIF item is still a picture, described without the key.
    let avif = inspect(&write_bytes(&dir, "plain.avif", &ftyp(b"avif")));
    assert_eq!(image_of(&avif).format, "image/avif");
    assert_eq!(image_of(&avif).exif, None);
}

/// The bytes decide, as for every row: an MP4 (`ftyp isom`) is no picture, whatever
/// its name, and a text file named `.cr3` is text.
#[test]
fn a_movie_or_text_behind_a_photo_name_is_not_an_image_row() {
    use cmdr_media_meta::test_fixtures::ftyp;
    let dir = TestDir::new("inspect_exif_not_a_photo");
    let movie = inspect(&write_bytes(&dir, "clip.avif", &ftyp(b"isom")));
    assert!(
        matches!(&movie, FileRow::Ok(file) if matches!(file.content, Content::Binary {})),
        "{movie:?}"
    );
    let text = inspect(&write_bytes(&dir, "notes.cr3", b"plain words, no picture\n"));
    assert!(
        matches!(&text, FileRow::Ok(file) if matches!(file.content, Content::Text(_))),
        "{text:?}"
    );
}

#[test]
fn a_jpeg_without_an_exif_block_has_no_exif_key() {
    let dir = TestDir::new("inspect_exif_jpeg_none");
    let jpeg = write_bytes(&dir, "plain.jpg", &[0xFF, 0xD8, 0xFF, 0xD9]);
    let row = inspect(&jpeg);
    assert_eq!(image_of(&row).exif, None);
    let json = serde_json::to_value(&row).unwrap();
    assert!(json["content"].get("exif").is_none());
}

#[test]
fn a_png_without_an_exif_block_has_no_exif_key() {
    let dir = TestDir::new("inspect_exif_png_none");
    let png = dir.join("p.png");
    image::RgbaImage::new(2, 3).save(&png).unwrap();
    let row = inspect(&png);
    let image = image_of(&row);
    assert_eq!((image.width, image.height), (Some(2), Some(3)));
    assert_eq!(image.exif, None);
}

#[test]
fn a_broken_or_truncated_exif_block_is_an_image_row_with_no_exif_key() {
    let dir = TestDir::new("inspect_exif_broken");
    // Declares an EXIF block, carries garbage where the TIFF header goes.
    let garbage = write_bytes(
        &dir,
        "garbage.jpg",
        &jpeg_with_app1(b"Exif\0\0\xDE\xAD\xBE\xEF\xDE\xAD\xBE\xEF"),
    );
    let row = inspect(&garbage);
    assert_eq!(image_of(&row).exif, None, "garbage is no EXIF, not an error");

    // Declares a segment longer than the file.
    let mut truncated_bytes = vec![0xFF, 0xD8, 0xFF, 0xE1, 0xFF, 0xFF];
    truncated_bytes.extend_from_slice(b"Exif\0\0MM\0\x2a");
    let truncated = write_bytes(&dir, "truncated.jpg", &truncated_bytes);
    let row = inspect(&truncated);
    assert_eq!(image_of(&row).exif, None, "a cut-off block is no EXIF, not an error");
}

#[test]
fn an_image_inside_a_zip_carries_its_exif() {
    get_volume_manager().register_if_absent(
        &cmdr_fs::testing::test_volume_id("root"),
        Arc::new(LocalVolume::local_folder("Test root", "/", crate::volume_host::host())),
    );
    let dir = TestDir::new("inspect_exif_zip");
    let zip = write_bytes(
        &dir,
        "photos.zip",
        &build_zip(&[stored("shot.jpg", jpeg_with_exif(&full_shot("N", "E")))]),
    );
    let extract_dir = TestDir::new("inspect_exif_zip_extract");
    let extract = |requested: &AppPath, volume_id: &str, _cancel: &AtomicBool| {
        extract_if_routed_with(requested, volume_id, &extract_dir, PREVIEW_CAP_BYTES)
    };
    let row = inspect_path_with(
        &crate::test_support::native_app_path(zip.join("shot.jpg")).wire(),
        &Ask::from(TextAsk::Window(WindowOpts::default())),
        &AtomicBool::new(false),
        &extract,
    );
    let image = image_of(&row);
    assert_eq!(image.format, "image/jpeg");
    assert_eq!(
        image.exif.as_ref().and_then(|f| f.camera_make.as_deref()),
        Some("Canon"),
        "the extracted temp goes through the same image branch"
    );
}
