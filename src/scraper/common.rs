//! Store-independent helpers: URL detection and validation.

use std::fmt;

use reqwest::Url;

use crate::models::Store;

/// Why a URL cannot be scraped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UrlError {
    Empty,
    Invalid,
    NotHttp,
    UnsupportedStore,
    /// The URL belongs to a supported store but is not a game page.
    NotAGamePage(Store),
}

impl fmt::Display for UrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UrlError::Empty => write!(f, "Enter a game URL first."),
            UrlError::Invalid => write!(f, "That is not a valid web address."),
            UrlError::NotHttp => write!(f, "The URL must start with http:// or https://."),
            UrlError::UnsupportedStore => {
                write!(
                    f,
                    "Unsupported store. Use a Steam, DLsite or itch.io game URL, a Steam app ID or a DLsite RJ/RE code."
                )
            }
            UrlError::NotAGamePage(store) => {
                write!(f, "That is a {} URL, but not a game page.", store.name())
            }
        }
    }
}

/// Result of identifying which store a URL belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UrlDetection {
    Supported(Store),
    Unsupported,
}

impl UrlDetection {
    pub fn store(self) -> Option<Store> {
        match self {
            UrlDetection::Supported(store) => Some(store),
            UrlDetection::Unsupported => None,
        }
    }
}

/// A validated reference to a single game page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameRef {
    pub store: Store,
    pub url: Url,
    /// The store's ID for the game when it can be read from the URL.
    pub id: Option<String>,
}

/// Parses input that may be missing its scheme (the user is still typing).
/// Input that already has a scheme is parsed as-is and never re-prefixed.
fn parse_lenient(input: &str) -> Option<Url> {
    let input = input.trim();
    if input.is_empty() {
        None
    } else if input.contains("://") {
        Url::parse(input).ok()
    } else {
        Url::parse(&format!("https://{input}")).ok()
    }
}

/// Lowercase host without a trailing dot.
pub fn normalized_host(url: &Url) -> Option<String> {
    let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

fn is_domain(host: &str, domain: &str) -> bool {
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

fn store_of_host(host: &str) -> UrlDetection {
    if is_domain(host, "steampowered.com") {
        UrlDetection::Supported(Store::Steam)
    } else if is_domain(host, "dlsite.com") {
        UrlDetection::Supported(Store::DlSite)
    } else if is_domain(host, "itch.io") {
        UrlDetection::Supported(Store::Itch)
    } else {
        UrlDetection::Unsupported
    }
}

/// A bare store code typed instead of a URL: a Steam app ID (`620`) or a
/// DLsite `RJ`/`RE` product code (`RJ01645156`, any case). Returns the store
/// and the canonical game-page URL for it.
pub fn bare_code(input: &str) -> Option<(Store, String)> {
    let code = input.trim();
    if (1..=10).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_digit()) {
        return match code.parse::<u32>() {
            Ok(id) if id > 0 => Some((
                Store::Steam,
                format!("https://store.steampowered.com/app/{id}/"),
            )),
            _ => None,
        };
    }
    let (prefix, digits) = code.split_at_checked(2)?;
    let valid = (6..=10).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit());
    if valid && (prefix.eq_ignore_ascii_case("RJ") || prefix.eq_ignore_ascii_case("RE")) {
        let code = code.to_ascii_uppercase();
        return Some((
            Store::DlSite,
            format!("https://www.dlsite.com/maniax/work/=/product_id/{code}.html"),
        ));
    }
    None
}

/// Identifies the store from a URL's host. The scheme is optional, so this
/// also works while the user is typing and can drive UI branding.
pub fn detect_url(input: &str) -> UrlDetection {
    if let Some((store, _)) = bare_code(input) {
        return UrlDetection::Supported(store);
    }
    parse_lenient(input)
        .and_then(|url| normalized_host(&url))
        .map_or(UrlDetection::Unsupported, |host| store_of_host(&host))
}

/// Validates the URL as an http(s) address of a supported store.
/// It does not check that the path is a game page; the store scraper does that.
pub fn validate_url(input: &str) -> Result<(Store, Url), UrlError> {
    let input = input.trim();
    if input.is_empty() {
        return Err(UrlError::Empty);
    }
    let mut url = match parse_lenient(input) {
        Some(url) if input.contains("://") && url.has_host() => url,
        Some(_) if !input.contains("://") => return Err(UrlError::NotHttp),
        _ => return Err(UrlError::Invalid),
    };
    if !matches!(url.scheme(), "http" | "https") {
        return Err(UrlError::NotHttp);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(UrlError::Invalid);
    }
    let host = normalized_host(&url).ok_or(UrlError::Invalid)?;
    let store = store_of_host(&host)
        .store()
        .ok_or(UrlError::UnsupportedStore)?;
    url.set_fragment(None);
    Ok((store, url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_stores() {
        use UrlDetection::{Supported, Unsupported};
        let cases = [
            (
                "https://store.steampowered.com/app/620/Portal_2/",
                Supported(Store::Steam),
            ),
            ("store.steampowered.com/app/620", Supported(Store::Steam)),
            (
                "https://www.dlsite.com/maniax/work/=/product_id/RJ01.html",
                Supported(Store::DlSite),
            ),
            ("https://dev.itch.io/some-game", Supported(Store::Itch)),
            ("https://itch.io/games", Supported(Store::Itch)),
            ("HTTPS://DEV.ITCH.IO:443/x?y=1", Supported(Store::Itch)),
            (
                "https://store.steampowered.com./app/1",
                Supported(Store::Steam),
            ),
            ("https://example.com/steampowered.com", Unsupported),
            ("https://notsteampowered.com/app/1", Unsupported),
            ("https://store.steampowered.com.evil.com/app/1", Unsupported),
            ("https://evil.com/@store.steampowered.com", Unsupported),
            ("https://store.steampowered.com@evil.com/app/1", Unsupported),
            ("steam://store/620", Unsupported),
            ("not a url", Unsupported),
            ("", Unsupported),
            ("   ", Unsupported),
        ];
        for (input, expected) in cases {
            assert_eq!(detect_url(input), expected, "{input}");
        }
        assert_eq!(detect_url("x.itch.io").store(), Some(Store::Itch));
        assert_eq!(detect_url("example.com").store(), None);
    }

    #[test]
    fn validates_urls() {
        assert_eq!(validate_url("").unwrap_err(), UrlError::Empty);
        assert_eq!(validate_url("  ").unwrap_err(), UrlError::Empty);
        assert_eq!(
            validate_url("store.steampowered.com/app/1").unwrap_err(),
            UrlError::NotHttp
        );
        assert_eq!(
            validate_url("ftp://x.itch.io/g").unwrap_err(),
            UrlError::NotHttp
        );
        assert_eq!(
            validate_url("https://example.com/game").unwrap_err(),
            UrlError::UnsupportedStore
        );
        assert_eq!(
            validate_url("https://user:pw@x.itch.io/g").unwrap_err(),
            UrlError::Invalid
        );
        assert_eq!(
            validate_url("https://exa mple.com").unwrap_err(),
            UrlError::Invalid
        );
        assert_eq!(validate_url("not a url").unwrap_err(), UrlError::Invalid);
        assert_eq!(validate_url("mailto:a@b.c").unwrap_err(), UrlError::NotHttp);
        let (store, url) = validate_url(" https://x.itch.io/g#reviews ").unwrap();
        assert_eq!(store, Store::Itch);
        assert_eq!(url.as_str(), "https://x.itch.io/g");
    }
}
