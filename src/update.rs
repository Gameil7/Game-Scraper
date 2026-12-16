//! Update check: reads a small text file whose second line is the latest
//! released version and compares it with the running version.

use std::cmp::Ordering;

use crate::app::APP_VERSION;
use crate::scraper::{self, ScrapeError};

/// Public text file announcing the latest version (second line).
pub const VERSION_URL: &str = "https://pastebin.com/raw/gr6uqpih";

/// Page opened when the user clicks "update available".
/// TODO(owner): set to your repository's latest-release page.
pub const RELEASES_URL: &str = "https://github.com/OWNER/game-scraper/releases/latest";

/// A parsed `major.minor[.patch[.build]]` version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version(Vec<u64>);

impl Version {
    /// Accepts 1-4 dot-separated numbers, with an optional leading `v`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_prefix(['v', 'V']).unwrap_or(text);
        let parts: Vec<u64> = text
            .split('.')
            .map(|part| {
                if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                part.parse().ok()
            })
            .collect::<Option<_>>()?;
        (1..=4).contains(&parts.len()).then_some(Self(parts))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        // Missing trailing parts count as zero, so 1.0 == 1.0.0.
        let len = self.0.len().max(other.0.len());
        (0..len)
            .map(|i| {
                let a = self.0.get(i).copied().unwrap_or(0);
                let b = other.0.get(i).copied().unwrap_or(0);
                a.cmp(&b)
            })
            .find(|ordering| ordering.is_ne())
            .unwrap_or(Ordering::Equal)
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts: Vec<String> = self.0.iter().map(u64::to_string).collect();
        f.write_str(&parts.join("."))
    }
}

/// Result of a completed check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateStatus {
    UpToDate,
    Available { version: String },
}

/// Reads the version from the second line of the downloaded text.
pub fn parse_latest(text: &str) -> Result<Version, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let line = text
        .lines()
        .nth(1)
        .ok_or("the version file has no second line")?;
    Version::parse(line).ok_or_else(|| format!("\"{}\" is not a version number", line.trim()))
}

/// Compares the latest version with the running one. A different, newer
/// version means an update; an older one (a development build) does not.
pub fn compare(current: &str, latest: &Version) -> Result<UpdateStatus, String> {
    let current =
        Version::parse(current).ok_or_else(|| format!("unreadable app version \"{current}\""))?;
    Ok(if *latest > current {
        UpdateStatus::Available {
            version: latest.to_string(),
        }
    } else {
        UpdateStatus::UpToDate
    })
}

/// Checks for a newer version. This is the single place to swap in a GitHub
/// releases lookup later; the UI only depends on its result.
pub async fn check() -> Result<UpdateStatus, String> {
    let text = scraper::fetch_text(VERSION_URL)
        .await
        .map_err(|e: ScrapeError| e.to_string())?;
    compare(APP_VERSION, &parse_latest(&text)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TestServer;

    #[test]
    fn versions_parse_and_compare_numerically() {
        let v = |s| Version::parse(s).unwrap();
        assert!(v("0.10.0") > v("0.9.9"));
        assert_eq!(v("v1.0").cmp(&v("1.0.0")), Ordering::Equal);
        assert_eq!(v(" 0.5.0 \r").to_string(), "0.5.0");
        for bad in ["", "v", "1..2", "1.2.3.4.5", "1.x", "-1", "latest"] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_second_line_holds_the_version() {
        assert_eq!(
            parse_latest("Game Scraper\r\n0.6.1\r\nnotes")
                .unwrap()
                .to_string(),
            "0.6.1"
        );
        assert_eq!(parse_latest("\u{feff}x\nv2\n").unwrap().to_string(), "2");
        assert!(parse_latest("0.6.0").is_err());
        assert!(parse_latest("x\n<html>\n").is_err());
    }

    #[test]
    fn only_a_newer_version_is_an_update() {
        let latest = |s| Version::parse(s).unwrap();
        assert_eq!(
            compare("0.5.0", &latest("0.6.0")).unwrap(),
            UpdateStatus::Available {
                version: "0.6.0".into()
            }
        );
        assert_eq!(
            compare("0.5.0", &latest("0.5")).unwrap(),
            UpdateStatus::UpToDate
        );
        assert_eq!(
            compare("0.5.0", &latest("0.4.9")).unwrap(),
            UpdateStatus::UpToDate
        );
    }

    #[tokio::test]
    async fn fetching_the_version_file_from_a_server_works() {
        let server = TestServer::start().await;
        let url = server.url("/version.txt").to_string();
        let text = scraper::fetch_text(&url).await.unwrap();
        assert_eq!(parse_latest(&text).unwrap().to_string(), "99.0.0");
        assert!(
            scraper::fetch_text(server.url("/missing").as_str())
                .await
                .is_err()
        );
    }
}
