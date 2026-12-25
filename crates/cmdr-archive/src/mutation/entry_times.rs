//! A new zip entry's date, written the way ZIP tools read it: the MS-DOS field in local time, and
//! the exact second beside it.

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use zip::write::{FullFileOptions, SimpleFileOptions};

/// Info-ZIP's extended-timestamp extra field ("UT"): a flags byte, then the
/// times it names as Unix seconds.
const EXTENDED_TIMESTAMP_ID: u16 = 0x5455;

/// Stamps `modified` on a NEW entry's write options the way ZIP tools read it,
/// twice over:
///
/// - the header's MS-DOS date and time, decomposed in LOCAL time. The format
///   carries no zone and every tool (`unzip -l`, Finder, Explorer) shows the
///   field as local wall-clock time, so a UTC decompose reads hours off. It has
///   2-second granularity and a 1980-2107 range; outside that range it stays at
///   the format's zero, 1980-01-01.
/// - the extended-timestamp extra field, the exact UTC second. Tools prefer it
///   over the DOS field, and so does our own reader (`rc-zip`), which is what
///   keeps a written mtime stable across the write-then-reparse round trip in
///   any time zone. Written when the time fits the field's signed 32 bits
///   (1970 to 2038), which is what Info-ZIP reads it as.
///
/// Every entry Cmdr writes goes through here, the fresh-ZIP producer included.
/// ❗ Without it a `zip` entry says 1980-01-01: the crate's own "now" default
/// needs its `time` feature, which this workspace doesn't enable.
pub fn with_entry_mtime(
    options: SimpleFileOptions,
    modified: std::time::SystemTime,
) -> FullFileOptions<'static, 'static> {
    with_entry_mtime_in(options, modified, &TimeZone::system())
}

/// [`with_entry_mtime`] with the zone that stands for "local" spelled out, so a
/// test doesn't depend on the machine's.
pub(super) fn with_entry_mtime_in(
    options: SimpleFileOptions,
    modified: std::time::SystemTime,
    local_zone: &TimeZone,
) -> FullFileOptions<'static, 'static> {
    let mut options = options.into_full_options();
    // Past year 9999 (an SMB FILETIME reaches 30,828) is outside both fields' ranges.
    let Ok(instant) = Timestamp::try_from(modified) else {
        return options;
    };
    if let Some(dos_time) = dos_date_time(local_zone.to_datetime(instant)) {
        options = options.last_modified_time(dos_time);
    }
    if let Ok(seconds) = i32::try_from(instant.as_second())
        && seconds >= 0
    {
        const MODIFIED_PRESENT: u8 = 1;
        let mut field = [MODIFIED_PRESENT; 5];
        field[1..].copy_from_slice(&seconds.to_le_bytes());
        // `false`: into the local header, which `zip` repeats in the central directory.
        if let Err(error) = options.add_extra_field(EXTENDED_TIMESTAMP_ID, field, false) {
            log::warn!(target: "archive_mutator", "Couldn't attach a ZIP entry's exact timestamp: {error}");
        }
    }
    options
}

/// `modified` as an MS-DOS date and time in `local_zone`, or `None` outside its
/// range (or past year 9999).
pub(super) fn local_dos_date_time(modified: std::time::SystemTime, local_zone: &TimeZone) -> Option<zip::DateTime> {
    dos_date_time(local_zone.to_datetime(Timestamp::try_from(modified).ok()?))
}

/// `local` as an MS-DOS date and time, or `None` outside its 1980–2107 range.
fn dos_date_time(local: DateTime) -> Option<zip::DateTime> {
    zip::DateTime::from_date_and_time(
        u16::try_from(local.year()).ok()?,
        u8::try_from(local.month()).ok()?,
        u8::try_from(local.day()).ok()?,
        u8::try_from(local.hour()).ok()?,
        u8::try_from(local.minute()).ok()?,
        u8::try_from(local.second()).ok()?,
    )
    .ok()
}
