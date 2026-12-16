use std::fmt;

use super::common::UrlError;

/// Everything that can go wrong during a scrape, with user-readable messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScrapeError {
    InvalidUrl(UrlError),
    /// The HTTP client or background runtime could not be created.
    Setup(String),
    Timeout,
    /// The store has no public data for this game (removed, unreleased or region-locked).
    GameUnavailable(String),
    /// The game needs an age confirmation, which this app never works around.
    AgeRestricted,
    /// The store answered with an age check, login or verification page instead of data.
    AccessRestricted,
    Network(String),
    HttpStatus {
        status: u16,
        url: String,
    },
    ResponseTooLarge {
        limit_bytes: usize,
    },
    /// A downloaded file is not a valid image (wrong type, HTML page, damaged data).
    InvalidImage(String),
    /// Creating folders or writing files failed.
    Io(String),
    /// Raised by store extractors (added in later stages) when a page has an unexpected layout.
    #[allow(dead_code)]
    Extraction(String),
    /// The user cancelled the run.
    Cancelled,
}

impl fmt::Display for ScrapeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScrapeError::InvalidUrl(e) => write!(f, "{e}"),
            ScrapeError::Cancelled => write!(f, "Cancelled."),
            ScrapeError::Setup(msg) => write!(f, "Could not start the scraper: {msg}"),
            ScrapeError::Timeout => write!(
                f,
                "The request timed out. Check your connection and try again."
            ),
            ScrapeError::Network(msg) => write!(f, "Network error: {msg}"),
            ScrapeError::GameUnavailable(msg) => write!(f, "{msg}"),
            ScrapeError::AgeRestricted => write!(
                f,
                "This game is age-restricted. Game Scraper does not access content behind age gates."
            ),
            ScrapeError::AccessRestricted => write!(
                f,
                "The store asked for age confirmation, a login or a verification check. \
                 Game Scraper does not bypass those."
            ),
            ScrapeError::HttpStatus { status: 429, .. } => {
                write!(
                    f,
                    "The store is rate limiting requests (HTTP 429). Wait a few minutes and try again."
                )
            }
            ScrapeError::HttpStatus { status, url } => {
                if (300..400).contains(status) {
                    write!(
                        f,
                        "The page redirected somewhere that cannot be scraped (HTTP {status}): {url}"
                    )
                } else {
                    write!(f, "The store responded with HTTP {status} for {url}")
                }
            }
            ScrapeError::ResponseTooLarge { limit_bytes } => {
                write!(
                    f,
                    "The response is larger than the {} MB limit.",
                    limit_bytes / (1024 * 1024)
                )
            }
            ScrapeError::InvalidImage(msg) => write!(f, "Not a valid image: {msg}"),
            ScrapeError::Io(msg) => write!(f, "File error: {msg}"),
            ScrapeError::Extraction(msg) => write!(f, "Could not read the game page: {msg}"),
        }
    }
}

impl std::error::Error for ScrapeError {}

impl From<UrlError> for ScrapeError {
    fn from(e: UrlError) -> Self {
        ScrapeError::InvalidUrl(e)
    }
}

impl From<reqwest::Error> for ScrapeError {
    fn from(e: reqwest::Error) -> Self {
        if e.is_timeout() {
            ScrapeError::Timeout
        } else {
            // Include the underlying causes (DNS, TLS, proxy...) so the message is actionable.
            let mut causes = String::new();
            let mut source = std::error::Error::source(&e);
            while let Some(cause) = source {
                causes.push_str(": ");
                causes.push_str(&cause.to_string());
                source = cause.source();
            }
            ScrapeError::Network(format!("{}{causes}", e.without_url()))
        }
    }
}
