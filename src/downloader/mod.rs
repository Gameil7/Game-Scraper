//! Screenshot downloading, shared by all stores.
//!
//! Images are fetched one at a time through the shared rate-limited client,
//! validated by content, and saved as `Screenshots/01.jpg`, `02.png`, ...
//! File names are generated here and never derived from URLs, so a URL can
//! not influence where a file is written. A failed image is reported and
//! skipped; it never fails the whole scrape. Nothing is ever deleted or
//! overwritten: the `Screenshots` folder must not exist yet.

mod image;

#[cfg(test)]
pub use image::samples as image_samples;

use std::path::{Component, Path, PathBuf};

use reqwest::Url;

use crate::events::{EventSender, ScrapeEvent};
use crate::scraper::error::ScrapeError;
use crate::scraper::http::{HttpClient, ImageLimits};

pub const SCREENSHOT_DIR: &str = "Screenshots";

/// A screenshot that could not be saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenshotFailure {
    /// 1-based position among the unique screenshots.
    pub index: usize,
    pub url: String,
    pub reason: String,
}

/// What a download run produced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DownloadOutcome {
    /// Number of unique screenshots that were attempted.
    pub total: usize,
    pub saved: Vec<PathBuf>,
    pub failures: Vec<ScreenshotFailure>,
    /// The saved cover image, if the game has one and it could be downloaded.
    pub cover: Option<PathBuf>,
    /// Why the cover could not be saved (a game without a cover is not a failure).
    pub cover_failure: Option<String>,
    /// Developer media saved as `dev_img_<n>.<ext>` (`[dev_img_<n>]` in the text).
    pub dev_media: Vec<PathBuf>,
    /// Developer media that could not be saved, as `#<n> <reason>`.
    pub dev_media_failures: Vec<String>,
}

/// Removes duplicates (ignoring `#fragments`) and keeps the original order.
pub fn unique_urls(urls: &[Url]) -> Vec<Url> {
    let mut unique: Vec<Url> = Vec::new();
    for url in urls {
        let mut url = url.clone();
        url.set_fragment(None);
        if !unique.contains(&url) {
            unique.push(url);
        }
    }
    unique
}

/// Only plain web URLs are fetched: no `file:`, `data:`, `ftp:` or embedded credentials.
fn check_url(url: &Url) -> Result<(), ScrapeError> {
    let web = matches!(url.scheme(), "http" | "https") && url.has_host();
    if !web || !url.username().is_empty() || url.password().is_some() {
        return Err(ScrapeError::InvalidImage(
            "unsupported screenshot URL".into(),
        ));
    }
    Ok(())
}

/// The game folder must not climb out of its parent with `..`.
fn check_game_dir(dir: &Path) -> Result<(), ScrapeError> {
    if dir.components().any(|c| c == Component::ParentDir) {
        return Err(ScrapeError::Io(format!(
            "unsafe output folder: {}",
            dir.display()
        )));
    }
    Ok(())
}

fn io_error(action: &str, path: &Path, error: std::io::Error) -> ScrapeError {
    ScrapeError::Io(format!("could not {action} {}: {error}", path.display()))
}

async fn download_one(
    http: &HttpClient,
    url: &Url,
    folder: &Path,
    number: usize,
    width: usize,
    limits: &ImageLimits,
) -> Result<PathBuf, ScrapeError> {
    check_url(url)?;
    let response = http.get_image(url, limits).await?;
    let format = image::validate(&response.bytes).map_err(ScrapeError::InvalidImage)?;

    let name = format!("{number:0width$}.{}", format.extension());
    let target = folder.join(&name);
    // Write under a temporary name so a failure never leaves a half-written image.
    let partial = folder.join(format!("{name}.part"));
    if let Err(e) = tokio::fs::write(&partial, &response.bytes).await {
        return Err(io_error("write", &partial, e));
    }
    if let Err(e) = tokio::fs::rename(&partial, &target).await {
        // Best effort: the rename error below is the one worth reporting.
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(io_error("save", &target, e));
    }
    Ok(target)
}

/// Base name of the cover image (`cover.jpg`, ...), saved in the screenshots folder.
pub const COVER_NAME: &str = "cover";

/// Base name of developer media (`dev_img_1.avif`, ...), saved in the screenshots folder.
pub const DEV_MEDIA_PREFIX: &str = "dev_img_";

/// Downloads one file to `<game_dir>/Screenshots/<stem>.<ext>` (the folder is
/// created if there were none). Existing files are never overwritten.
async fn save_media(
    http: &HttpClient,
    url: &Url,
    game_dir: &Path,
    stem: &str,
    limits: &ImageLimits,
    allow_video: bool,
) -> Result<PathBuf, ScrapeError> {
    check_game_dir(game_dir)?;
    check_url(url)?;
    let (response, format) = if allow_video {
        let response = http.get_media(url, limits).await?;
        let format = image::validate_media(&response.bytes).map_err(ScrapeError::InvalidImage)?;
        (response, format)
    } else {
        let response = http.get_image(url, limits).await?;
        let format = image::validate(&response.bytes).map_err(ScrapeError::InvalidImage)?;
        (response, format)
    };
    let name = format!("{stem}.{}", format.extension());
    let folder = game_dir.join(SCREENSHOT_DIR);
    match tokio::fs::create_dir(&folder).await {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && folder.is_dir() => {}
        Err(e) => return Err(io_error("create", &folder, e)),
    }
    let target = folder.join(&name);
    if target.exists() {
        return Err(ScrapeError::Io(format!(
            "{} already exists",
            target.display()
        )));
    }
    let partial = folder.join(format!("{name}.part"));
    if let Err(e) = tokio::fs::write(&partial, &response.bytes).await {
        return Err(io_error("write", &partial, e));
    }
    if let Err(e) = tokio::fs::rename(&partial, &target).await {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(io_error("save", &target, e));
    }
    Ok(target)
}

/// Downloads the cover image to `<game_dir>/Screenshots/cover.<ext>`, next to
/// the screenshots, and records the result in `outcome`. A failure is kept in
/// the outcome (and shown in the info file's status) but never fails the scrape.
pub async fn download_cover(
    http: &HttpClient,
    url: Option<&Url>,
    game_dir: &Path,
    limits: &ImageLimits,
    outcome: &mut DownloadOutcome,
) {
    let Some(url) = url else { return };
    match save_media(http, url, game_dir, COVER_NAME, limits, false).await {
        Ok(path) => outcome.cover = Some(path),
        Err(error) => outcome.cover_failure = Some(error.to_string()),
    }
}

/// Downloads the images, GIFs and videos of a store description as
/// `Screenshots/dev_img_<n>.<ext>`, where `n` is the 1-based position in `urls`
/// (the number in the text's `[dev_img_<n>]` placeholder). Videos get larger
/// size and time limits. Failures are collected in `outcome`, never fatal.
pub async fn download_dev_media(
    http: &HttpClient,
    urls: &[Url],
    game_dir: &Path,
    limits: &ImageLimits,
    outcome: &mut DownloadOutcome,
    events: &EventSender,
) {
    if urls.is_empty() {
        return;
    }
    let total = urls.len();
    events.send(ScrapeEvent::DownloadingDevMedia { total });
    let limits = ImageLimits {
        max_bytes: limits.max_bytes.saturating_mul(4),
        timeout: limits.timeout.saturating_mul(4),
        min_interval: limits.min_interval,
    };
    for (i, url) in urls.iter().enumerate() {
        let number = i + 1;
        let stem = format!("{DEV_MEDIA_PREFIX}{number}");
        events.send(ScrapeEvent::DevMediaStarted {
            index: number,
            total,
        });
        match save_media(http, url, game_dir, &stem, &limits, true).await {
            Ok(path) => {
                outcome.dev_media.push(path);
                events.send(ScrapeEvent::DevMediaDownloaded {
                    downloaded: outcome.dev_media.len(),
                    total,
                });
            }
            Err(error) => {
                outcome
                    .dev_media_failures
                    .push(format!("#{number} {error}"));
                events.send(ScrapeEvent::DevMediaFailed {
                    failed: outcome.dev_media_failures.len(),
                    total,
                });
            }
        }
    }
}

/// Downloads `urls` into a new `<game_dir>/Screenshots` folder, reporting progress as events.
///
/// Returns `Err` only when the folder itself cannot be prepared; individual
/// image failures are reported through [`ScrapeEvent::ScreenshotFailed`] and
/// collected in the outcome.
pub async fn download_screenshots(
    http: &HttpClient,
    urls: &[Url],
    game_dir: &Path,
    limits: &ImageLimits,
    events: &EventSender,
) -> Result<DownloadOutcome, ScrapeError> {
    check_game_dir(game_dir)?;
    let urls = unique_urls(urls);
    let total = urls.len();
    events.send(ScrapeEvent::DownloadingScreenshots { total });

    let mut outcome = DownloadOutcome {
        total,
        ..Default::default()
    };
    if total == 0 {
        return Ok(outcome);
    }

    let folder = game_dir.join(SCREENSHOT_DIR);
    // `create_dir` (not `create_dir_all`) fails if the folder already exists, so
    // existing files are never overwritten or mixed with new screenshots.
    tokio::fs::create_dir(&folder)
        .await
        .map_err(|e| io_error("create", &folder, e))?;

    let width = total.to_string().len().max(2);
    for (i, url) in urls.iter().enumerate() {
        let index = i + 1;
        events.send(ScrapeEvent::ScreenshotStarted { index, total });
        // Files are numbered by how many were saved, so there are no gaps.
        let number = outcome.saved.len() + 1;
        match download_one(http, url, &folder, number, width, limits).await {
            Ok(path) => {
                outcome.saved.push(path);
                events.send(ScrapeEvent::ScreenshotDownloaded {
                    downloaded: outcome.saved.len(),
                    total,
                });
            }
            Err(error) => {
                outcome.failures.push(ScreenshotFailure {
                    index,
                    url: url.to_string(),
                    reason: error.to_string(),
                });
                events.send(ScrapeEvent::ScreenshotFailed {
                    index,
                    failed: outcome.failures.len(),
                    total,
                    reason: error.to_string(),
                });
            }
        }
    }
    events.send(ScrapeEvent::ScreenshotsFinished {
        downloaded: outcome.saved.len(),
        failed: outcome.failures.len(),
        total,
    });
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::events::{EventReceiver, channel};
    use crate::test_util::{TempDir, TestServer};

    fn http() -> HttpClient {
        HttpClient::with_min_interval(Duration::ZERO).unwrap()
    }

    fn limits() -> ImageLimits {
        ImageLimits {
            max_bytes: 1000,
            timeout: Duration::from_millis(400),
            min_interval: Duration::ZERO,
        }
    }

    async fn run(
        urls: &[Url],
        dir: &Path,
    ) -> (Result<DownloadOutcome, ScrapeError>, Vec<ScrapeEvent>) {
        let (tx, mut rx): (_, EventReceiver) = channel();
        let result = download_screenshots(&http(), urls, dir, &limits(), &tx).await;
        drop(tx);
        let mut events = Vec::new();
        while let Some(e) = rx.recv().await {
            events.push(e);
        }
        (result, events)
    }

    fn files_in(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .map(|d| {
                d.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    #[tokio::test]
    async fn downloads_every_format_with_sequential_names_and_real_extensions() {
        let server = TestServer::start().await;
        let dir = TempDir::new();
        let urls = [
            server.url("/a.png"),
            server.url("/b.jpg"),
            server.url("/c.gif"),
            server.url("/d.webp"),
            server.url("/octet.png"),
        ];
        let (result, events) = run(&urls, dir.path()).await;
        let outcome = result.unwrap();

        assert_eq!(
            (outcome.total, outcome.saved.len(), outcome.failures.len()),
            (5, 5, 0)
        );
        let folder = dir.path().join("Screenshots");
        assert_eq!(
            files_in(&folder),
            ["01.png", "02.jpg", "03.gif", "04.webp", "05.png"]
        );
        assert_eq!(
            std::fs::read(folder.join("02.jpg")).unwrap(),
            crate::downloader::image::samples::jpeg()
        );

        assert_eq!(
            events.first(),
            Some(&ScrapeEvent::DownloadingScreenshots { total: 5 })
        );
        assert!(events.contains(&ScrapeEvent::ScreenshotStarted { index: 3, total: 5 }));
        assert!(events.contains(&ScrapeEvent::ScreenshotDownloaded {
            downloaded: 3,
            total: 5
        }));
        assert_eq!(
            events.last(),
            Some(&ScrapeEvent::ScreenshotsFinished {
                downloaded: 5,
                failed: 0,
                total: 5
            })
        );
    }

    #[tokio::test]
    async fn dev_media_is_saved_by_placeholder_number_including_avif_and_video() {
        let server = TestServer::start().await;
        let dir = TempDir::new();
        let urls = [
            server.url("/e.avif"),
            server.url("/missing.png"),
            server.url("/v.mp4"),
            server.url("/c.gif"),
        ];
        let mut outcome = DownloadOutcome::default();
        let (tx, _rx) = channel();
        download_dev_media(&http(), &urls, dir.path(), &limits(), &mut outcome, &tx).await;

        assert_eq!(
            files_in(&dir.path().join("Screenshots")),
            ["dev_img_1.avif", "dev_img_3.mp4", "dev_img_4.gif"]
        );
        assert_eq!(outcome.dev_media.len(), 3);
        assert_eq!(outcome.dev_media_failures.len(), 1);
        assert!(outcome.dev_media_failures[0].starts_with("#2 "));
    }

    #[tokio::test]
    async fn screenshots_still_reject_video() {
        let server = TestServer::start().await;
        let dir = TempDir::new();
        let (result, _) = run(&[server.url("/v.mp4")], dir.path()).await;
        assert_eq!(result.unwrap().saved.len(), 0);
    }

    #[tokio::test]
    async fn duplicate_urls_are_downloaded_once() {
        let server = TestServer::start().await;
        let dir = TempDir::new();
        let mut with_fragment = server.url("/a.png");
        with_fragment.set_fragment(Some("again"));
        let urls = [
            server.url("/a.png"),
            server.url("/a.png"),
            with_fragment,
            server.url("/b.jpg"),
        ];
        let (result, events) = run(&urls, dir.path()).await;

        assert_eq!(result.unwrap().total, 2);
        assert_eq!(server.hits("/a.png"), 1);
        assert_eq!(
            files_in(&dir.path().join("Screenshots")),
            ["01.png", "02.jpg"]
        );
        assert_eq!(events[0], ScrapeEvent::DownloadingScreenshots { total: 2 });
    }

    #[tokio::test]
    async fn invalid_urls_fail_without_network_access_and_the_rest_continue() {
        let server = TestServer::start().await;
        let dir = TempDir::new();
        let bad = [
            "ftp://example.com/a.png",
            "file:///etc/passwd",
            "data:image/png;base64,AAAA",
            "http://user:pw@127.0.0.1/a.png",
        ];
        let mut urls: Vec<Url> = bad.iter().map(|u| Url::parse(u).unwrap()).collect();
        urls.push(server.url("/a.png"));
        let (result, events) = run(&urls, dir.path()).await;
        let outcome = result.unwrap();

        assert_eq!(outcome.failures.len(), 4);
        assert!(
            outcome
                .failures
                .iter()
                .all(|f| f.reason.contains("unsupported screenshot URL"))
        );
        assert_eq!(outcome.saved.len(), 1);
        assert_eq!(files_in(&dir.path().join("Screenshots")), ["01.png"]);
        assert_eq!(
            events.last(),
            Some(&ScrapeEvent::ScreenshotsFinished {
                downloaded: 1,
                failed: 4,
                total: 5
            })
        );
    }

    #[tokio::test]
    async fn invalid_image_responses_are_rejected_and_nothing_is_saved_for_them() {
        let server = TestServer::start().await;
        let dir = TempDir::new();
        let paths = ["/page.html", "/fake.png", "/empty.png", "/cut.png"];
        let urls: Vec<Url> = paths.iter().map(|p| server.url(p)).collect();
        let (result, _) = run(&urls, dir.path()).await;
        let outcome = result.unwrap();

        assert_eq!(outcome.saved.len(), 0);
        let reasons: Vec<&str> = outcome.failures.iter().map(|f| f.reason.as_str()).collect();
        assert!(reasons[0].contains("text/html"), "{reasons:?}");
        assert!(reasons[1].contains("not a PNG"), "{reasons:?}");
        assert!(reasons[2].contains("empty"), "{reasons:?}");
        assert!(reasons[3].contains("incomplete"), "{reasons:?}");
        assert!(
            files_in(&dir.path().join("Screenshots")).is_empty(),
            "no HTML or partial files are kept"
        );
    }

    #[tokio::test]
    async fn failed_downloads_do_not_stop_the_others_and_numbering_has_no_gaps() {
        let server = TestServer::start().await;
        let dir = TempDir::new();
        let urls = [
            server.url("/a.png"),
            server.url("/missing"),       // 404
            server.url("/big.png"),       // over the size limit
            server.url("/truncated.png"), // connection closed early
            server.url("/slow.png"),      // times out
            server.url("/b.jpg"),
        ];
        let (result, events) = run(&urls, dir.path()).await;
        let outcome = result.unwrap();

        assert_eq!((outcome.saved.len(), outcome.failures.len()), (2, 4));
        assert_eq!(
            files_in(&dir.path().join("Screenshots")),
            ["01.png", "02.jpg"]
        );
        let reason = |i: usize| outcome.failures[i].reason.clone();
        assert!(reason(0).contains("404"), "{}", reason(0));
        assert!(reason(1).contains("larger"), "{}", reason(1));
        assert!(!reason(2).is_empty());
        assert!(reason(3).contains("timed out"), "{}", reason(3));
        assert_eq!(outcome.failures[0].index, 2);

        assert!(events.contains(&ScrapeEvent::ScreenshotFailed {
            index: 2,
            failed: 1,
            total: 6,
            reason: reason(0)
        }));
        assert_eq!(
            events.last(),
            Some(&ScrapeEvent::ScreenshotsFinished {
                downloaded: 2,
                failed: 4,
                total: 6
            })
        );
    }

    #[tokio::test]
    async fn unreachable_hosts_are_failures_not_crashes() {
        let dir = TempDir::new();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            drop(stream);
        });
        let urls = [Url::parse(&format!("http://{addr}/a.png")).unwrap()];
        let (result, _) = run(&urls, dir.path()).await;
        let outcome = result.unwrap();
        assert_eq!((outcome.saved.len(), outcome.failures.len()), (0, 1));
    }

    #[tokio::test]
    async fn redirects_stay_on_the_same_host() {
        let server = TestServer::start().await;
        let dir = TempDir::new();
        let urls = [server.url("/redirect"), server.url("/redirect-away")];
        let (result, _) = run(&urls, dir.path()).await;
        let outcome = result.unwrap();
        assert_eq!(outcome.saved.len(), 1, "same-host redirect is followed");
        assert_eq!(outcome.failures.len(), 1);
        assert!(
            outcome.failures[0].reason.contains("redirected"),
            "{}",
            outcome.failures[0].reason
        );
        assert_eq!(
            server.hits("/a.png"),
            1,
            "the cross-host redirect was not followed"
        );
    }

    #[tokio::test]
    async fn no_urls_means_no_folder_and_a_skipped_step() {
        let dir = TempDir::new();
        let (result, events) = run(&[], dir.path()).await;
        assert_eq!(result.unwrap(), DownloadOutcome::default());
        assert_eq!(events, [ScrapeEvent::DownloadingScreenshots { total: 0 }]);
        assert!(!dir.path().join("Screenshots").exists());
    }

    #[tokio::test]
    async fn an_existing_screenshots_folder_is_never_touched() {
        let server = TestServer::start().await;
        let dir = TempDir::new();
        let folder = dir.path().join("Screenshots");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("01.png"), b"precious").unwrap();
        let (result, _) = run(&[server.url("/a.png")], dir.path()).await;
        assert!(matches!(result, Err(ScrapeError::Io(msg)) if msg.contains("could not create")));
        assert_eq!(std::fs::read(folder.join("01.png")).unwrap(), b"precious");
        assert_eq!(server.hits("/a.png"), 0, "nothing was downloaded");
    }

    #[tokio::test]
    async fn file_names_never_come_from_urls() {
        let server = TestServer::start().await;
        let dir = TempDir::new();
        let hostile = Url::parse(&format!(
            "http://127.0.0.1:{}/..%2F..%2Fevil.png?name=../../x",
            server.url("/").port().unwrap()
        ))
        .unwrap();
        let (result, _) = run(&[hostile], dir.path()).await;
        result.unwrap();
        let parent = dir.path().parent().unwrap();
        assert!(!parent.join("evil.png").exists());
        for name in files_in(&dir.path().join("Screenshots")) {
            assert!(name.len() == 6 && name.starts_with("01."), "{name}");
        }
        assert!(files_in(dir.path()) == ["Screenshots"]);
    }

    #[tokio::test]
    async fn parent_directory_components_in_the_output_folder_are_refused() {
        let server = TestServer::start().await;
        let dir = TempDir::new();
        let unsafe_dir = dir.path().join("..").join("escape");
        let (result, events) = run(&[server.url("/a.png")], &unsafe_dir).await;
        assert!(matches!(result, Err(ScrapeError::Io(_))));
        assert!(events.is_empty());
        assert_eq!(server.hits("/a.png"), 0);
    }

    #[tokio::test]
    async fn an_unwritable_destination_is_a_clear_error() {
        let server = TestServer::start().await;
        let dir = TempDir::new();
        // A file where the game folder should be makes `create_dir` fail.
        let blocker = dir.path().join("blocked");
        std::fs::write(&blocker, b"x").unwrap();
        let (result, _) = run(&[server.url("/a.png")], &blocker).await;
        assert!(matches!(result, Err(ScrapeError::Io(msg)) if msg.contains("could not create")));
    }

    #[test]
    fn unique_urls_keeps_order() {
        let u = |s: &str| Url::parse(s).unwrap();
        let out = unique_urls(&[
            u("https://a/1"),
            u("https://a/2"),
            u("https://a/1#x"),
            u("https://a/1"),
        ]);
        assert_eq!(out, [u("https://a/1"), u("https://a/2")]);
    }

    #[tokio::test]
    async fn the_cover_is_saved_next_to_the_info_file_and_failures_are_recorded() {
        let server = TestServer::start().await;
        let http = HttpClient::new().unwrap();
        let dir = TempDir::new();
        let limits = ImageLimits::default();

        let mut outcome = DownloadOutcome::default();
        download_cover(
            &http,
            Some(&server.url("/a.png")),
            dir.path(),
            &limits,
            &mut outcome,
        )
        .await;
        assert_eq!(
            outcome.cover.as_deref(),
            Some(dir.path().join("Screenshots/cover.png").as_path())
        );
        assert!(outcome.cover_failure.is_none());

        let mut again = DownloadOutcome::default();
        download_cover(
            &http,
            Some(&server.url("/a.png")),
            dir.path(),
            &limits,
            &mut again,
        )
        .await;
        assert!(again.cover.is_none() && again.cover_failure.is_some());

        let other = TempDir::new();
        let mut missing = DownloadOutcome::default();
        download_cover(
            &http,
            Some(&server.url("/missing")),
            other.path(),
            &limits,
            &mut missing,
        )
        .await;
        assert!(missing.cover.is_none() && missing.cover_failure.is_some());
        assert!(std::fs::read_dir(other.path()).unwrap().next().is_none());

        let mut none = DownloadOutcome::default();
        download_cover(&http, None, other.path(), &limits, &mut none).await;
        assert_eq!(
            none,
            DownloadOutcome::default(),
            "no cover is not a failure"
        );
    }
}
