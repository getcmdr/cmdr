# cmdr-media-meta details

The design card is GitHub issue #657. This crate is its engine half: reading. Multi-Rename owns the cache, the loader,
and the grammar (`crates/cmdr-multi-rename/DETAILS.md` § Media fields); the sheet owns every word a user sees. Files are
read through it by the desktop host's `volume_loader` (`apps/desktop/src-tauri/src/multi_rename/DETAILS.md` § Host
answers), for the sheet and for the MCP `multi_rename` tool. The browser demo links the crate (its vocabulary, through
`cmdr-multi-rename`) but answers `ReadError::NotSupported` for every file.

- **Decision/Why: no `read` feature gating the readers off.** They compile for wasm32, and fat LTO drops them from the
  demo's module since nothing there calls them: gating them saved 866 bytes raw and nothing gzipped (measured,
  `crates/cmdr-demo/DETAILS.md` § The build).

## Why its own crate

Parsing EXIF, tags, and two container formats is self-contained and testable without the app. As a `crates/` member it
compiles and tests alone, `index-crate-isolation` keeps `tauri` out of it, and the app can't reach into its parsers.

## The fields

- `exif`: `taken` (Date), `camera`, `make`, `model`, `lens` (Text), `iso`, `focal` (whole mm), `width`, `height`,
  `orientation` (Number).
- `tag`: `title`, `artist`, `albumartist`, `album`, `genre`, `comment` (Text), `track`, `disc`, `year` (Number).
- `FieldKind` decides the formats a placeholder takes: dates the mask's date grammar, numbers a digit count, text the
  range grammar.
- `MediaField::parse` takes the exact name only (case matters, as in every placeholder).
- `exif.taken` covers videos too: a phone's videos sit beside its photos.
- `MediaFacts` also holds what no placeholder reads, for the agent's `inspect_file`
  (`crates/cmdr-tools/src/read/inspect/exif.rs` speaks them): `exposure_time`, `f_number`, and `focal_length` as the
  camera's own rationals (`Ratio`, zero dropped), and `gps` as whole micro-degrees (`GpsPosition`, both coordinates or
  none, signed by the `Ref`, a zero denominator or a value past the pole dropped). **Decision/Why**: integers keep
  `MediaFacts` `Eq`, and six decimals is what the rationals carry (about 11 cm). Multi-Rename never reads them: a new
  placeholder is a `MediaField`, the sheet's own vocabulary.

## Dates in names (`name_date.rs`)

`date_in_name` reads the date a camera, phone, or messaging app writes into a file name, for a caller that can read the
name but not the bytes (the agent's archive photo dates). A digit run is read whole: eight digits are `YYYYMMDD` (then
maybe `_` or `-` and six to nine digits, `HHMMSS` plus a phone's milliseconds: `IMG_20261128_143012`,
`PXL_20261128_143012345`), fourteen are `YYYYMMDDHHMMSS`, anything else is no compact date (a 13-digit Unix-millisecond
name is an id, not read). A dashed day is `YYYY-MM-DD`, then maybe ` `, `_`, `-`, `T`, or `at` and `HH.MM.SS` with `.`,
`:`, or `-` (`2026-11-28 14.30.12`, macOS's `Screenshot 2026-11-28 at 14.30.12`). Years outside 1970–2100 are no date.
**Decision/Why: a day is a `NameDate::Day`, never a midnight `Moment`.** WhatsApp's `IMG-20261128-WA0001` says the day
only, and a midnight timestamp would claim a time nobody wrote. A day whose time doesn't parse is still that day.

## Media kinds

`media_kind` splits `is_media_name`'s list into `Photo`, `Video`, and `Audio` by `format_of` (Matroska's `.mka` is
audio). The agent's archive photo dates take photos and videos and skip music.

## Which files are media

`is_media_name` goes by extension, in any case; a leading dot belongs to the name, as in the mask.

- Photos and camera RAW: the formats `crates/cmdr-image-formats` marks `exif` (`is_photo_extension`). That table is the
  one list of pictures every consumer reads; this crate keeps only audio and video (`AUDIO_VIDEO_EXTENSIONS`).
- Audio: mp3, m4a, m4b, flac, ogg, oga, opus, wav, aif, aiff, ape, wv, mpc, aac.
- Video: mp4, mov, m4v, 3gp, mkv, webm, mka.

**Decision**: a RAW gets the table's `exif` only with a reader that answers it, and every name `is_media_name` counts
has a reader in `format_of` (`every_media_extension_has_a_reader`, and
`a_picture_reads_as_a_photo_exactly_when_the_format_table_says_its_exif_is_read`). **Why**: a name counted as media but
unread would make the preview say "no date taken", a quiet lie. The TIFF-based ones (PEF, SRW, NRW, RWL, 3FR, FFF, SR2,
SRF, GPR, ERF, DCR, KDC, MEF) needed nothing but the name: the TIFF walk already read them (verified on one raw.pixls.us
sample each, 2026-12-16). Left out: CRW, MRW, X3F, and old compacts' `.raw` (their own containers, no reader), and IIQ
and MOS (they parse, but the samples gave no date, so they're unproven).

## Errors through `Read`

Parsers (`exif`, `lofty`) see only `Read + Seek`, so the block reader's typed refusals travel as `io::Error`:
`ReadError::into_io` wraps one in a private payload type, and `ReadError::from_io` downcasts it back. Any other
`io::Error` becomes `Io(text)`, whose text is for the log only. The round trip is typed, ❌ never a message match.
`lofty` wraps an `io::Error` in its own error, so `read.rs` looks through the whole source chain
(`ReadError::from_error`).

## The readers

`read_media` dispatches by extension (`read.rs` `format_of`); `read_media_from` is the loader's entry: a `BlockReader`
over the source, the cover-art pre-pass, then `read_media`. A field the file doesn't have is `None`; a file whose
container is broken is `Io` (the row says it can't read it); a refusal comes back as itself from every reader.

- **Photos** (`photo.rs`): by content, not extension. Our own walks find the EXIF block and `kamadak-exif` parses it
  (`read_raw`, continuing past damaged entries).
  - JPEG: segments up to `SOS`; `APP1 Exif\0\0` is the block, `SOFn` the size. PNG: chunks up to the first `IDAT`
    (`IHDR` size, `eXIf` block). WebP: RIFF chunks (`VP8X` canvas, `EXIF`, with or without `Exif\0\0`).
  - TIFF and TIFF-based RAW (DNG, CR2, NEF, ARW, ORF, RW2): the first 256 KiB as the block; a value pointing past it is
    skipped. ORF (`IIRO`, `IISR`, `MMOR`) and RW2 (`IIU\0`) differ from TIFF only in their magic, patched to `42`.
  - **Decision**: `read_media` gives an SR2 or MEF no size (by extension: `cmdr-image-formats`' `states_size`
    capability); the date, camera, and the rest stay. **Why**: each states only a thumbnail's size. The DSC-R1 SR2 marks
    IFD0 a preview but its EXIF `PixelXDimension` is the preview JPEG's 640×424; the Mamiya ZD MEF's IFD0 is a 144×192
    RGB thumbnail with `NewSubfileType` 0. The full image sits only in a SubIFD, at the sensor's size with its border
    (3984×2608 and 4016×5344), and a wrong size in a filename is worse than none. No content rule singles them out:
    preferring the largest full-size IFD, or IFD0's SubIFDs over IFD0, turns ARW (ILCE-7M3: EXIF 6000×4000, SubIFD
    6048×4024) and DNG (Leica M10's IFD0 is the raw, its SubIFDs previews) wrong (verified on one raw.pixls.us sample
    per TIFF-based format, plus Sony A100, A700, and A7 III ARWs, a Pentax K-1 PEF, and a Leica M10 DNG, 2026-12-17).
    `read_photo` (by content, for `inspect_file`, which shows no size) still reports the thumbnail's.
  - Canon CR3 (ISOBMFF, major brand `crx `): `moov`'s Canon `uuid` box (`85c0b687-820f-11e0-8111-f4ce462b6a48`) holds
    `CMT1` (IFD0: make, model, size) and `CMT2` (the EXIF IFD: date, lens, ISO) as separate TIFF blocks. Parsed apart,
    `CMT2`'s tags come out under IFD0's context, so an EXIF tag is looked up by its number there. Header boxes only;
    `mdat` is never read (one 64 KiB block on real files).
  - Fuji RAF: the header's big-endian offsets (preview at byte 84, its directory at 92). The preview JPEG's `APP1` is
    the EXIF, read by the JPEG walk; the size is the directory's cropped size (`0x0111`: height, width), since the
    preview's frame and the size its EXIF states are the preview's (EXIF says 4416×2944 on every Fuji sampled). Three or
    four 64 KiB blocks, the sensor data never.
  - JPEG XL in its container (`JXL ` signature box): top-level box headers, past the codestream (`jxlc`, `jxlp`). `Exif`
    holds a four-byte offset to the TIFF header, then the block. `cjxl` stores it Brotli-compressed as `brob` (its first
    four bytes name the inner box) by default: all three camera JPEGs transcoded by cjxl 0.7 came out that way
    (2026-12-16). Decoded with `brotli-decompressor`, the decoder `cmdr-archive` already ships, capped at 1 MiB out
    (`MAX_JXL_EXIF`), so a bomb reads as no EXIF. A bare codestream (`FF 0A`) has nowhere to keep EXIF: a photo with no
    fields. cjxl 0.7 drops EXIF when it re-encodes pixels (`-j 0`), so such files read empty too.
  - HEIF/HEIC/AVIF: `kamadak-exif`'s `read_from_container`, whose ISOBMFF walk seeks. AVIF needed only its name
    (verified on libavif's and nom-exif's EXIF samples and an avifenc'd camera JPEG, 2026-12-16).
  - Fields: `taken` from `DateTimeOriginal`, then `DateTimeDigitized`, then `DateTime`, the camera's wall time as
    written; blank or impossible dates are absent. `focal` rounds `FocalLength`; `orientation` only 1–8; zero ISO or
    size is absent. Size: the container's own (frame header, `IHDR`, `VP8X`) first, then `PixelXDimension`, then IFD0's
    `ImageWidth` unless `NewSubfileType` marks IFD0 a preview; none for an SR2 or MEF (above).
  - **Decision**: not `read_from_container` for JPEG, PNG, WebP, or TIFF. **Why**: it reads a JPEG's scan, a PNG's
    `IDAT`s, and a whole TIFF through to find the block (kamadak-exif 0.6.1 `jpeg.rs`, `png.rs`, `reader.rs`), so a
    photo without EXIF or any RAW would spend its whole 4 MiB budget and read as `TooLarge`.
- **Audio** (`read.rs`): `lofty`, type by content then extension, `read_properties(false)`, `read_cover_art(false)`. The
  primary tag answers first, other tags fill gaps (an ID3v1 beside an ID3v2). `year` is the tag date's year.
- **MP4 / MOV / M4V / 3GP** (`isobmff.rs`, then `lofty` for `ilst` tags): top-level box headers only, seeking past
  `mdat` (32- and 64-bit sizes, size 0 to the end, a `moof` ends the walk). `taken`: Apple's
  `com.apple.quicktime.creationdate` in `moov/meta` (`keys` + `ilst`) keeps the wall time as written, offset ignored;
  else `mvhd`'s creation time (seconds since 1904 UTC) on this machine's clock. `com.apple.quicktime.make` / `.model`
  fill `make` / `model`. A video `lofty` can't parse (a QuickTime file with no `ftyp`), or whose tags run past the byte
  budget (`TooLarge`), keeps its date; only `Cancelled` and `TimedOut` end the read. The other readers are single-pass:
  a refusal there has no earlier facts to keep (and keeping a half-walked MKV's `DateUTC` could hide the `DATE_RECORDED`
  its `Tags` would have given).
- **MKV / WebM / MKA** (`ebml.rs`): the EBML header, `Segment`, then its children in order up to the first `Cluster`;
  `SeekHead` targets (`Info`, `Tags`, further seek heads; at most 16 jumps) cover what sits past the clusters, which are
  never read. An unknown-size `Segment` runs to the end of the file; any other unknown size ends the walk.
  - `taken`: a `DATE_RECORDED` tag (wall time as written) first, else `Info`'s `DateUTC` (nanoseconds since 2001 UTC) on
    this machine's clock. `DateUTC` is often the muxing time (accepted for v1).
  - Tags: only those aimed at the whole file (a `Targets` with a track, edition, chapter, or attachment UID is skipped).
    `TITLE`, `ARTIST`, `GENRE`, `COMMENT` at the lowest level (30 track before 50 album; no `TargetTypeValue` is 50, as
    ffmpeg writes). `album` is `ALBUM`, else an album-level `TITLE` beside a track-level one; `albumartist` likewise.
    `track` is a track-level `PART_NUMBER`; `year` leads `DATE_RELEASED` or `DATE`.
- **Container clocks** (`clock.rs`): zero is "never set" and a year outside 1970–2199 is a wrong epoch or garbage, both
  absent. UTC → local goes through an injected `ToLocal` (`system_local` in production, a fixed offset in tests), so no
  test depends on the machine's zone.
- **Hostile input**: every walk caps its steps (4,096 boxes, elements, segments, or frames per level), sizes are checked
  and clamped to the parent, values over 1 MiB are skipped (`bytes.rs` `MAX_VALUE_BYTES`), and a value is allocated only
  as far as the file actually holds it. Tests cut fixtures at every length and feed hostile sizes.

## Cover art never travels (`holes.rs`)

`lofty` with `read_cover_art(false)` still reads cover art: an ID3v2 `APIC` frame is skipped by copying it into a sink,
and an MP4 `ilst` is read whole before its atoms are parsed (lofty 0.25.4 `id3::v2::frame::read`, `mp4::ilst::read`,
verified 2026-10-22). So `read_media_from` first maps them to holes:

- ID3v2.3 / 2.4 at the start of the file: each `APIC` frame's body, sizes read exactly as lofty reads them (plain in
  2.3, syncsafe in 2.4). ID3v2.2, a tag-wide unsynchronisation, or an extended header gets no holes: lofty and the walk
  could disagree on frame offsets, so lofty reads it all, within the budget.
- MP4 family: each `moov/udta/meta/ilst/covr/data` payload.
- FLAC `PICTURE` blocks need none: lofty seeks past them (`flac::block`). A Vorbis comment's embedded picture (Ogg,
  Opus) is read: it sits inside the comment packet.
- Tests (`holes_test.rs`): holes cover the picture exactly, lofty reads the tags around them, and a recording source
  under the real `BlockReader` proves a 3 MB cover is never fetched.

## The byte source

- `BlockReader` fetches 64 KiB blocks on demand and keeps the eight most recently used. A header walk is one or two
  round trips on a NAS, and a parser's back-and-forth between a header and a few boxes stays in the kept blocks.
- **Budget**: every fetched byte counts against `MAX_FETCHED_BYTES_PER_FILE` (4 MiB, 64 blocks); a fetch that would pass
  it is `TooLarge`. A kept block costs nothing to read again.
- **Holes** (`with_holes`, any order, overlaps merged) read as zeros and are never fetched: a block wholly inside one is
  never asked for, and a block that straddles one serves real bytes only up to the hole's start. Cover art is a hole, so
  an MP3 with a 3 MB cover costs its header blocks, not 3 MB.
- **Short answers** are asked again for the rest; an empty answer is the end of the file. A file that shrank since the
  listing ends where its bytes do, without an error.
- `VolumeByteSource::read_at` checks the cancel flag and the deadline before each round trip, so a closed sheet or a
  spent budget stops at the next block. The `read_range` runs detached under what's left of the deadline
  (`timeout_detached_within`): on a timeout the transfer finishes on its own, which keeps an MTP transaction whole.
  `VolumeError::NotSupported` maps to `ReadError::NotSupported`; any other volume error is logged there (marked, at
  debug) and becomes a pathless `Io`.
- **No fallback without positioned reads**: a volume whose `read_range` answers `NotSupported` makes the file
  `NotSupported` (unreadable). **Why**: every volume Multi-Rename opens on implements it (local `pread`, SMB, MTP
  `GetPartialObject64`, SFTP, ADB, S3 range GET, WebDAV, restic), and the sheet refuses archives, the `.git` portal, and
  restic snapshots before it opens, so a prefix-stream fallback would be dead code.
- Tests: `source_test.rs`, over a recording in-memory source, `InMemoryVolume`, and `cmdr_fs::testing::WedgedVolume`
  (never answers) for the timeout.

## Dependencies

- `kamadak-exif` 0.6.1 (as `exif`), the version the app already pins.
- `lofty` 0.25.4 (default features), MIT OR Apache-2.0, with `lofty_attr` 0.13.0 and `ogg_pager` 0.7.2 new to the graph;
  `cargo deny check` passes (verified 2026-10-22, crates.io and `cargo deny`; repo not archived, last push 2026-10-17).
- `serde` + `specta` (pinned `=2.0.0-rc.24`, as `cmdr-fs`): `MediaField` crosses IPC inside the app's row statuses.
- `tokio` (`rt`) for `Handle::block_on` in the byte source; `cmdr-fs` for `Volume`, `VolumeError`, and `Deadline`.

## Test fixtures

`test_fixtures.rs` builds every fixture in code (EXIF JPEGs via `kamadak-exif`'s writer, tagged audio via lofty, ISOBMFF
and EBML boxes byte by byte). The `testing` feature publishes it, the way `cmdr-archive` does, so the app's end-to-end
Multi-Rename test (`apps/desktop/src-tauri/src/multi_rename/media_real_test.rs`) writes real files the same way; only
dev-dependencies turn it on.

## The agent reads EXIF through this crate too

`crates/cmdr-tools/src/read/inspect/exif.rs` calls `read_photo` (by content, so a name-less temp reads) and only SHAPES
the model-facing strings (`1/250 s`, through `kamadak-exif`'s own display of a rebuilt field). **Decision/Why (#1924)**:
one EXIF reader, so "date taken" means the same thing to Multi-Rename and to the agent, and the agent gets the walks
that never read pixels, which a bounded prefix of a photo inside an archive needs (a prefix is a file that ends early:
what lies past it is not found).
