//! AI model download utilities with progress reporting and resume support.

use super::extract::{LLAMA_SERVER_BINARY, remove_dylibs};
use super::{DownloadProgress, ModelInfo};
use std::fs;
use std::io::Write;
use std::path::Path;

/// Downloads `url` into `dest`, resuming a partial file, and reports progress through
/// `on_progress` alone: the caller decides which event (if any) carries it, so one model's
/// download never drives another model's UI.
///
/// `expected_size` is the file's known full size. A `dest` already that big is complete (a
/// quit between the transfer and the install leaves one), so nothing is fetched; a server
/// answering a resume with 416 has nothing left to send either. Both return `Ok` and leave
/// the caller's verify to judge the bytes. A server that ignores `Range` and sends the
/// whole file (200) starts the file over rather than appending to it.
///
/// `is_cancelled` is polled per chunk, so the caller controls cancellation via its own state.
pub async fn download_file<F, P>(
    url: &str,
    dest: &Path,
    expected_size: u64,
    is_cancelled: F,
    on_progress: P,
) -> Result<(), String>
where
    F: Fn() -> bool,
    P: Fn(DownloadProgress),
{
    use futures_util::StreamExt;

    // Check for resume (existing partial file)
    let existing_size = dest.metadata().map(|m| m.len()).unwrap_or(0);
    if expected_size > 0 && existing_size >= expected_size {
        log::debug!("AI download: already complete ({existing_size} bytes)"); // allowed-pluralize-noun: a byte count, never 1
        return Ok(());
    }
    if existing_size > 0 {
        log::debug!("AI download: resuming from {} bytes", existing_size);
    }

    let client = cmdr_http::client_builder()
        .build()
        .map_err(|e| format!("Download failed: {e}"))?;
    let mut request = client.get(url);
    if existing_size > 0 {
        request = request.header("Range", format!("bytes={existing_size}-"));
    }

    let response = request.send().await.map_err(|e| format!("Download failed: {e}"))?;

    if existing_size > 0 && response.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
        log::debug!("AI download: the server has nothing past byte {existing_size}");
        return Ok(());
    }
    if !response.status().is_success() {
        return Err(format!("Download failed: HTTP {}", response.status()));
    }
    // Only a 206 continues the partial file; any other success is the whole body again.
    let resumed_from = if response.status() == reqwest::StatusCode::PARTIAL_CONTENT {
        existing_size
    } else {
        0
    };

    let total_bytes = response.content_length().map(|cl| cl + resumed_from).unwrap_or(0);

    let mut file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(resumed_from > 0)
        .truncate(resumed_from == 0)
        .open(dest)
        .map_err(|e| format!("Failed to open file: {e}"))?;

    let mut stream = response.bytes_stream();
    let mut downloaded = resumed_from;
    let start_time = std::time::Instant::now();
    let mut last_emit = std::time::Instant::now();

    while let Some(chunk) = stream.next().await {
        // Check cancel
        if is_cancelled() {
            return Err(String::from("Download cancelled"));
        }

        let chunk = chunk.map_err(|e| format!("Download error: {e}"))?;
        file.write_all(&chunk).map_err(|e| format!("Write error: {e}"))?;
        downloaded += chunk.len() as u64;

        // Emit progress at most every 200ms
        if last_emit.elapsed() >= std::time::Duration::from_millis(200) {
            let elapsed = start_time.elapsed().as_secs_f64();
            let speed = if elapsed > 0.0 {
                ((downloaded - resumed_from) as f64 / elapsed) as u64
            } else {
                0
            };
            let eta_seconds = total_bytes.saturating_sub(downloaded).checked_div(speed).unwrap_or(0);

            let progress = DownloadProgress {
                bytes_downloaded: downloaded,
                total_bytes,
                speed,
                eta_seconds,
            };
            on_progress(progress);
            last_emit = std::time::Instant::now();
        }
    }

    // Final progress emit
    on_progress(DownloadProgress {
        bytes_downloaded: downloaded,
        total_bytes: downloaded,
        speed: 0,
        eta_seconds: 0,
    });

    Ok(())
}

/// Cleans up partial download files (binary and model).
pub fn cleanup_partial(ai_dir: &Path, model: &ModelInfo) {
    let _ = fs::remove_file(ai_dir.join(LLAMA_SERVER_BINARY));
    let _ = fs::remove_file(ai_dir.join(model.filename));
    // Also remove any dylibs that were extracted
    remove_dylibs(ai_dir);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use wiremock::matchers::{header, method};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const BODY: &[u8] = b"0123456789abcdef";

    async fn fetch(server: &MockServer, dest: &Path) -> (Result<(), String>, Vec<DownloadProgress>) {
        let seen = Mutex::new(Vec::new());
        let url = format!("{}/model.zip", server.uri());
        let result = download_file(
            &url,
            dest,
            BODY.len() as u64,
            || false,
            |p| seen.lock().expect("test mutex: no other holder panics").push(p),
        )
        .await;
        (result, seen.into_inner().expect("test mutex: no other holder panics"))
    }

    /// The transfer reports progress through its caller's callback alone, so each model's
    /// download drives only its own UI (the CLIP upgrade once drove the local-AI section's).
    #[tokio::test]
    async fn a_fresh_download_writes_the_body_and_reports_through_the_callback() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(BODY))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().expect("temp dir");
        let dest = dir.path().join("model.zip");

        let (result, progress) = fetch(&server, &dest).await;

        assert_eq!(result, Ok(()));
        assert_eq!(fs::read(&dest).expect("downloaded"), BODY);
        assert_eq!(progress.last().map(|p| p.bytes_downloaded), Some(BODY.len() as u64));
    }

    /// Regression: an archive already complete on disk (a quit during install) asked for
    /// `bytes=<full>-`, got 416, and failed on every launch. It's done: no request at all.
    #[tokio::test]
    async fn a_file_already_at_full_size_is_done_without_a_request() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(416))
            .expect(0)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().expect("temp dir");
        let dest = dir.path().join("model.zip");
        fs::write(&dest, BODY).expect("seed");

        let (result, _) = fetch(&server, &dest).await;

        assert_eq!(result, Ok(()));
        assert_eq!(fs::read(&dest).expect("kept"), BODY);
    }

    /// A server answering 416 to a resume has nothing more to send: the file is complete as
    /// far as it knows, and the caller's verify decides.
    #[tokio::test]
    async fn a_416_to_a_resume_counts_as_downloaded() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(header("Range", "bytes=4-"))
            .respond_with(ResponseTemplate::new(416))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().expect("temp dir");
        let dest = dir.path().join("model.zip");
        fs::write(&dest, &BODY[..4]).expect("seed");

        let (result, _) = fetch(&server, &dest).await;

        assert_eq!(result, Ok(()));
    }

    /// A server that ignores the Range header sends the whole file with a 200; appending it to
    /// the partial one would corrupt the archive, so it starts over.
    #[tokio::test]
    async fn a_200_to_a_resume_rewrites_the_file() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(BODY))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().expect("temp dir");
        let dest = dir.path().join("model.zip");
        fs::write(&dest, &BODY[..4]).expect("seed");

        let (result, _) = fetch(&server, &dest).await;

        assert_eq!(result, Ok(()));
        assert_eq!(fs::read(&dest).expect("downloaded"), BODY);
    }
}
