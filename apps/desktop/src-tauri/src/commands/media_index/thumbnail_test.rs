//! A tile never downloads a file (getcmdr/cmdr#2157), over a stand-in that says where the bytes
//! are and fails the test when a file whose bytes aren't here is opened: only a cloud provider can
//! make a real stub.

use std::io::{self, Cursor};
use std::path::Path;
use std::sync::Mutex;

use cmdr_fs::cloud_files::{BytesPlace, DeviceFile};

use super::*;
use crate::file_viewer::media_serve::{MediaAnswer, serve_entry};
use crate::test_support::{TestDir, native_app_path};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nthe rest of a picture";

struct Bytes(Cursor<&'static [u8]>);

impl io::Read for Bytes {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl io::Seek for Bytes {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}

impl DeviceFile for Bytes {
    fn size(&self) -> io::Result<u64> {
        Ok(self.0.get_ref().len() as u64)
    }
}

/// A folder of one picture, whose provider can move its bytes to the cloud.
struct CloudFolder(Mutex<BytesPlace>);

impl CloudFolder {
    fn holding(place: BytesPlace) -> Arc<Self> {
        Arc::new(Self(Mutex::new(place)))
    }

    fn now(&self, place: BytesPlace) {
        *self.0.lock().expect("the place") = place;
    }
}

impl DeviceFiles for CloudFolder {
    fn place_of(&self, _path: &Path) -> BytesPlace {
        *self.0.lock().expect("the place")
    }

    fn open(&self, path: &Path) -> io::Result<Box<dyn DeviceFile>> {
        assert_eq!(
            self.place_of(path),
            BytesPlace::OnDevice,
            "opened a file whose bytes aren't here, which downloads it"
        );
        Ok(Box::new(Bytes(Cursor::new(PNG))))
    }
}

/// The app text a tile names `path` by.
fn app_text(path: impl AsRef<Path>) -> String {
    native_app_path(path).wire().into_owned()
}

/// A path the stand-in answers for. Nothing is ever there.
fn photo() -> String {
    app_text(TestDir::new("thumbnail-stand-in").join("photo.png"))
}

/// What the scheme handler answers for `token`'s picture.
fn request(tokens: &MediaTokens, token: &str) -> MediaAnswer {
    match tokens.resolve_token(token).expect("the token resolves") {
        MediaSource::OnDevice { entry, files } => serve_entry(&entry, Some(files.as_ref()), None),
        _ => panic!("a tile's token may only serve bytes that are on the device"),
    }
}

fn picture(thumbnail: ImageThumbnail) -> String {
    match thumbnail {
        ImageThumbnail::Picture { token } => token,
        other => panic!("no picture: {other:?}"),
    }
}

#[test]
fn a_photo_only_in_the_cloud_is_never_opened_and_says_so() {
    let tokens = MediaTokens::new();
    let files = CloudFolder::holding(BytesPlace::OnlineOnly);
    assert_eq!(image_thumbnail(&photo(), &tokens, files), ImageThumbnail::OnlineOnly);
}

#[test]
fn a_photo_nothing_can_tell_about_is_never_opened_and_claims_no_cloud() {
    let tokens = MediaTokens::new();
    let files = CloudFolder::holding(BytesPlace::Unknown);
    assert_eq!(image_thumbnail(&photo(), &tokens, files), ImageThumbnail::NoPicture);
}

#[test]
fn a_photo_on_the_disk_shows_its_picture() {
    let tokens = MediaTokens::new();
    let files = CloudFolder::holding(BytesPlace::OnDevice);
    let token = picture(image_thumbnail(&photo(), &tokens, files));
    let MediaAnswer::Body { mime, body, .. } = request(&tokens, &token) else {
        panic!("the picture serves");
    };
    assert_eq!((mime.as_str(), body.as_slice()), ("image/png", PNG));
}

/// A tile loads its picture when it scrolls into view, so the provider can free the file between
/// the mint and the load. The load then opens nothing, and asking again names the reason.
#[test]
fn a_photo_freed_after_its_tile_was_made_is_not_downloaded_by_the_load() {
    let tokens = MediaTokens::new();
    let files = CloudFolder::holding(BytesPlace::OnDevice);
    let token = picture(image_thumbnail(
        &photo(),
        &tokens,
        Arc::clone(&files) as Arc<dyn DeviceFiles>,
    ));

    files.now(BytesPlace::OnlineOnly);
    assert_eq!(request(&tokens, &token), MediaAnswer::NotFound);
    assert_eq!(image_thumbnail(&photo(), &tokens, files), ImageThumbnail::OnlineOnly);
}

#[test]
fn a_real_file_is_a_picture_by_its_bytes_not_its_name() {
    let dir = TestDir::new("thumbnail-real");
    let (picture_file, text_file) = (dir.join("photo.png"), dir.join("notes.png"));
    std::fs::write(&picture_file, PNG).expect("a picture");
    std::fs::write(&text_file, "not a picture").expect("a text");
    let tokens = MediaTokens::new();
    let of = |path| image_thumbnail(&app_text(path), &tokens, Arc::new(SystemFiles));

    let token = picture(of(picture_file));
    assert!(matches!(request(&tokens, &token), MediaAnswer::Body { body, .. } if body == PNG));
    assert_eq!(of(text_file), ImageThumbnail::NoPicture);
    assert_eq!(of(dir.join("gone.png")), ImageThumbnail::NoPicture);
}
