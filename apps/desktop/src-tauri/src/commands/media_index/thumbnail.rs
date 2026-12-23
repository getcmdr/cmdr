//! The picture tiles' thumbnails (the search-results grid, the bulk rename review): mint and drop
//! `cmdr-media://` tokens through the EXISTING viewer preview scheme (media_index Decision 5,
//! never a media_index-produced thumbnail file).
//!
//! ❗ Nobody asked to open these files, so a tile never makes a cloud provider download one
//! (getcmdr/cmdr#2157): every read goes through `cmdr_fs::cloud_files::read_on_device`, here to
//! classify the file and again in the scheme handler when the tile loads its picture.

use std::io::Read as _;
use std::sync::Arc;

use cmdr_fs::cloud_files::{DeviceFiles, NotRead, SystemFiles, read_on_device};
use serde::{Deserialize, Serialize};

use crate::file_viewer::app_viewer;
use crate::file_viewer::content_kind::{CLASSIFY_HEAD_LEN, ViewerContentKind, classify_viewer_content, media_mime};
use crate::file_viewer::media::{MediaEntry, MediaSource, MediaTokens};

/// What a picture tile can show for a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ImageThumbnail {
    /// The picture, at the `cmdr-media://` URL this token names.
    Picture {
        /// The token to build the URL from, and to drop when the tile goes.
        token: String,
    },
    /// The file's bytes are only in the cloud, so the tile shows its type icon with the cloud
    /// badge instead of downloading it.
    OnlineOnly,
    /// Nothing to show: not a picture, unreadable, or nothing could tell where its bytes are.
    NoPicture,
}

/// Mint a `cmdr-media://` token so a picture tile can render an image through the
/// EXISTING viewer preview scheme (media_index Decision 5 — reuse the preview path, never
/// a media_index-produced thumbnail file). Answers why there's none when there's nothing
/// to show, and never downloads a file that's only in the cloud.
///
/// Token lifetime is the CALLER's here: a viewer session drops its token at the
/// window-close choke point, but a tile has none, so the frontend MUST drop every
/// token via [`media_index_drop_thumbnail_tokens`] when it re-renders or closes, or the
/// token map leaks path mappings. Runs off the IPC thread (a small header read + magic-
/// byte classification).
#[tauri::command]
#[specta::specta]
pub async fn media_index_thumbnail_token(path: String) -> Result<ImageThumbnail, String> {
    tauri::async_runtime::spawn_blocking(move || image_thumbnail(&path, app_viewer().tokens(), Arc::new(SystemFiles)))
        .await
        .map_err(|e| format!("thumbnail token task panicked: {e}"))
}

/// Drop `cmdr-media://` tokens the grid minted via [`media_index_thumbnail_token`], once
/// they're no longer displayed. Idempotent; an unknown token is a no-op. Sync + trivial
/// (a map removal per token), so it needn't hop off the IPC thread.
#[tauri::command]
#[specta::specta]
pub fn media_index_drop_thumbnail_tokens(tokens: Vec<String>) {
    for token in &tokens {
        app_viewer().tokens().drop_token(token);
    }
}

/// Classify the file at `path` by magic bytes, read through `files`, and mint a token in `tokens`
/// for an image. The token carries `files` too, so the picture's own read keeps the same promise.
/// Local-only: enrichment covers local volumes, so classification trusts the local extension
/// fast-path the viewer uses.
fn image_thumbnail(path: &str, tokens: &MediaTokens, files: Arc<dyn DeviceFiles>) -> ImageThumbnail {
    // A path with no native form is no local file: nothing to classify.
    let Ok(native) = crate::commands::wire_path::native(path) else {
        return ImageThumbnail::NoPicture;
    };
    let head = read_on_device(files.as_ref(), &native, |file| {
        let mut head = Vec::with_capacity(CLASSIFY_HEAD_LEN);
        file.take(CLASSIFY_HEAD_LEN as u64).read_to_end(&mut head)?;
        Ok(head)
    });
    let head = match head {
        Ok(head) => head,
        Err(NotRead::OnlineOnly) => return ImageThumbnail::OnlineOnly,
        Err(NotRead::Unknown | NotRead::Failed(_)) => return ImageThumbnail::NoPicture,
    };
    let kind = classify_viewer_content(&head, native.extension().and_then(|e| e.to_str()));
    if kind != ViewerContentKind::Image {
        return ImageThumbnail::NoPicture;
    }
    let mime = media_mime(&head, kind)
        .unwrap_or("application/octet-stream")
        .to_string();
    let entry = MediaEntry {
        canonical_path: native,
        kind,
        mime,
    };
    ImageThumbnail::Picture {
        token: tokens.mint(MediaSource::OnDevice { entry, files }),
    }
}

#[cfg(test)]
#[path = "thumbnail_test.rs"]
mod tests;
