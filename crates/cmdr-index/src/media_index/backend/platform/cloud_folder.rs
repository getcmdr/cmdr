//! A cloud folder for tests: files whose bytes come and go, and an engine that reads them.
//!
//! Only a cloud provider can make an online-only file, so [`CloudFolder`] stands in for the disk. It
//! **fails the test on any open of a photo whose bytes aren't here**, since on a real one that open
//! is what downloads it.

use std::collections::HashMap;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cmdr_fs::cloud_files::{BytesPlace, DeviceFile, DeviceFiles};
use cmdr_fs::ignore_poison::IgnorePoison;

use super::local_read::read_local_image;
use crate::media_index::backend::fake::FakeVisionBackend;
use crate::media_index::backend::{Analysis, ImageInput, MediaAnalysis, OcrResult, VisionBackend, VisionError};

/// Where each photo's bytes are. A path nobody placed is on the device.
#[derive(Default)]
pub(crate) struct CloudFolder {
    places: Mutex<HashMap<String, BytesPlace>>,
    /// Path to how many more asks find its bytes here before the provider frees them.
    freeing: Mutex<HashMap<String, usize>>,
    asked: AtomicUsize,
    opened: Mutex<Vec<String>>,
    reads: Arc<AtomicUsize>,
}

impl CloudFolder {
    /// What every photo in the folder holds.
    pub(crate) const PICTURE: &'static [u8] = b"picture";

    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Places the photo at `path`.
    pub(crate) fn with(self, path: &str, place: BytesPlace) -> Self {
        self.set(path, place);
        self
    }

    /// The provider frees `path` once its place was asked for `asks` times.
    pub(crate) fn freed_after(self, asks: usize, path: &str) -> Self {
        self.freeing.lock_ignore_poison().insert(path.to_string(), asks);
        self
    }

    /// Moves the photo's bytes, as "Download" and "Remove Download" do.
    pub(crate) fn set(&self, path: &str, place: BytesPlace) {
        self.places.lock_ignore_poison().insert(path.to_string(), place);
    }

    /// The photos opened so far, in order.
    pub(crate) fn opened(&self) -> Vec<String> {
        self.opened.lock_ignore_poison().clone()
    }

    /// How many opened photos had their bytes read.
    pub(crate) fn reads(&self) -> usize {
        self.reads.load(Ordering::Acquire)
    }

    /// How often anything asked where a photo's bytes are.
    pub(crate) fn asked(&self) -> usize {
        self.asked.load(Ordering::Acquire)
    }

    fn place(&self, path: &str) -> BytesPlace {
        self.places
            .lock_ignore_poison()
            .get(path)
            .copied()
            .unwrap_or(BytesPlace::OnDevice)
    }
}

impl DeviceFiles for CloudFolder {
    fn place_of(&self, path: &Path) -> BytesPlace {
        let path = path.to_string_lossy();
        self.asked.fetch_add(1, Ordering::AcqRel);
        if let Some(left) = self.freeing.lock_ignore_poison().get_mut(path.as_ref()) {
            if *left == 0 {
                return BytesPlace::OnlineOnly;
            }
            *left -= 1;
        }
        self.place(&path)
    }

    fn open(&self, path: &Path) -> io::Result<Box<dyn DeviceFile>> {
        let path = path.to_string_lossy().into_owned();
        assert_eq!(
            self.place(&path),
            BytesPlace::OnDevice,
            "opened '{path}', whose bytes aren't here: that downloads it"
        );
        self.opened.lock_ignore_poison().push(path);
        Ok(Box::new(OpenPhoto {
            bytes: Cursor::new(Self::PICTURE),
            read: Some(Arc::clone(&self.reads)),
        }))
    }
}

/// An open photo that counts itself once anything reads it.
struct OpenPhoto {
    bytes: Cursor<&'static [u8]>,
    read: Option<Arc<AtomicUsize>>,
}

impl DeviceFile for OpenPhoto {
    fn size(&self) -> io::Result<u64> {
        Ok(self.bytes.get_ref().len() as u64)
    }
}

impl Read for OpenPhoto {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(reads) = self.read.take() {
            reads.fetch_add(1, Ordering::AcqRel);
        }
        self.bytes.read(buf)
    }
}

impl Seek for OpenPhoto {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.bytes.seek(to)
    }
}

/// An engine that reads each photo itself, as the real one does, and then answers what the fake would.
pub(crate) struct ReadingBackend {
    files: Arc<CloudFolder>,
    engine: FakeVisionBackend,
}

impl ReadingBackend {
    pub(crate) fn over(files: Arc<CloudFolder>) -> Self {
        Self {
            files,
            engine: FakeVisionBackend::new(),
        }
    }

    /// The same engine after an OS upgrade, whose new models re-analyze every photo.
    pub(crate) fn upgraded(files: Arc<CloudFolder>) -> Self {
        Self {
            files,
            engine: FakeVisionBackend::new().with_engine_version("fake-vision-2"),
        }
    }

    fn read(&self, input: &ImageInput) -> Result<(), VisionError> {
        assert!(input.bytes.is_none(), "a local photo is read by the engine");
        read_local_image(self.files.as_ref(), &input.path).map(drop)
    }
}

impl VisionBackend for ReadingBackend {
    fn engine_version(&self) -> String {
        self.engine.engine_version()
    }

    fn taxonomy_version(&self) -> String {
        self.engine.taxonomy_version()
    }

    fn ocr(&self, input: &ImageInput) -> Result<OcrResult, VisionError> {
        self.read(input)?;
        self.engine.ocr(input)
    }

    fn analyze(&self, input: &ImageInput) -> Result<Analysis, VisionError> {
        self.read(input)?;
        self.engine.analyze(input)
    }

    fn analyze_media(
        &self,
        input: &ImageInput,
        want_vision: bool,
        clip_stamp: Option<&str>,
    ) -> Result<MediaAnalysis, VisionError> {
        self.read(input)?;
        self.engine.analyze_media(input, want_vision, clip_stamp)
    }
}
