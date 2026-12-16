//! Scraping architecture: one [`StoreScraper`] per store, a shared HTTP client,
//! a pipeline that reports progress as events, and a background runtime.

pub mod common;
pub mod control;
pub mod dlsite;
pub mod error;
pub mod http;
pub mod itch;
mod pipeline;
mod service;
pub mod steam;

pub use common::{GameRef, UrlError, detect_url};
pub use control::{ExistingChoice, ScrapeControl};
pub use error::ScrapeError;
pub use service::{fetch_text, start};

use reqwest::Url;

use crate::models::{GameInfo, Store};
use dlsite::DlsiteScraper;
use http::{FetchedPage, HttpClient};
use itch::ItchScraper;
use steam::SteamScraper;

/// What every store-specific scraper provides.
///
/// Each scraper validates its store's URLs, accesses the public game page,
/// extracts the information, and returns it as the shared [`GameInfo`]
/// (screenshot URLs included).
pub trait StoreScraper {
    fn store(&self) -> Store;

    /// Checks that `url` is a game page of this store and extracts the game ID if present.
    fn parse_url(&self, url: &Url) -> Result<GameRef, UrlError>;

    /// Accesses the public game page. The default uses the shared rate-limited
    /// client; a store may override it if it needs a different request.
    async fn fetch_page(
        &self,
        http: &HttpClient,
        game: &GameRef,
    ) -> Result<FetchedPage, ScrapeError> {
        http.get_page(&game.url).await
    }

    /// Turns the fetched page into the shared model.
    fn extract(&self, page: &FetchedPage, game: &GameRef) -> Result<GameInfo, ScrapeError>;
}

/// Validates user input completely: supported store, http(s), and a game page
/// path for that store. Call this before starting a scrape.
///
/// A bare Steam app ID or DLsite `RJ`/`RE` code is accepted too and expands
/// to the store's normal game-page URL first.
pub fn parse_game_url(input: &str) -> Result<GameRef, UrlError> {
    let expanded = common::bare_code(input).map(|(_, url)| url);
    let (store, url) = common::validate_url(expanded.as_deref().unwrap_or(input))?;
    match store {
        Store::Steam => SteamScraper.parse_url(&url),
        Store::DlSite => DlsiteScraper.parse_url(&url),
        Store::Itch => ItchScraper.parse_url(&url),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_game_url_checks_store_and_path() {
        let g = parse_game_url("https://store.steampowered.com/app/620/Portal_2/").unwrap();
        assert_eq!((g.store, g.id.as_deref()), (Store::Steam, Some("620")));
        let g = parse_game_url("https://www.dlsite.com/maniax/work/=/product_id/RJ123456.html")
            .unwrap();
        assert_eq!(
            (g.store, g.id.as_deref()),
            (Store::DlSite, Some("RJ123456"))
        );
        assert_eq!(
            parse_game_url("https://dev.itch.io/game").unwrap().store,
            Store::Itch
        );

        assert_eq!(
            parse_game_url("https://example.com/").unwrap_err(),
            UrlError::UnsupportedStore
        );
        assert_eq!(
            parse_game_url("https://store.steampowered.com/").unwrap_err(),
            UrlError::NotAGamePage(Store::Steam)
        );
        assert_eq!(parse_game_url("").unwrap_err(), UrlError::Empty);
    }

    #[test]
    fn bare_ids_and_codes_are_expanded_to_game_pages() {
        let g = parse_game_url(" 620 ").unwrap();
        assert_eq!((g.store, g.id.as_deref()), (Store::Steam, Some("620")));
        assert_eq!(g.url.as_str(), "https://store.steampowered.com/app/620/");
        for input in ["RJ01645156", "rj01645156", "RE123456"] {
            let g = parse_game_url(input).unwrap();
            assert_eq!(g.store, Store::DlSite, "{input}");
            assert_eq!(g.id.as_deref(), Some(input.to_ascii_uppercase().as_str()));
            assert!(g.url.path().starts_with("/maniax/work/=/product_id/"));
        }
    }

    #[test]
    fn near_misses_are_not_treated_as_codes() {
        for input in [
            "0",
            "00",
            "12345678901",
            "4294967296",
            "-5",
            "RJ123",
            "RJ12345678901",
            "XX123456",
            "RJ12345a",
            "R1234567",
        ] {
            assert!(parse_game_url(input).is_err(), "{input}");
            assert_eq!(detect_url(input).store(), None, "{input}");
        }
        assert_eq!(detect_url("620").store(), Some(Store::Steam));
        assert_eq!(detect_url("rj123456").store(), Some(Store::DlSite));
    }
}
