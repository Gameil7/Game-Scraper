//! Steam store scraper.
//!
//! Main data comes from the public `appdetails` JSON endpoint. The review
//! summary (`appreviews`) and user tags (store page) are optional extras: if
//! they cannot be fetched, the game is still scraped without them.

mod details;
mod extras;

use reqwest::Url;

use super::StoreScraper;
use super::common::{GameRef, UrlError, normalized_host};
use super::error::ScrapeError;
use super::http::{FetchedPage, HttpClient, RelatedDocument};
use crate::models::{GameInfo, Store};

const REVIEWS: &str = "reviews";
const STORE_PAGE: &str = "store_page";

pub struct SteamScraper;

/// Steam app IDs are positive integers of at most 10 digits.
fn parse_app_id(segment: &str) -> Option<&str> {
    let valid = (1..=10).contains(&segment.len())
        && segment.bytes().all(|b| b.is_ascii_digit())
        && segment.bytes().any(|b| b != b'0');
    valid.then_some(segment)
}

/// Logs a failure of an optional request; the scrape continues without it.
fn warn_skipped(what: &str, error: &ScrapeError) {
    eprintln!("Steam: skipping {what}: {error}");
}

impl StoreScraper for SteamScraper {
    fn store(&self) -> Store {
        Store::Steam
    }

    /// Accepts `https://store.steampowered.com/app/<numeric id>[/name]`.
    fn parse_url(&self, url: &Url) -> Result<GameRef, UrlError> {
        match normalized_host(url).as_deref() {
            Some("store.steampowered.com") => {}
            Some(host) if host.ends_with("steampowered.com") => {
                return Err(UrlError::NotAGamePage(Store::Steam));
            }
            _ => return Err(UrlError::UnsupportedStore),
        }
        let mut segments = url.path_segments().into_iter().flatten();
        match (segments.next(), segments.next().and_then(parse_app_id)) {
            (Some("app"), Some(id)) => Ok(GameRef {
                store: Store::Steam,
                url: url.clone(),
                id: Some(id.to_owned()),
            }),
            _ => Err(UrlError::NotAGamePage(Store::Steam)),
        }
    }

    /// Fetches `appdetails` (required), then the review summary and store page
    /// (optional), one request at a time through the shared rate-limited client.
    async fn fetch_page(
        &self,
        http: &HttpClient,
        game: &GameRef,
    ) -> Result<FetchedPage, ScrapeError> {
        let app_id = game
            .id
            .as_deref()
            .ok_or_else(|| ScrapeError::Extraction("missing Steam app ID".into()))?;

        let mut page = http.get_page(&details::details_url(app_id)?).await?;
        // Stop early (before the optional requests) if there is nothing to scrape
        // or the game is age-restricted.
        details::app_data(&page.body, app_id)?;

        match http.get_page(&extras::reviews_url(app_id)?).await {
            Ok(reviews) => page.related.push(RelatedDocument {
                name: REVIEWS,
                body: reviews.body,
            }),
            Err(e) => warn_skipped("review summary", &e),
        }
        match http.get_page(&details::canonical_store_url(app_id)?).await {
            // An age check page has no tags; its URL tells us we were redirected there.
            Ok(store) if store.final_url.path().starts_with("/agecheck") => {
                warn_skipped("tags", &ScrapeError::AgeRestricted);
            }
            Ok(store) => page.related.push(RelatedDocument {
                name: STORE_PAGE,
                body: store.body,
            }),
            Err(e) => warn_skipped("tags", &e),
        }
        Ok(page)
    }

    fn extract(&self, page: &FetchedPage, game: &GameRef) -> Result<GameInfo, ScrapeError> {
        let app_id = game
            .id
            .as_deref()
            .ok_or_else(|| ScrapeError::Extraction("missing Steam app ID".into()))?;
        let data = details::app_data(&page.body, app_id)?;
        let mut info = details::build_game(&data, game)?;

        if let Some(reviews) = page.related_body(REVIEWS) {
            extras::apply_reviews(&mut info, reviews);
        }
        if let Some(store_page) = page.related_body(STORE_PAGE) {
            for tag in extras::parse_tags(store_page) {
                info.add_tag(&tag);
            }
        }
        Ok(info)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Rating;

    const PORTAL2: &str = include_str!("../../../fixtures/steam/appdetails_portal2.json");
    const MINIMAL: &str = include_str!("../../../fixtures/steam/appdetails_minimal.json");
    const REMOVED: &str = include_str!("../../../fixtures/steam/appdetails_removed.json");
    const AGE_GATED: &str = include_str!("../../../fixtures/steam/appdetails_age_restricted.json");
    const REVIEWS_JSON: &str = include_str!("../../../fixtures/steam/appreviews.json");
    const PAGE_SCRIPT: &str = include_str!("../../../fixtures/steam/store_page_tags_script.html");
    const PAGE_MARKUP: &str = include_str!("../../../fixtures/steam/store_page_tags_markup.html");
    const AGE_CHECK_PAGE: &str = include_str!("../../../fixtures/steam/agecheck_page.html");

    fn parse(s: &str) -> Result<GameRef, UrlError> {
        SteamScraper.parse_url(&Url::parse(s).unwrap())
    }

    fn game(id: &str) -> GameRef {
        parse(&format!("https://store.steampowered.com/app/{id}/")).unwrap()
    }

    fn page(body: &str, related: &[(&'static str, &str)]) -> FetchedPage {
        FetchedPage {
            final_url: details::details_url("620").unwrap(),
            body: body.to_owned(),
            related: related
                .iter()
                .map(|(name, body)| RelatedDocument {
                    name,
                    body: (*body).to_owned(),
                })
                .collect(),
        }
    }

    // ---- URL parsing ----

    #[test]
    fn accepts_app_pages() {
        let urls = [
            "https://store.steampowered.com/app/620/Portal_2/",
            "https://store.steampowered.com/app/620/",
            "https://store.steampowered.com/app/620",
            "http://store.steampowered.com/app/620/Portal_2/?l=german#reviews",
            "https://STORE.STEAMPOWERED.COM/app/620/",
        ];
        for url in urls {
            let g = parse(url).unwrap_or_else(|e| panic!("{url}: {e:?}"));
            assert_eq!(
                (g.store, g.id.as_deref()),
                (Store::Steam, Some("620")),
                "{url}"
            );
        }
        assert_eq!(
            parse("https://store.steampowered.com/app/10")
                .unwrap()
                .id
                .as_deref(),
            Some("10")
        );
    }

    #[test]
    fn rejects_other_pages_and_hosts() {
        let not_game = Err(UrlError::NotAGamePage(Store::Steam));
        assert_eq!(parse("https://store.steampowered.com/"), not_game);
        assert_eq!(parse("https://store.steampowered.com/app/"), not_game);
        assert_eq!(parse("https://store.steampowered.com/app/abc"), not_game);
        assert_eq!(parse("https://store.steampowered.com/app/0"), not_game);
        assert_eq!(
            parse("https://store.steampowered.com/app/12345678901"),
            not_game
        );
        assert_eq!(parse("https://store.steampowered.com/app/620abc"), not_game);
        assert_eq!(parse("https://store.steampowered.com/sub/123"), not_game);
        assert_eq!(parse("https://store.steampowered.com/bundle/620"), not_game);
        assert_eq!(parse("https://help.steampowered.com/app/620"), not_game);
        assert_eq!(
            parse("https://example.com/app/620"),
            Err(UrlError::UnsupportedStore)
        );
        assert_eq!(
            parse("https://steamcommunity.com/app/620"),
            Err(UrlError::UnsupportedStore)
        );
    }

    #[test]
    fn builds_the_documented_endpoint_urls() {
        assert_eq!(
            details::details_url("620").unwrap().as_str(),
            "https://store.steampowered.com/api/appdetails?appids=620&l=english"
        );
        assert_eq!(
            details::canonical_store_url("620").unwrap().as_str(),
            "https://store.steampowered.com/app/620/"
        );
        assert!(
            extras::reviews_url("620")
                .unwrap()
                .as_str()
                .contains("/appreviews/620?json=1")
        );
    }

    // ---- appdetails extraction ----

    #[test]
    fn extracts_a_full_game() {
        let info = SteamScraper
            .extract(&page(PORTAL2, &[]), &game("620"))
            .unwrap();
        assert_eq!(info.title, "Portal 2");
        assert_eq!(info.store, Store::Steam);
        assert_eq!(
            info.store_url.as_str(),
            "https://store.steampowered.com/app/620/"
        );
        assert_eq!(info.game_id.as_deref(), Some("620"));
        assert_eq!(info.developer.as_deref(), Some("Valve"));
        assert_eq!(info.publisher.as_deref(), Some("Valve, Example Publishing"));
        assert_eq!(info.release_date.as_deref(), Some("2011-04-18"));
        assert_eq!(
            info.price.as_deref(),
            Some("$4.99 (-50%, regular price $9.99)")
        );
        assert_eq!(info.genres, ["Action", "Adventure"]);
        assert_eq!(
            info.supported_languages,
            ["English", "German", "Simplified Chinese"]
        );
        assert_eq!(info.platforms, ["Windows", "macOS"]);
        assert_eq!(
            info.review_count,
            Some(300_000),
            "falls back to recommendations.total"
        );
        assert!(info.tags.is_empty(), "no store page was supplied");
        assert!(info.user_rating.is_none());
    }

    #[test]
    fn description_is_plain_text() {
        let info = SteamScraper
            .extract(&page(PORTAL2, &[]), &game("620"))
            .unwrap();
        let d = info.short_description.unwrap();
        assert!(
            !d.contains('<') && !d.contains("&quot;") && !d.contains("&amp;"),
            "{d}"
        );
        assert!(d.contains("\"Perpetual Testing Initiative\" & more"), "{d}");
    }

    #[test]
    fn screenshots_are_real_deduplicated_and_clean() {
        let info = SteamScraper
            .extract(&page(PORTAL2, &[]), &game("620"))
            .unwrap();
        let urls: Vec<&str> = info.screenshot_urls.iter().map(Url::as_str).collect();
        assert_eq!(
            urls,
            [
                "https://shared.example.steamstatic.com/store_item_assets/steam/apps/620/ss_aaa.1920x1080.jpg",
                "https://shared.example.steamstatic.com/store_item_assets/steam/apps/620/ss_bbb.1920x1080.jpg",
            ],
            "cache-busting queries removed, duplicate dropped, thumbnails/movies/header excluded"
        );
    }

    #[test]
    fn website_is_the_publisher_link_and_the_capsule_becomes_the_large_cover() {
        let info = SteamScraper
            .extract(&page(PORTAL2, &[]), &game("620"))
            .unwrap();
        assert_eq!(
            info.publisher_link.as_ref().map(Url::as_str),
            Some("https://www.valvesoftware.com/")
        );
        assert_eq!(
            info.developer_link, None,
            "Steam's website is the publisher's"
        );
        assert_eq!(
            info.cover_url.as_ref().map(Url::as_str),
            Some(
                "https://shared.example.steamstatic.com/store_item_assets/steam/apps/620/capsule_616x353.jpg"
            )
        );
        assert!(info.developer_links.is_empty());
        let minimal = SteamScraper
            .extract(&page(MINIMAL, &[]), &game("1"))
            .unwrap();
        assert_eq!((minimal.publisher_link, minimal.cover_url), (None, None));
    }

    #[test]
    fn missing_fields_are_handled() {
        let info = SteamScraper
            .extract(&page(MINIMAL, &[]), &game("1"))
            .unwrap();
        assert_eq!(info.title, "Tiny Free Game");
        assert_eq!(info.price.as_deref(), Some("Free"));
        assert!(info.developer.is_none() && info.publisher.is_none());
        assert!(info.release_date.is_none() && info.short_description.is_none());
        assert!(info.genres.is_empty() && info.supported_languages.is_empty());
        assert!(info.platforms.is_empty());
        assert!(info.screenshot_urls.is_empty());
        assert!(info.review_count.is_none());
    }

    #[test]
    fn removed_or_unavailable_games_fail_clearly() {
        let err = SteamScraper
            .extract(&page(REMOVED, &[]), &game("999999999"))
            .unwrap_err();
        assert!(matches!(err, ScrapeError::GameUnavailable(_)), "{err:?}");
        assert!(err.to_string().contains("999999999"));
    }

    #[test]
    fn age_restricted_games_are_refused() {
        let err = SteamScraper
            .extract(&page(AGE_GATED, &[]), &game("2"))
            .unwrap_err();
        assert_eq!(err, ScrapeError::AgeRestricted);
    }

    #[test]
    fn malformed_responses_are_errors_not_panics() {
        for body in [
            "",
            "null",
            "[]",
            "{",
            "{\"620\":null}",
            "{\"620\":{\"success\":true}}",
        ] {
            assert!(
                SteamScraper
                    .extract(&page(body, &[]), &game("620"))
                    .is_err(),
                "{body:?}"
            );
        }
        let no_title = r#"{"620":{"success":true,"data":{"name":"  "}}}"#;
        assert!(matches!(
            SteamScraper
                .extract(&page(no_title, &[]), &game("620"))
                .unwrap_err(),
            ScrapeError::Extraction(_)
        ));
    }

    #[test]
    fn required_age_may_be_a_number_or_a_string() {
        let numeric = r#"{"3":{"success":true,"data":{"name":"X","required_age":18}}}"#;
        assert_eq!(
            SteamScraper
                .extract(&page(numeric, &[]), &game("3"))
                .unwrap_err(),
            ScrapeError::AgeRestricted
        );
        let young = r#"{"3":{"success":true,"data":{"name":"X","required_age":"12"}}}"#;
        assert!(SteamScraper.extract(&page(young, &[]), &game("3")).is_ok());
    }

    // ---- optional extras ----

    #[test]
    fn review_summary_sets_rating_label_and_count() {
        let info = SteamScraper
            .extract(&page(PORTAL2, &[(REVIEWS, REVIEWS_JSON)]), &game("620"))
            .unwrap();
        assert_eq!(
            info.review_count,
            Some(1000),
            "exact count replaces the estimate"
        );
        assert_eq!(info.review_summary.as_deref(), Some("Very Positive"));
        let rating: Rating = info.user_rating.unwrap();
        assert_eq!(rating.percent(), 90.0);
    }

    #[test]
    fn bad_review_data_leaves_fields_alone() {
        for body in ["", "{}", r#"{"success":0}"#, r#"{"success":1}"#, "not json"] {
            let info = SteamScraper
                .extract(&page(PORTAL2, &[(REVIEWS, body)]), &game("620"))
                .unwrap();
            assert_eq!(info.review_count, Some(300_000), "{body:?}");
            assert!(
                info.user_rating.is_none() && info.review_summary.is_none(),
                "{body:?}"
            );
        }
    }

    #[test]
    fn zero_reviews_gives_a_count_but_no_rating() {
        let none = r#"{"success":1,"query_summary":{"total_positive":0,"total_negative":0,"total_reviews":0,"review_score_desc":"No user reviews"}}"#;
        let info = SteamScraper
            .extract(&page(MINIMAL, &[(REVIEWS, none)]), &game("1"))
            .unwrap();
        assert_eq!(info.review_count, Some(0));
        assert!(info.user_rating.is_none() && info.review_summary.is_none());
    }

    #[test]
    fn tags_come_from_the_embedded_script_first() {
        let info = SteamScraper
            .extract(&page(PORTAL2, &[(STORE_PAGE, PAGE_SCRIPT)]), &game("620"))
            .unwrap();
        assert_eq!(info.tags, ["Puzzle", "Co-op", "First-Person", "Sci-fi"]);
    }

    #[test]
    fn tags_fall_back_to_page_markup() {
        assert_eq!(
            extras::parse_tags(PAGE_MARKUP),
            ["Puzzle", "Co-op", "Atmospheric"]
        );
    }

    #[test]
    fn pages_without_tags_give_none() {
        assert!(extras::parse_tags(AGE_CHECK_PAGE).is_empty());
        assert!(extras::parse_tags("").is_empty());
        assert!(extras::parse_tags("InitAppTagModal( 1, [not json").is_empty());
    }

    #[test]
    fn language_parsing_handles_markup_and_audio_markers() {
        let raw = "English<strong>*</strong>, French, Spanish - Spain<br><strong>*</strong>languages with full audio support";
        assert_eq!(
            details::parse_languages(raw),
            ["English", "French", "Spanish - Spain"]
        );
        assert!(details::parse_languages("").is_empty());
    }

    // ---- live (manual) ----

    /// Needs internet access to Steam: `cargo test -- --ignored live_steam`.
    #[tokio::test]
    #[ignore = "requires network access to store.steampowered.com"]
    async fn live_steam_portal_2() {
        let http = HttpClient::new().unwrap();
        let game = game("620");
        let page = SteamScraper.fetch_page(&http, &game).await.unwrap();
        let info = SteamScraper.extract(&page, &game).unwrap();
        assert_eq!(info.title, "Portal 2");
        assert!(!info.screenshot_urls.is_empty());
        eprintln!("{info:#?}");
    }
}
