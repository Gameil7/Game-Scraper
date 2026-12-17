//! Update check: asks GitHub for the latest published release and compares
//! its version tag with the running version.

use std::cmp::Ordering;

use crate::app::APP_VERSION;
use crate::scraper::{self, ScrapeError};

/// GitHub's public API answer for the latest (non-draft, non-pre-release) release.
pub const VERSION_URL: &str = "https://api.github.com/repos/Gameil7/Game-Scraper/releases/latest";

/// Page opened when the user clicks "update available".
pub const RELEASES_URL: &str = "https://github.com/Gameil7/Game-Scraper/releases/latest";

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

/// Reads the version from the `tag_name` of GitHub's release JSON (`v0.7.0` or `0.7.0`).
pub fn parse_latest(json: &str) -> Result<Version, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("GitHub sent unreadable data ({e})"))?;
    let tag = value
        .get("tag_name")
        .and_then(serde_json::Value::as_str)
        .ok_or("the release has no version tag")?;
    Version::parse(tag).ok_or_else(|| format!("\"{}\" is not a version number", tag.trim()))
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

pub async fn check() -> Result<UpdateStatus, String> {
    check_at(VERSION_URL).await
}

/// Same as [`check`] for any release-JSON URL. A 404 means the repository
/// has no published release yet, which is not an error: nothing is newer.
async fn check_at(url: &str) -> Result<UpdateStatus, String> {
    match scraper::fetch_text(url).await {
        Ok(json) => compare(APP_VERSION, &parse_latest(&json)?),
        Err(ScrapeError::HttpStatus { status: 404, .. }) => Ok(UpdateStatus::UpToDate),
        Err(error) => Err(error.to_string()),
    }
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
    fn the_release_tag_holds_the_version() {
        let tag = |t: &str| parse_latest(&format!(r#"{{"tag_name":"{t}","name":"x"}}"#));
        assert_eq!(tag("v0.6.1").unwrap().to_string(), "0.6.1");
        assert_eq!(tag("0.7").unwrap().to_string(), "0.7");
        assert!(tag("nightly").is_err());
        assert!(parse_latest(r#"{"name":"no tag"}"#).is_err());
        assert!(parse_latest("<html>rate limited</html>").is_err());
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
    async fn the_latest_release_is_read_from_a_server() {
        let server = TestServer::start().await;
        let newer = check_at(server.url("/latest.json").as_str()).await;
        assert_eq!(
            newer,
            Ok(UpdateStatus::Available {
                version: "99.0.0".into()
            })
        );
        let none = check_at(server.url("/missing").as_str()).await;
        assert_eq!(none, Ok(UpdateStatus::UpToDate));
        assert!(check_at(server.url("/page.html").as_str()).await.is_err());
    }
}
