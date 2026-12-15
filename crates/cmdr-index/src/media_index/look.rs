//! Looking at a few images ON DEMAND, outside the index: the OCR text and Vision tags a pass
//! would store, computed now for one path and stored nowhere.
//!
//! It exists for a host that needs what an image shows while image indexing is off (Ask Cmdr
//! sorting a Downloads folder). It reuses the indexing pipeline's own engine, so the answer is
//! the same content a pass would write, and it never writes: nothing the user hasn't opted into
//! lands in `media.db`.
//!
//! Each [`ImageLook`] owns ONE backend (its own Vision thread), so a look never feeds the
//! scheduler's backends and is never called concurrently with them (`backend/CLAUDE.md`). A
//! host holds one per batch and drops it after: the thread ends with it.

use std::path::Path;
use std::sync::Arc;

use super::backend::{ImageInput, VisionBackend};
use super::network::config;
use super::predicate::MediaKind;
use super::read::{ImageFacts, ImageTag};

/// An on-demand look at images, through this platform's image engine. See the module docs.
pub struct ImageLook {
    backend: Arc<dyn VisionBackend>,
}

impl ImageLook {
    /// A look through this platform's engine, or `None` where there is none (a shipped
    /// Windows or Linux build): the same answer that decides whether the scheduler starts.
    pub fn on_this_platform() -> Option<Self> {
        super::scheduler::platform_backends().map(|(backend, _)| Self { backend })
    }

    /// A look through `backend`, for tests.
    #[cfg(test)]
    fn with_backend(backend: Arc<dyn VisionBackend>) -> Self {
        Self { backend }
    }

    /// What the image at `native` shows: its recognized text and tags, with `indexed: true` meaning "the
    /// analysis ran" (`ocr_text: None` when the image holds no text). Blocking: it decodes
    /// the image, so run it off any async thread and under the caller's own deadline.
    ///
    /// `None` when there's nothing to tell: not a format the index enriches, under a folder the
    /// user excluded from image search, or gone, unreadable, or undecodable. The caller owns
    /// the sensitive-content gate; this owns the exclusion, like every read of the index.
    pub fn look(&self, native: &Path) -> Option<ImageFacts> {
        // The engine and the exclusions both key on the path as text; a name that isn't UTF-8
        // can't be matched against either, so it isn't looked at.
        let path = native.to_str()?;
        let enriches = native
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(MediaKind::enriches_extension);
        if !enriches || config::is_excluded(path) {
            return None;
        }
        let input = ImageInput {
            path: path.to_string(),
            kind: MediaKind::Image,
            bytes: None,
        };
        match self.backend.analyze(&input) {
            Ok(analysis) => Some(ImageFacts {
                path: path.to_string(),
                indexed: true,
                ocr_text: Some(analysis.ocr.text).filter(|text| !text.is_empty()),
                tags: analysis
                    .tags
                    .into_iter()
                    .map(|tag| ImageTag {
                        label: tag.label,
                        score: tag.score,
                    })
                    .collect(),
            }),
            Err(e) => {
                log::debug!(
                    target: "media_index",
                    "on-demand look at {} found nothing: {e}",
                    cmdr_fs::log_private::LogPrivate::file_path(path)
                );
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media_index::backend::Tag;
    use crate::media_index::backend::fake::FakeVisionBackend;

    fn look_with(fake: FakeVisionBackend) -> ImageLook {
        ImageLook::with_backend(Arc::new(fake))
    }

    #[test]
    fn a_look_answers_the_text_and_tags_a_pass_would_store() {
        let fake = FakeVisionBackend::new()
            .with_text("/pics/receipt.jpg", "TOTAL 42")
            .with_tags(
                "/pics/receipt.jpg",
                vec![Tag {
                    label: "document".into(),
                    score: 0.8,
                }],
            );
        let facts = look_with(fake)
            .look(Path::new("/pics/receipt.jpg"))
            .expect("an image the engine read");
        assert!(facts.indexed);
        assert_eq!(facts.ocr_text.as_deref(), Some("TOTAL 42"));
        assert_eq!(facts.tags[0].label, "document");
    }

    #[test]
    fn an_image_with_no_text_answers_none_for_the_text() {
        let fake = FakeVisionBackend::new().with_text("/pics/sky.png", "");
        let facts = look_with(fake).look(Path::new("/pics/sky.png")).expect("analyzed");
        assert_eq!(facts.ocr_text, None);
    }

    #[test]
    fn a_file_the_index_doesnt_enrich_is_never_decoded() {
        let look = look_with(FakeVisionBackend::new());
        for path in [
            Path::new("/docs/report.pdf"),
            Path::new("/movies/clip.mov"),
            Path::new("/no-extension"),
        ] {
            assert_eq!(look.look(path), None, "{}", path.display());
        }
    }

    /// The user's exclusion holds with indexing off too: its OCR text never reaches a host.
    /// nextest runs each test in its own process, so the global config can't leak.
    #[test]
    fn an_image_under_an_excluded_folder_is_never_looked_at() {
        config::set_excluded_folder("/pics/private", true);
        let look = look_with(FakeVisionBackend::new());
        assert_eq!(look.look(Path::new("/pics/private/scan.jpg")), None);
        assert!(look.look(Path::new("/pics/public/scan.jpg")).is_some());
        config::set_excluded_folder("/pics/private", false);
    }

    /// The real engine, end to end: the platform's look reads the committed OCR fixture.
    #[cfg(target_os = "macos")]
    #[test]
    fn real_platform_look_reads_the_fixture_text() {
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src/media_index/backend/test-fixtures/ocr-sample.png");
        let look = ImageLook::on_this_platform().expect("macOS has an image engine");
        let facts = look.look(&fixture).expect("the fixture decodes");
        let text = facts.ocr_text.expect("the fixture holds text").to_uppercase();
        assert!(text.contains("CMDR"), "read: {text}");
    }

    #[test]
    fn an_undecodable_or_vanished_image_answers_none() {
        let fake = FakeVisionBackend::new()
            .failing_for("/pics/broken.jpg")
            .missing_for("/pics/gone.jpg");
        let look = look_with(fake);
        assert_eq!(look.look(Path::new("/pics/broken.jpg")), None);
        assert_eq!(look.look(Path::new("/pics/gone.jpg")), None);
    }
}
