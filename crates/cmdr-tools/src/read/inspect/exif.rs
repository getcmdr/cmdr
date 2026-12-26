//! EXIF for an image row: what the camera wrote about the shot, never the pixels.
//!
//! The reader is `cmdr_media_meta::read_photo`, Multi-Rename's own (one EXIF reader in the
//! app): it finds the block by the CONTENT (JPEG, PNG, WebP, TIFF and TIFF-based RAW, HEIF /
//! HEIC / AVIF, JPEG XL, Canon CR3, Fuji RAF), seeking past pixel data, and hands back
//! `MediaFacts`. [`exif_facts`] is the pure shaper from those facts to the model-facing
//! [`ExifFacts`], and [`ExifFields`] the caller's `fields` filter over it. A container
//! without a block, or with one that doesn't parse, is "no EXIF": the image is still
//! described, the `exif` key is simply absent.

use std::io::BufReader;

use cmdr_media_meta::{GpsPosition, MediaFacts, Ratio};
use exif::{Field, In, Tag, Value};
use serde::Serialize;

use super::held::FileAt;

/// The EXIF fields the model gets. Each is absent when the block doesn't carry it, or
/// when the call's `fields` left it out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExifFacts {
    /// `DateTimeOriginal`, else `DateTimeDigitized`, else `DateTime`, as the camera wrote
    /// it (`YYYY:MM:DD HH:MM:SS`, local to the camera). No time zone is invented.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_taken: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera_make: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera_model: Option<String>,
    /// `LensModel`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lens: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orientation: Option<Orientation>,
    /// Spoken with its unit: "1/250 s".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exposure_time: Option<String>,
    /// Spoken as photographers write it: "f/2.8".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub f_number: Option<String>,
    /// `PhotographicSensitivity`: "400".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iso: Option<String>,
    /// Spoken with its unit: "50 mm".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focal_length: Option<String>,
    /// Where the photo was taken. The sensitive item: a home address in two numbers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gps: Option<GpsCoordinates>,
}

/// The EXIF orientation: the code cameras write, and what it means for display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Orientation {
    /// 1–8, as in the EXIF spec.
    pub value: u32,
    /// The turn a viewer applies to show the stored pixels upright.
    pub spoken: &'static str,
}

/// Decimal degrees, WGS 84 as EXIF has it. North and east positive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpsCoordinates {
    pub latitude: Degrees,
    pub longitude: Degrees,
}

/// A coordinate in decimal degrees, six places (about 11 cm: what the rationals carry,
/// without float noise in the JSON). Serializes as a bare number.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Degrees(f64);

/// Sound because [`Degrees::from_e6`] is the one constructor, and a whole number of
/// micro-degrees over 10⁶ is always finite: over finite floats `PartialEq` is reflexive.
impl Eq for Degrees {}

impl Degrees {
    fn from_e6(micro: i64) -> Self {
        Self(micro as f64 / 1e6)
    }

    #[cfg(test)]
    pub(crate) fn get(self) -> f64 {
        self.0
    }
}

// ── The `fields` filter ──────────────────────────────────────────────────────

/// One [`ExifFacts`] key the caller can ask for by its wire name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExifField {
    DateTaken,
    CameraMake,
    CameraModel,
    Lens,
    Orientation,
    ExposureTime,
    FNumber,
    Iso,
    FocalLength,
    Gps,
}

impl ExifField {
    pub(crate) const ALL: [Self; 10] = [
        Self::DateTaken,
        Self::CameraMake,
        Self::CameraModel,
        Self::Lens,
        Self::Orientation,
        Self::ExposureTime,
        Self::FNumber,
        Self::Iso,
        Self::FocalLength,
        Self::Gps,
    ];

    /// The [`ExifFacts`] key it names (its camelCase serde name), which is what `fields`
    /// spells.
    pub(crate) fn wire(self) -> &'static str {
        match self {
            Self::DateTaken => "dateTaken",
            Self::CameraMake => "cameraMake",
            Self::CameraModel => "cameraModel",
            Self::Lens => "lens",
            Self::Orientation => "orientation",
            Self::ExposureTime => "exposureTime",
            Self::FNumber => "fNumber",
            Self::Iso => "iso",
            Self::FocalLength => "focalLength",
            Self::Gps => "gps",
        }
    }

    pub(crate) fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.wire() == name)
    }

    fn bit(self) -> u16 {
        1 << (self as u16)
    }
}

/// The set of [`ExifField`]s a call asked for. Never empty (the param parser refuses
/// an empty list).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExifFields(u16);

impl ExifFields {
    pub(crate) fn of(fields: impl IntoIterator<Item = ExifField>) -> Self {
        Self(fields.into_iter().fold(0, |bits, field| bits | field.bit()))
    }

    pub(crate) fn contains(self, field: ExifField) -> bool {
        self.0 & field.bit() != 0
    }

    /// Whether it names anything beyond `dateTaken`: a reason to read a photo's EXIF even
    /// when its name already dates it.
    pub(crate) fn wants_more_than_the_date(self) -> bool {
        self.0 & !ExifField::DateTaken.bit() != 0
    }

    /// `facts` with every key outside the set dropped, or `None` when nothing is left (an
    /// empty object would only cost tokens).
    pub(crate) fn keep(self, facts: ExifFacts) -> Option<ExifFacts> {
        let kept = |field: ExifField| self.contains(field);
        let ExifFacts {
            date_taken,
            camera_make,
            camera_model,
            lens,
            orientation,
            exposure_time,
            f_number,
            iso,
            focal_length,
            gps,
        } = facts;
        let filtered = ExifFacts {
            date_taken: date_taken.filter(|_| kept(ExifField::DateTaken)),
            camera_make: camera_make.filter(|_| kept(ExifField::CameraMake)),
            camera_model: camera_model.filter(|_| kept(ExifField::CameraModel)),
            lens: lens.filter(|_| kept(ExifField::Lens)),
            orientation: orientation.filter(|_| kept(ExifField::Orientation)),
            exposure_time: exposure_time.filter(|_| kept(ExifField::ExposureTime)),
            f_number: f_number.filter(|_| kept(ExifField::FNumber)),
            iso: iso.filter(|_| kept(ExifField::Iso)),
            focal_length: focal_length.filter(|_| kept(ExifField::FocalLength)),
            gps: gps.filter(|_| kept(ExifField::Gps)),
        };
        (!filtered.is_empty()).then_some(filtered)
    }
}

impl ExifFacts {
    fn is_empty(&self) -> bool {
        self.date_taken.is_none()
            && self.camera_make.is_none()
            && self.camera_model.is_none()
            && self.lens.is_none()
            && self.orientation.is_none()
            && self.exposure_time.is_none()
            && self.f_number.is_none()
            && self.iso.is_none()
            && self.focal_length.is_none()
            && self.gps.is_none()
    }
}

// ── Reading and shaping ───────────────────────────────────────────────────────

/// True when the row's MIME names a container that can carry EXIF: the viewer's
/// classifier's, or `cmdr_media_meta::photo_mime`'s for a photo the viewer doesn't
/// render (CR3, RAF, ORF, RW2, AVIF, JPEG XL). GIF, BMP, and SVG carry none; skipping
/// them here saves an open that could only say so.
pub(super) fn container_carries_exif(format: &str) -> bool {
    matches!(
        format,
        "image/jpeg"
            | "image/tiff"
            | "image/heic"
            | "image/heif"
            | "image/png"
            | "image/webp"
            | "image/avif"
            | "image/jxl"
            | "image/x-canon-cr3"
            | "image/x-fuji-raf"
            | "image/x-olympus-orf"
            | "image/x-panasonic-rw2"
    )
}

/// What the photo at `p` says about itself, when its container is one the reader
/// knows. A separate open from the dimensions read, through a buffered seekable reader
/// (HEIF boxes point across the file); the reader's walks read the metadata, never the
/// pixels. [`exif_facts`] shapes the EXIF half; the row takes the size too.
pub(super) fn read_photo_facts(file: FileAt<'_>) -> Option<MediaFacts> {
    let mut reader = BufReader::new(file.open().ok()?);
    cmdr_media_meta::read_photo(&mut reader).ok()
}

/// Shape what the reader found. Pure. `None` when none of the fields the model gets is
/// present (an empty struct would only cost tokens).
pub(super) fn exif_facts(facts: &MediaFacts) -> Option<ExifFacts> {
    let shaped = ExifFacts {
        date_taken: facts.taken.map(|taken| taken.strftime("%Y:%m:%d %H:%M:%S").to_string()),
        camera_make: text(facts.make.as_deref()),
        camera_model: text(facts.model.as_deref()),
        lens: text(facts.lens.as_deref()),
        orientation: facts
            .orientation
            .and_then(|value| u32::try_from(value).ok())
            .and_then(orientation),
        exposure_time: facts.exposure_time.map(|r| spoken(Tag::ExposureTime, r)),
        f_number: facts.f_number.map(|r| spoken(Tag::FNumber, r)),
        iso: facts.iso.map(|iso| iso.to_string()),
        focal_length: facts.focal_length.map(|r| spoken(Tag::FocalLength, r)),
        gps: facts.gps.map(gps),
    };
    (!shaped.is_empty()).then_some(shaped)
}

/// The value as `kamadak-exif` speaks it for the tag, with the tag's unit: "1/250 s",
/// "f/2.8", "50 mm". These tags' units are fixed, so no block is needed to say them.
fn spoken(tag: Tag, ratio: Ratio) -> String {
    let field = Field {
        tag,
        ifd_num: In::PRIMARY,
        value: Value::Rational(vec![exif::Rational {
            num: ratio.num,
            denom: ratio.denom,
        }]),
    };
    field.display_value().with_unit(()).to_string()
}

/// Text as the camera wrote it, without the spaces and NULs EXIF pads with; blank is
/// absent.
fn text(text: Option<&str>) -> Option<String> {
    let text = text?.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    (!text.is_empty()).then(|| text.to_string())
}

/// The EXIF orientation table: the turn a viewer applies to show the stored pixels
/// upright (the spec's "row 0" / "column 0" wording, spoken).
fn orientation(value: u32) -> Option<Orientation> {
    let spoken = match value {
        1 => "upright",
        2 => "mirrored horizontally",
        3 => "rotated 180°",
        4 => "mirrored vertically",
        5 => "mirrored horizontally and rotated 90° counterclockwise",
        6 => "rotated 90° clockwise",
        7 => "mirrored horizontally and rotated 90° clockwise",
        8 => "rotated 90° counterclockwise",
        _ => return None,
    };
    Some(Orientation { value, spoken })
}

fn gps(position: GpsPosition) -> GpsCoordinates {
    GpsCoordinates {
        latitude: Degrees::from_e6(position.latitude_e6),
        longitude: Degrees::from_e6(position.longitude_e6),
    }
}
