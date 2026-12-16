//! itch.io scraper.
//!
//! One request per scrape: the public game page, parsed by [`page`]. Pages
//! that need a login, password, age confirmation or a bot check are reported
//! as restricted and never worked around.

mod page;

use reqwest::Url;

use super::StoreScraper;
use super::common::{GameRef, UrlError, normalized_host};
use super::error::ScrapeError;
use super::http::{FetchedPage, HttpClient};
use crate::models::{GameInfo, Store};

pub struct ItchScraper;

fn is_slug(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl StoreScraper for ItchScraper {
    fn store(&self) -> Store {
        Store::Itch
    }

    /// Accepts `https://<creator>.itch.io/<game-slug>`, also when the link
    /// points at a sub-page of the game (`/purchase`, `/comments`, ...), and
    /// normalises it to the game's own page. itch.io has no numeric ID in the
    /// URL, so `id` stays `None`; the page itself provides it later.
    fn parse_url(&self, url: &Url) -> Result<GameRef, UrlError> {
        let host = match normalized_host(url) {
            Some(host) if host == "itch.io" || host.ends_with(".itch.io") => host,
            _ => return Err(UrlError::UnsupportedStore),
        };
        let creator = host.strip_suffix(".itch.io").unwrap_or("");
        let slug = url.path_segments().and_then(|mut s| s.next()).unwrap_or("");
        if !(is_slug(creator) && creator != "www" && is_slug(slug)) {
            return Err(UrlError::NotAGamePage(Store::Itch));
        }
        let mut page = Url::parse(&format!("https://{host}/{slug}"))
            .map_err(|_| UrlError::NotAGamePage(Store::Itch))?;
        page.set_fragment(None);
        Ok(GameRef {
            store: Store::Itch,
            url: page,
            id: None,
        })
    }

    /// Fetches the game page. Login redirects and 401/403 answers are
    /// restricted pages; 404/410 mean the game is not public.
    async fn fetch_page(
        &self,
        http: &HttpClient,
        game: &GameRef,
    ) -> Result<FetchedPage, ScrapeError> {
        let page = match http.get_page(&game.url).await {
            Err(ScrapeError::HttpStatus {
                status: 401 | 403, ..
            }) => return Err(ScrapeError::AccessRestricted),
            Err(ScrapeError::HttpStatus {
                status: 404 | 410, ..
            }) => {
                return Err(ScrapeError::GameUnavailable(
                    "This itch.io page could not be found. It may have been removed or is not public.".into(),
                ));
            }
            other => other?,
        };
        let path = page.final_url.path();
        if path.starts_with("/login") || path.starts_with("/register") {
            return Err(ScrapeError::AccessRestricted);
        }
        Ok(page)
    }

    fn extract(&self, page: &FetchedPage, game: &GameRef) -> Result<GameInfo, ScrapeError> {
        page::parse(&page.body, &game.url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<GameRef, UrlError> {
        ItchScraper.parse_url(&Url::parse(s).unwrap())
    }

    #[test]
    fn accepts_game_pages() {
        let g = parse("https://some-dev.itch.io/cool_game").unwrap();
        assert_eq!(g.store, Store::Itch);
        assert!(g.id.is_none());
        assert_eq!(g.url.as_str(), "https://some-dev.itch.io/cool_game");
        assert!(parse("https://dev.itch.io/game/").is_ok());
        assert!(
            parse("https://DEV.Itch.io/game").is_ok(),
            "host case is ignored"
        );
    }

    #[test]
    fn game_urls_are_normalised() {
        for input in [
            "http://dev.itch.io/game",
            "https://dev.itch.io/game/",
            "https://dev.itch.io/game?secret=abc#comments",
            "https://dev.itch.io/game/purchase",
            "https://dev.itch.io/game/devlog/12345/some-post",
            "https://dev.itch.io:443/game",
        ] {
            assert_eq!(
                parse(input).unwrap().url.as_str(),
                "https://dev.itch.io/game",
                "{input}"
            );
        }
    }

    #[test]
    fn rejects_other_pages_and_hosts() {
        let not_game = Err(UrlError::NotAGamePage(Store::Itch));
        assert_eq!(parse("https://dev.itch.io/"), not_game);
        assert_eq!(parse("https://itch.io/games"), not_game);
        assert_eq!(parse("https://itch.io/"), not_game);
        assert_eq!(parse("https://www.itch.io/game"), not_game);
        assert_eq!(parse("https://a.b.itch.io/game"), not_game);
        assert_eq!(parse("https://dev.itch.io/g%20ame"), not_game);
        assert_eq!(
            parse("https://example.com/game"),
            Err(UrlError::UnsupportedStore)
        );
        assert_eq!(
            parse("https://itch.io.evil.com/game"),
            Err(UrlError::UnsupportedStore)
        );
        assert_eq!(
            parse("https://notitch.io/game"),
            Err(UrlError::UnsupportedStore)
        );
        assert_eq!(
            parse("https://dev.itch.io.example.com/game"),
            Err(UrlError::UnsupportedStore)
        );
    }

    #[test]
    fn the_full_input_path_detects_itch() {
        let g = crate::scraper::parse_game_url("https://dev.itch.io/some-game").unwrap();
        assert_eq!(g.store, Store::Itch);
        assert_eq!(
            crate::scraper::detect_url("dev.itch.io/x").store(),
            Some(Store::Itch)
        );
    }

    // ---- page parsing ----

    use crate::models::Rating;

    const FULL: &str = include_str!("../../../fixtures/itch/game_full_paid.html");
    const FREE: &str = include_str!("../../../fixtures/itch/game_free_minimal.html");
    const VARIANT: &str = include_str!("../../../fixtures/itch/game_pwyw_variant.html");
    const LOGIN: &str = include_str!("../../../fixtures/itch/login_required.html");
    const PASSWORD: &str = include_str!("../../../fixtures/itch/password_protected.html");
    const ADULT: &str = include_str!("../../../fixtures/itch/adult_gate.html");
    const BOT: &str = include_str!("../../../fixtures/itch/bot_check.html");
    const NOT_FOUND: &str = include_str!("../../../fixtures/itch/not_found.html");
    const UNKNOWN: &str = include_str!("../../../fixtures/itch/unknown_layout.html");

    fn game(url: &str) -> GameRef {
        parse(url).unwrap()
    }

    fn extract(body: &str, url: &str) -> Result<GameInfo, ScrapeError> {
        let g = game(url);
        let page = FetchedPage {
            final_url: g.url.clone(),
            body: body.to_owned(),
            related: Vec::new(),
        };
        ItchScraper.extract(&page, &g)
    }

    fn urls(info: &GameInfo) -> Vec<&str> {
        info.screenshot_urls.iter().map(Url::as_str).collect()
    }

    #[test]
    fn extracts_every_field_from_a_full_page() {
        let info = extract(FULL, "https://starlight-studio.itch.io/cafe-nebula").unwrap();
        assert_eq!(info.title, "Café Nébula: 星の旅");
        assert_eq!(info.store, Store::Itch);
        assert_eq!(
            info.store_url.as_str(),
            "https://starlight-studio.itch.io/cafe-nebula"
        );
        assert_eq!(info.game_id.as_deref(), Some("1234567"));
        assert_eq!(info.developer.as_deref(), Some("Starlight Studio"));
        assert_eq!(
            info.publisher, None,
            "itch.io has no publisher unless the page lists one"
        );
        assert_eq!(info.release_date.as_deref(), Some("2023-03-12"));
        assert_eq!(info.price.as_deref(), Some("$9.99 (was $14.99)"));
        assert_eq!(
            info.short_description.as_deref(),
            Some("A cozy space-diner management game about serving travellers between the stars.")
        );
        assert_eq!(info.genres, ["Simulation", "Strategy"]);
        assert_eq!(
            info.tags,
            ["Cozy", "Management", "Space"],
            "case-insensitive duplicates are dropped"
        );
        assert_eq!(info.platforms, ["Windows", "Linux"]);
        assert_eq!(info.supported_languages, ["English", "Japanese"]);
        assert_eq!(info.user_rating, Rating::new(4.6, 5.0));
        assert_eq!(info.review_count, Some(1234));
    }

    #[test]
    fn developer_link_extra_links_and_cover_come_from_the_page() {
        let info = extract(FULL, "https://starlight-studio.itch.io/cafe-nebula").unwrap();
        assert_eq!(
            info.developer_link.as_ref().map(Url::as_str),
            Some("https://starlight-studio.itch.io/")
        );
        let links: Vec<&str> = info.developer_links.iter().map(Url::as_str).collect();
        assert_eq!(
            links,
            [
                "https://example.com/",
                "https://www.patreon.com/starlight",
                "https://x.com/starlight"
            ],
            "the Links row first, then known creator sites; itch.io and unknown sites in text are skipped"
        );
        assert_eq!(
            info.cover_url.as_ref().map(Url::as_str),
            Some("https://img.itch.zone/aGVhZGVy/original/header.png")
        );
    }

    #[test]
    fn pages_without_a_header_image_or_links_have_none() {
        let info = extract(FREE, "https://someone.itch.io/tiny").unwrap();
        assert_eq!(info.cover_url, None);
        assert!(info.developer_links.is_empty());
        assert!(
            info.developer_link.is_some(),
            "falls back to the creator's page"
        );
    }

    #[test]
    fn screenshots_are_only_real_unique_game_images() {
        let info = extract(FULL, "https://starlight-studio.itch.io/cafe-nebula").unwrap();
        assert_eq!(
            urls(&info),
            [
                "https://img.itch.zone/aW1hZ2UvMTIzNDU2Ny8x/original/shot1.png",
                "https://img.itch.zone/aW1hZ2UvMTIzNDU2Ny8y/original/shot2.jpg",
                "https://img.itch.zone/aW1hZ2UvMTIzNDU2Ny8z/original/anim.gif",
            ],
            "full-size links, no avatar, cover, description banner, trailer thumbnail, other games' images or duplicates"
        );
    }

    #[test]
    fn other_games_on_the_page_do_not_leak_into_the_result() {
        let info = extract(FULL, "https://starlight-studio.itch.io/cafe-nebula").unwrap();
        assert!(!info.price.as_deref().unwrap().contains("1.00"));
        assert!(urls(&info).iter().all(|u| !u.contains("other")));
    }

    #[test]
    fn a_free_game_with_almost_no_data() {
        let info = extract(FREE, "https://quiet_dev.itch.io/tiny-jam-game").unwrap();
        assert_eq!(info.title, "Tiny Jam Game");
        assert_eq!(info.price.as_deref(), Some("Free"));
        assert_eq!(
            info.developer.as_deref(),
            Some("quiet_dev"),
            "falls back to the account name in the address"
        );
        assert_eq!(info.short_description.as_deref(), Some("Made in 48 hours."));
        assert_eq!(info.game_id, None);
        assert_eq!(info.publisher, None);
        assert_eq!(info.release_date, None);
        assert_eq!(info.user_rating, None);
        assert_eq!(info.review_count, None);
        assert!(info.genres.is_empty() && info.tags.is_empty() && info.platforms.is_empty());
        assert!(info.screenshot_urls.is_empty());
    }

    #[test]
    fn layout_variant_uses_fallbacks() {
        let info = extract(VARIANT, "https://lunar.itch.io/moon-garden").unwrap();
        assert_eq!(
            info.title, "Moon Garden",
            "no h1: og:title with the author suffix removed"
        );
        assert_eq!(info.game_id.as_deref(), Some("42"));
        assert_eq!(info.developer.as_deref(), Some("Lunar & Co, A. Friend"));
        assert_eq!(info.publisher.as_deref(), Some("Moon Press"));
        assert_eq!(info.release_date.as_deref(), Some("2021-01-03"));
        assert_eq!(info.price.as_deref(), Some("Name your own price"));
        assert_eq!(info.user_rating, Rating::new(3.5, 5.0));
        assert_eq!(info.review_count, Some(20));
        assert_eq!(
            info.genres,
            ["Puzzle", "Simulation"],
            "cells without links are split on commas"
        );
        assert_eq!(
            info.platforms,
            ["macOS", "Android", "Web"],
            "from the buy-area icons"
        );
        assert_eq!(
            info.short_description.as_deref(),
            Some("Grow plants on the moon."),
            "from the JSON-LD description"
        );
        let no_ld = VARIANT.replace("\"description\":\"Grow plants on the moon.\",", "");
        let info = extract(&no_ld, "https://lunar.itch.io/moon-garden").unwrap();
        assert_eq!(
            info.short_description.as_deref(),
            Some(
                "Grow plants on the moon, one crater at a time. Water them with comet ice and wait for night."
            ),
            "no meta or JSON-LD description: the first paragraph of the written description"
        );
        let info = extract(VARIANT, "https://lunar.itch.io/moon-garden").unwrap();
        assert_eq!(
            urls(&info),
            [
                "https://img.itch.zone/bW9vbjE=/original/a.webp",
                "https://img.itch.zone/bW9vbjI=/original/b.jpg"
            ],
            "lightbox links without the list wrapper; links to non-images are skipped"
        );
    }

    #[test]
    fn json_ld_fills_gaps() {
        // Remove what the page itself offers so only the JSON-LD block can answer.
        let stripped = VARIANT
            .replace("Rated 3.5 out of 5 stars <br>(20 total ratings)", "")
            .replace("<span class=\"buy_message\">Name your own price</span>", "");
        let info = extract(&stripped, "https://lunar.itch.io/moon-garden").unwrap();
        assert_eq!(info.user_rating, Rating::new(3.5, 5.0));
        assert_eq!(info.review_count, Some(20));
        assert_eq!(info.price.as_deref(), Some("Free"));
    }

    #[test]
    fn titles_lose_site_and_author_decoration_only() {
        assert_eq!(
            page::clean_title("X-Moon by leafo - itch.io", &["leafo"]),
            "X-Moon"
        );
        assert_eq!(page::clean_title("X-Moon by LEAFO", &["leafo"]), "X-Moon");
        assert_eq!(
            page::clean_title("Made by Hand", &["leafo"]),
            "Made by Hand"
        );
        assert_eq!(page::clean_title("  Spaced   Out  ", &[]), "Spaced Out");
        assert_eq!(page::clean_title("日本語 by 作者", &["作者"]), "日本語");
    }

    #[test]
    fn long_descriptions_are_shortened_at_a_word() {
        let long = "word ".repeat(200);
        let short = page::truncate_words(long.trim(), 400);
        assert!(
            short.chars().count() <= 401 && short.ends_with("word…"),
            "{short}"
        );
        assert_eq!(page::truncate_words("short", 400), "short");
    }

    #[test]
    fn restricted_pages_are_reported_not_scraped() {
        for (name, body) in [
            ("login", LOGIN),
            ("password", PASSWORD),
            ("adult", ADULT),
            ("bot check", BOT),
        ] {
            assert_eq!(
                extract(body, "https://dev.itch.io/game").unwrap_err(),
                ScrapeError::AccessRestricted,
                "{name}"
            );
        }
    }

    #[test]
    fn missing_and_unrecognised_pages_have_clear_errors() {
        let err = extract(NOT_FOUND, "https://dev.itch.io/game").unwrap_err();
        assert!(matches!(err, ScrapeError::GameUnavailable(_)), "{err:?}");
        let err = extract(UNKNOWN, "https://dev.itch.io/game").unwrap_err();
        assert!(matches!(err, ScrapeError::Extraction(_)), "{err:?}");
        assert!(matches!(
            extract("", "https://dev.itch.io/game"),
            Err(ScrapeError::Extraction(_))
        ));
        assert!(matches!(
            extract("<<<not html>>>", "https://dev.itch.io/game"),
            Err(ScrapeError::Extraction(_))
        ));
    }

    #[test]
    fn game_pages_that_mention_restricted_words_are_still_scraped() {
        let body = FREE.replace(
            "Made in 48 hours.",
            "Adult content warning, password protected levels, over 18 only.",
        );
        let info = extract(&body, "https://quiet_dev.itch.io/tiny-jam-game").unwrap();
        assert_eq!(info.title, "Tiny Jam Game");
    }

    #[test]
    fn hostile_markup_is_handled() {
        let body = FREE.replace(
            "<h1 class=\"game_title\">Tiny Jam Game</h1>",
            "<h1 class=\"game_title\">  Tiny\n\t Jam  <script>alert(1)</script>Game </h1><a class=\"screenshot_list\"></a><div class=\"screenshot_list\"><a href=\"javascript:alert(1)\"><img src=\"data:image/png;base64,AAAA\"></a><a href=\"file:///etc/passwd.png\"></a></div>",
        );
        let info = extract(&body, "https://quiet_dev.itch.io/tiny-jam-game").unwrap();
        assert!(
            info.screenshot_urls.is_empty(),
            "only http(s) images are accepted: {:?}",
            info.screenshot_urls
        );
        assert!(!info.title.contains('\n'));
    }

    #[test]
    fn extracted_pages_feed_the_shared_output() {
        // The shared model works end to end with the output manager's variables.
        let info = extract(FULL, "https://starlight-studio.itch.io/cafe-nebula").unwrap();
        let text = crate::output::render_info(
            "{title}|{developer}|{price}|{platforms}|{rating}|{review_count}",
            &info,
            &crate::downloader::DownloadOutcome::default(),
            std::time::SystemTime::UNIX_EPOCH,
        );
        assert_eq!(
            text,
            "Café Nébula: 星の旅|Starlight Studio|$9.99 (was $14.99)|Windows, Linux|4.6/5 (92%)|1234"
        );
    }

    // ---- live (manual) ----

    /// Needs internet access to itch.io: `cargo test -- --ignored live_itch`.
    #[tokio::test]
    #[ignore = "requires network access to itch.io"]
    async fn live_itch_game_page() {
        let http = HttpClient::new().unwrap();
        let g = game("https://leafo.itch.io/x-moon");
        let page = ItchScraper.fetch_page(&http, &g).await.unwrap();
        let info = ItchScraper.extract(&page, &g).unwrap();
        assert_eq!(info.title, "X-Moon");
        assert_eq!(info.game_id.as_deref(), Some("3"));
        eprintln!("{info:#?}");
    }
}
