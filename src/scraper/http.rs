//! Shared HTTP client: timeouts, User-Agent, status checking, a response size
//! cap, redirects restricted to supported stores, and a minimum delay between
//! requests (requests never run concurrently).

use std::sync::Once;
use std::time::Duration;

use reqwest::{Client, Url, redirect};
use tokio::sync::Mutex;
use tokio::time::{Instant, sleep};

use super::common::detect_url;
use super::error::ScrapeError;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Minimum time between the start of two requests.
const MIN_REQUEST_INTERVAL: Duration = Duration::from_millis(1000);
const MAX_REDIRECTS: usize = 5;
/// Total time allowed for one program download.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);
pub const MAX_PAGE_BYTES: usize = 8 * 1024 * 1024;

/// GitHub release downloads are served from github.com and redirect to its CDN.
fn is_github_download_host(url: &Url) -> bool {
    url.host_str()
        .is_some_and(|host| host == "github.com" || host.ends_with(".githubusercontent.com"))
}

/// A downloaded game page. The fields are read by the store extractors added in later stages.
#[derive(Clone, Debug)]
pub struct FetchedPage {
    /// URL after redirects.
    pub final_url: Url,
    pub body: String,
    /// Extra documents a store scraper fetched alongside the main one
    /// (for example Steam's review summary), looked up by name.
    pub related: Vec<RelatedDocument>,
}

/// A named supplementary document fetched for a game page.
#[derive(Clone, Debug)]
pub struct RelatedDocument {
    pub name: &'static str,
    pub body: String,
}

impl FetchedPage {
    /// Body of the related document called `name`, if it was fetched.
    pub fn related_body(&self, name: &str) -> Option<&str> {
        self.related
            .iter()
            .find(|d| d.name == name)
            .map(|d| d.body.as_str())
    }
}

pub struct HttpClient {
    client: Client,
    min_interval: Duration,
    last_request: Mutex<Option<Instant>>,
}

fn install_crypto_provider() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        // ring is used instead of aws-lc-rs because it builds on Windows without
        // extra tools; it lacks post-quantum key exchange, which is not needed here.
        // Err only means another provider was already installed, which is fine.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

impl HttpClient {
    pub fn new() -> Result<Self, ScrapeError> {
        Self::with_min_interval(MIN_REQUEST_INTERVAL)
    }

    pub fn with_min_interval(min_interval: Duration) -> Result<Self, ScrapeError> {
        install_crypto_provider();
        // Only follow redirects that stay on the same host or go to a supported store.
        let redirects = redirect::Policy::custom(|attempt| {
            let same_host = attempt
                .previous()
                .last()
                .is_some_and(|from| from.host_str() == attempt.url().host_str());
            if attempt.previous().len() >= MAX_REDIRECTS {
                attempt.error("too many redirects")
            } else if same_host
                || detect_url(attempt.url().as_str()).store().is_some()
                || is_github_download_host(attempt.url())
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        });
        let client = Client::builder()
            .user_agent(concat!(
                "GameScraper/",
                env!("CARGO_PKG_VERSION"),
                " (desktop app; fetches one game page at a time)"
            ))
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .redirect(redirects)
            .build()
            .map_err(|e| ScrapeError::Setup(e.to_string()))?;
        Ok(Self {
            client,
            min_interval,
            last_request: Mutex::new(None),
        })
    }

    /// Waits until the minimum interval since the previous request has passed.
    /// The lock is held while sleeping, which also serialises requests.
    async fn throttle(&self, interval: Duration) {
        let mut last = self.last_request.lock().await;
        if let Some(previous) = *last {
            let elapsed = previous.elapsed();
            if elapsed < interval {
                sleep(interval - elapsed).await;
            }
        }
        *last = Some(Instant::now());
    }

    /// Downloads a file to `dest` (through `dest` + `.part`, so a failed download
    /// never leaves a half-written file under the final name).
    pub async fn get_file(
        &self,
        url: &Url,
        dest: &std::path::Path,
        max_bytes: u64,
    ) -> Result<(), ScrapeError> {
        self.throttle(self.min_interval).await;
        let mut response = self
            .client
            .get(url.clone())
            .timeout(DOWNLOAD_TIMEOUT)
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            return Err(ScrapeError::HttpStatus {
                status: status.as_u16(),
                url: url.to_string(),
            });
        }
        let too_large = ScrapeError::ResponseTooLarge {
            limit_bytes: usize::try_from(max_bytes).unwrap_or(usize::MAX),
        };
        if response.content_length().is_some_and(|len| len > max_bytes) {
            return Err(too_large);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if (bytes.len() + chunk.len()) as u64 > max_bytes {
                return Err(too_large);
            }
            bytes.extend_from_slice(&chunk);
        }
        let mut partial = dest.as_os_str().to_owned();
        partial.push(".part");
        let partial = std::path::PathBuf::from(partial);
        let io_error = |action: &str, path: &std::path::Path, e: std::io::Error| {
            ScrapeError::Io(format!("could not {action} {}: {e}", path.display()))
        };
        tokio::fs::write(&partial, &bytes)
            .await
            .map_err(|e| io_error("write", &partial, e))?;
        if let Err(e) = tokio::fs::rename(&partial, dest).await {
            let _ = tokio::fs::remove_file(&partial).await;
            return Err(io_error("save", dest, e));
        }
        Ok(())
    }

    /// Fetches a public page as text. Non-2xx statuses are errors.
    pub async fn get_page(&self, url: &Url) -> Result<FetchedPage, ScrapeError> {
        self.throttle(self.min_interval).await;
        let mut response = self.client.get(url.clone()).send().await?;

        let status = response.status();
        if !status.is_success() {
            return Err(ScrapeError::HttpStatus {
                status: status.as_u16(),
                url: url.to_string(),
            });
        }
        let too_large = ScrapeError::ResponseTooLarge {
            limit_bytes: MAX_PAGE_BYTES,
        };
        if response
            .content_length()
            .is_some_and(|len| len > MAX_PAGE_BYTES as u64)
        {
            return Err(too_large);
        }

        let final_url = response.url().clone();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if bytes.len() + chunk.len() > MAX_PAGE_BYTES {
                return Err(too_large);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(FetchedPage {
            final_url,
            body: String::from_utf8_lossy(&bytes).into_owned(),
            related: Vec::new(),
        })
    }
}

/// Limits for one image download.
#[derive(Clone, Debug)]
pub struct ImageLimits {
    pub max_bytes: usize,
    /// Total time allowed for one image, connection and body included.
    pub timeout: Duration,
    /// Minimum time between the start of two image requests.
    pub min_interval: Duration,
}

impl Default for ImageLimits {
    fn default() -> Self {
        Self {
            max_bytes: 15 * 1024 * 1024,
            timeout: Duration::from_secs(30),
            min_interval: Duration::from_millis(300),
        }
    }
}

/// A downloaded file whose content has not been validated yet.
#[derive(Debug)]
pub struct ImageResponse {
    pub bytes: Vec<u8>,
}

/// Whether a `Content-Type` header can belong to an image. A missing header
/// and generic binary types are allowed (some CDNs send them); the bytes are
/// checked separately.
fn is_image_content_type(content_type: Option<&str>) -> bool {
    let Some(value) = content_type else {
        return true;
    };
    let main = value
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    (main.starts_with("image/") && main != "image/svg+xml")
        || main == "application/octet-stream"
        || main == "binary/octet-stream"
}

/// Like [`is_image_content_type`], but video types are allowed too.
fn is_media_content_type(content_type: Option<&str>) -> bool {
    is_image_content_type(content_type)
        || content_type.is_some_and(|v| v.trim().to_ascii_lowercase().starts_with("video/"))
}

impl HttpClient {
    /// Downloads a file that should be an image, enforcing the limits and
    /// refusing responses that announce a non-image type (such as an HTML page).
    pub async fn get_image(
        &self,
        url: &Url,
        limits: &ImageLimits,
    ) -> Result<ImageResponse, ScrapeError> {
        self.fetch_file(url, limits, is_image_content_type, "an image")
            .await
    }

    /// Like [`get_image`](Self::get_image), but videos are accepted as well.
    pub async fn get_media(
        &self,
        url: &Url,
        limits: &ImageLimits,
    ) -> Result<ImageResponse, ScrapeError> {
        self.fetch_file(url, limits, is_media_content_type, "an image or video")
            .await
    }

    async fn fetch_file(
        &self,
        url: &Url,
        limits: &ImageLimits,
        accepts: fn(Option<&str>) -> bool,
        expected: &str,
    ) -> Result<ImageResponse, ScrapeError> {
        self.throttle(limits.min_interval).await;
        let mut response = self
            .client
            .get(url.clone())
            .timeout(limits.timeout)
            .send()
            .await?;

        let status = response.status();
        if !status.is_success() {
            return Err(ScrapeError::HttpStatus {
                status: status.as_u16(),
                url: url.to_string(),
            });
        }
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        if !accepts(content_type.as_deref()) {
            return Err(ScrapeError::InvalidImage(format!(
                "the server sent {} instead of {expected}",
                content_type.as_deref().unwrap_or("unknown data")
            )));
        }
        let too_large = ScrapeError::ResponseTooLarge {
            limit_bytes: limits.max_bytes,
        };
        if response
            .content_length()
            .is_some_and(|len| len > limits.max_bytes as u64)
        {
            return Err(too_large);
        }

        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if bytes.len() + chunk.len() > limits.max_bytes {
                return Err(too_large);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(ImageResponse { bytes })
    }
}

#[cfg(test)]
mod image_type_tests {
    use super::{is_image_content_type as ok, is_media_content_type as media};

    #[test]
    fn accepts_images_and_generic_binary_but_not_pages() {
        assert!(ok(Some("image/png")));
        assert!(ok(Some("IMAGE/JPEG; charset=binary")));
        assert!(ok(Some("application/octet-stream")));
        assert!(ok(None));
        assert!(!ok(Some("text/html; charset=utf-8")));
        assert!(!ok(Some("application/json")));
        assert!(!ok(Some("image/svg+xml")));
        assert!(!ok(Some("")));
    }

    #[test]
    fn media_also_accepts_video() {
        assert!(media(Some("video/mp4")));
        assert!(media(Some("image/avif")));
        assert!(!ok(Some("video/webm")));
        assert!(!media(Some("text/html")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn throttle_enforces_minimum_interval() {
        let client = HttpClient::with_min_interval(Duration::from_millis(120)).unwrap();
        let start = Instant::now();
        let interval = client.min_interval;
        client.throttle(interval).await;
        client.throttle(interval).await;
        client.throttle(interval).await;
        assert!(
            start.elapsed() >= Duration::from_millis(240),
            "{:?}",
            start.elapsed()
        );
    }

    #[tokio::test]
    async fn invalid_scheme_is_a_network_error_not_a_panic() {
        let client = HttpClient::with_min_interval(Duration::ZERO).unwrap();
        let url = Url::parse("ftp://store.steampowered.com/app/1").unwrap();
        assert!(client.get_page(&url).await.is_err());
    }
}
