//! Update check: asks GitHub for the latest published release and compares
//! its version tag with the running version.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::app::APP_VERSION;
use reqwest::Url;
use serde_json::Value;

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
    Available {
        version: String,
        /// The program file for this system on the release, if it has one.
        download_url: Option<String>,
    },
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
            download_url: None,
        }
    } else {
        UpdateStatus::UpToDate
    })
}

/// Release file names as the release workflow publishes them.
fn platform_asset_name() -> Option<&'static str> {
    if cfg!(windows) {
        Some("Game-Scraper-Win.exe")
    } else if cfg!(target_os = "linux") {
        Some("Game-Scraper-Linux")
    } else {
        None
    }
}

/// Only GitHub release downloads are ever fetched by the updater.
fn is_release_download(url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| u.scheme() == "https" && u.host_str() == Some("github.com"))
}

/// The download link of this system's program in GitHub's release JSON.
pub fn asset_url(json: &str) -> Option<String> {
    let name = platform_asset_name()?;
    let release: Value = serde_json::from_str(json).ok()?;
    release
        .get("assets")?
        .as_array()?
        .iter()
        .find(|asset| asset.get("name").and_then(Value::as_str) == Some(name))
        .and_then(|asset| asset.get("browser_download_url")?.as_str())
        .filter(|url| is_release_download(url))
        .map(str::to_owned)
}

/// `<program file name><suffix>` in the program's folder.
fn sibling(exe: &Path, suffix: &str) -> PathBuf {
    let mut name = exe.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    exe.with_file_name(name)
}

/// Windows programs start with `MZ`, Linux programs with `\x7FELF`; this stops
/// an HTML error page from replacing the program.
fn looks_like_program(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 4];
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    if file.read_exact(&mut head).is_err() {
        return false;
    }
    if cfg!(windows) {
        head.starts_with(b"MZ")
    } else {
        head == *b"\x7FELF"
    }
}

/// Puts `new` in place of `exe`; the old program stays as `<name>.old` and
/// goes back if anything fails. A running program can be renamed on both
/// Windows and Linux, which is why it is moved aside instead of overwritten.
fn swap_in(new: &Path, exe: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(new, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("could not make the new program executable: {e}"))?;
    }
    let old = sibling(exe, ".old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old).map_err(|e| format!("could not move the old program aside: {e}"))?;
    if let Err(e) = std::fs::rename(new, exe) {
        let _ = std::fs::rename(&old, exe);
        return Err(format!("could not put the new program in place: {e}"));
    }
    Ok(())
}

async fn install_to(url: &str, exe: &Path) -> Result<(), String> {
    let new = sibling(exe, ".new");
    scraper::download_file(url, new.clone(), MAX_DOWNLOAD_BYTES)
        .await
        .map_err(|e| e.to_string())?;
    let result = if looks_like_program(&new) {
        swap_in(&new, exe)
    } else {
        Err("the downloaded file is not a program for this system".to_owned())
    };
    if result.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    result
}

/// Downloads the new program and swaps it in for the running one. Returns the
/// program's path, which [`restart`] needs: after the swap the system may
/// report the running program under its new `.old` name.
pub async fn install(url: &str) -> Result<PathBuf, String> {
    if !is_release_download(url) {
        return Err("the download address is not a GitHub release".to_owned());
    }
    let exe =
        std::env::current_exe().map_err(|e| format!("could not find the running program: {e}"))?;
    install_to(url, &exe).await?;
    Ok(exe)
}

/// Starts the program at `exe` again; the caller then quits this instance.
pub fn restart(exe: &Path) -> Result<(), String> {
    Command::new(exe)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("could not start the new version: {e}"))
}

/// Deletes the previous version left behind by an update. Failing is harmless:
/// the next start tries again.
pub fn remove_old_version() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(sibling(&exe, ".old"));
    }
}

pub async fn check() -> Result<UpdateStatus, String> {
    check_at(VERSION_URL).await
}

const MAX_DOWNLOAD_BYTES: u64 = 150 * 1024 * 1024;

/// Same as [`check`] for any release-JSON URL. A 404 means the repository
/// has no published release yet, which is not an error: nothing is newer.
async fn check_at(url: &str) -> Result<UpdateStatus, String> {
    match scraper::fetch_text(url).await {
        Ok(json) => Ok(match compare(APP_VERSION, &parse_latest(&json)?)? {
            UpdateStatus::Available { version, .. } => UpdateStatus::Available {
                version,
                download_url: asset_url(&json),
            },
            up_to_date => up_to_date,
        }),
        Err(ScrapeError::HttpStatus { status: 404, .. }) => Ok(UpdateStatus::UpToDate),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{TempDir, TestServer};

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
                version: "0.6.0".into(),
                download_url: None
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
                version: "99.0.0".into(),
                download_url: None
            })
        );
        let none = check_at(server.url("/missing").as_str()).await;
        assert_eq!(none, Ok(UpdateStatus::UpToDate));
        assert!(check_at(server.url("/page.html").as_str()).await.is_err());
    }

    #[test]
    fn only_this_systems_github_download_is_picked() {
        let name = platform_asset_name().unwrap();
        let release = |url: &str| {
            format!(
                r#"{{"tag_name":"v9","assets":[
                    {{"name":"other.zip","browser_download_url":"https://github.com/o/r/releases/download/v9/other.zip"}},
                    {{"name":"{name}","browser_download_url":"{url}"}}]}}"#
            )
        };
        let good = format!("https://github.com/o/r/releases/download/v9/{name}");
        assert_eq!(asset_url(&release(&good)), Some(good));
        assert_eq!(asset_url(&release("https://evil.example/x")), None);
        assert_eq!(asset_url(&release("http://github.com/x")), None);
        assert_eq!(asset_url(r#"{"tag_name":"v9"}"#), None);
        assert_eq!(asset_url("not json"), None);
    }

    #[tokio::test]
    async fn a_downloaded_program_replaces_the_old_one_and_html_never_does() {
        let server = TestServer::start().await;
        let dir = TempDir::new();
        let exe = dir.path().join("game-scraper");
        std::fs::write(&exe, "old program").unwrap();

        let html = server.url("/page.html");
        assert!(install_to(html.as_str(), &exe).await.is_err());
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old program");
        assert!(
            !sibling(&exe, ".new").exists(),
            "no leftovers after a failure"
        );

        install_to(server.url("/program.bin").as_str(), &exe)
            .await
            .unwrap();
        assert!(std::fs::read(&exe).unwrap().ends_with(b" new program"));
        assert_eq!(
            std::fs::read_to_string(sibling(&exe, ".old")).unwrap(),
            "old program"
        );
        assert!(!sibling(&exe, ".new").exists());

        assert!(
            install("https://example.com/game-scraper").await.is_err(),
            "only GitHub release downloads are accepted"
        );
    }
}
