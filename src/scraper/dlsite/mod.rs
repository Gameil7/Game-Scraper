//! DLsite scraper.
//!
//! Data comes from the public `product.json` endpoint of the product's DLsite
//! section. Only that JSON is read: the HTML product pages of adult sections sit
//! behind an age check, and Game Scraper never tries to pass age checks, logins or
//! verification pages (it reports them as errors instead).

mod product;

use reqwest::Url;

use super::StoreScraper;
use super::common::{GameRef, UrlError, normalized_host};
use super::error::ScrapeError;
use super::http::{FetchedPage, HttpClient};
use crate::models::{GameInfo, Store};

pub struct DlsiteScraper;

/// Product codes are two letters plus 6-10 digits (`RJ`, `RE`, `VJ`, `BJ`, ...),
/// or `d_` plus digits for older DLsite Pro products. Returns the canonical form.
fn parse_product_code(segment: &str) -> Option<String> {
    let code = segment.strip_suffix(".html").unwrap_or(segment);
    if let Some(digits) = code.strip_prefix("d_").or_else(|| code.strip_prefix("D_")) {
        let valid = (5..=10).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit());
        return valid.then(|| format!("d_{digits}"));
    }
    let (letters, digits) = code.split_at_checked(2)?;
    let valid = letters.bytes().all(|b| b.is_ascii_alphabetic())
        && (6..=10).contains(&digits.len())
        && digits.bytes().all(|b| b.is_ascii_digit());
    valid.then(|| code.to_ascii_uppercase())
}

impl StoreScraper for DlsiteScraper {
    fn store(&self) -> Store {
        Store::DlSite
    }

    /// Accepts product pages of any DLsite section, e.g.
    /// `https://www.dlsite.com/maniax/work/=/product_id/RJ01645156.html`,
    /// including announce pages, mobile (`-touch`) sections and affiliate links
    /// that carry the code after an `id` segment.
    fn parse_url(&self, url: &Url) -> Result<GameRef, UrlError> {
        match normalized_host(url).as_deref() {
            Some("www.dlsite.com" | "dlsite.com") => {}
            Some(host) if host.ends_with("dlsite.com") => {
                return Err(UrlError::NotAGamePage(Store::DlSite));
            }
            _ => return Err(UrlError::UnsupportedStore),
        }
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        let id = segments
            .windows(2)
            .filter(|w| matches!(w[0], "product_id" | "id"))
            .find_map(|w| parse_product_code(w[1]))
            .ok_or(UrlError::NotAGamePage(Store::DlSite))?;
        Ok(GameRef {
            store: Store::DlSite,
            url: url.clone(),
            id: Some(id),
        })
    }

    /// Fetches the product JSON (one request). Login, age-check and block
    /// responses are reported as [`ScrapeError::AccessRestricted`].
    async fn fetch_page(
        &self,
        http: &HttpClient,
        game: &GameRef,
    ) -> Result<FetchedPage, ScrapeError> {
        let id = game
            .id
            .as_deref()
            .ok_or_else(|| ScrapeError::Extraction("missing DLsite product ID".into()))?;
        let url = product::api_url(&product::site_of(&game.url), id)?;
        let page = match http.get_page(&url).await {
            Err(ScrapeError::HttpStatus {
                status: 401 | 403, ..
            }) => {
                return Err(ScrapeError::AccessRestricted);
            }
            other => other?,
        };
        // Fail early on empty or restricted responses.
        product::product_object(&page.body, id)?;
        Ok(page)
    }

    fn extract(&self, page: &FetchedPage, game: &GameRef) -> Result<GameInfo, ScrapeError> {
        let id = game
            .id
            .as_deref()
            .ok_or_else(|| ScrapeError::Extraction("missing DLsite product ID".into()))?;
        let product = product::product_object(&page.body, id)?;
        product::build_game(&product, game)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = include_str!("../../../fixtures/dlsite/product_full.json");
    const COMMERCIAL: &str = include_str!("../../../fixtures/dlsite/product_commercial.json");
    const MINIMAL: &str = include_str!("../../../fixtures/dlsite/product_minimal.json");
    const EMPTY: &str = include_str!("../../../fixtures/dlsite/product_empty.json");
    const WEB_PAGE: &str = include_str!("../../../fixtures/dlsite/age_check_page.html");

    fn parse(s: &str) -> Result<GameRef, UrlError> {
        DlsiteScraper.parse_url(&Url::parse(s).unwrap())
    }

    fn game(url: &str) -> GameRef {
        parse(url).unwrap()
    }

    fn page(body: &str) -> FetchedPage {
        FetchedPage {
            final_url: Url::parse("https://www.dlsite.com/maniax/api/=/product.json").unwrap(),
            body: body.to_owned(),
            related: Vec::new(),
        }
    }

    fn extract(body: &str, id: &str) -> Result<GameInfo, ScrapeError> {
        let g = game(&format!(
            "https://www.dlsite.com/maniax/work/=/product_id/{id}.html"
        ));
        DlsiteScraper.extract(&page(body), &g)
    }

    // ---- URL parsing ----

    #[test]
    fn accepts_work_pages_of_any_section_and_code_prefix() {
        let cases = [
            (
                "https://www.dlsite.com/maniax/work/=/product_id/RJ01645156.html",
                "RJ01645156",
            ),
            (
                "https://www.dlsite.com/maniax/work/=/product_id/rj01012345.html",
                "RJ01012345",
            ),
            (
                "https://www.dlsite.com/home/work/=/product_id/RJ123456.html?locale=en_US",
                "RJ123456",
            ),
            (
                "https://www.dlsite.com/home/work/=/product_id/RE123456.html",
                "RE123456",
            ),
            (
                "https://www.dlsite.com/pro/work/=/product_id/VJ012345.html",
                "VJ012345",
            ),
            (
                "https://www.dlsite.com/girls/work/=/product_id/BJ012345.html#reviews",
                "BJ012345",
            ),
            (
                "https://dlsite.com/maniax/work/=/product_id/RJ123456",
                "RJ123456",
            ),
            (
                "https://www.dlsite.com/maniax/work/=/product_id/RJ123456.html/",
                "RJ123456",
            ),
            (
                "https://www.dlsite.com/maniax-touch/work/=/product_id/RJ123456.html",
                "RJ123456",
            ),
            (
                "https://www.dlsite.com/maniax/announce/=/product_id/RJ123456.html",
                "RJ123456",
            ),
            (
                "https://www.dlsite.com/work/=/product_id/RJ123456.html",
                "RJ123456",
            ),
            (
                "https://www.dlsite.com/maniax/dlaf/=/link/work/aid/x/id/RJ123456.html",
                "RJ123456",
            ),
            (
                "https://www.dlsite.com/pro/work/=/product_id/d_123456.html",
                "d_123456",
            ),
        ];
        for (url, id) in cases {
            let g = parse(url).unwrap_or_else(|e| panic!("{url}: {e:?}"));
            assert_eq!(
                (g.store, g.id.as_deref()),
                (Store::DlSite, Some(id)),
                "{url}"
            );
        }
    }

    #[test]
    fn rejects_other_pages_and_hosts() {
        let not_game = Err(UrlError::NotAGamePage(Store::DlSite));
        assert_eq!(parse("https://www.dlsite.com/maniax/"), not_game);
        assert_eq!(
            parse("https://www.dlsite.com/maniax/work/=/product_id/"),
            not_game
        );
        assert_eq!(
            parse("https://www.dlsite.com/maniax/work/=/product_id/abc.html"),
            not_game
        );
        assert_eq!(
            parse("https://www.dlsite.com/maniax/work/=/product_id/RJ12.html"),
            not_game
        );
        assert_eq!(
            parse("https://www.dlsite.com/maniax/work/=/product_id/RJ12345678901.html"),
            not_game
        );
        assert_eq!(
            parse("https://www.dlsite.com/maniax/work/=/maker_id/RG123456.html"),
            not_game
        );
        assert_eq!(
            parse("https://www.dlsite.com/maniax/circle/profile/=/maker_id/RG18966.html"),
            not_game
        );
        assert_eq!(parse("https://play.dlsite.com/work/RJ123456"), not_game);
        assert_eq!(
            parse("https://example.com/work/=/product_id/RJ123456.html"),
            Err(UrlError::UnsupportedStore)
        );
    }

    #[test]
    fn builds_the_documented_endpoint_urls() {
        let g = game("https://www.dlsite.com/maniax/work/=/product_id/RJ266116.html");
        assert_eq!(product::site_of(&g.url), "maniax");
        assert_eq!(
            product::api_url("maniax", "RJ266116").unwrap().as_str(),
            "https://www.dlsite.com/maniax/api/=/product.json?workno=RJ266116&locale=en_US"
        );
        assert_eq!(
            product::canonical_store_url("home", "RE1")
                .unwrap()
                .as_str(),
            "https://www.dlsite.com/home/work/=/product_id/RE1.html"
        );
        let touch = game("https://www.dlsite.com/home-touch/work/=/product_id/RJ123456.html");
        assert_eq!(product::site_of(&touch.url), "home");
        let no_site = game("https://www.dlsite.com/work/=/product_id/RJ123456.html");
        assert_eq!(product::site_of(&no_site.url), "maniax");
    }

    // ---- extraction ----

    #[test]
    fn extracts_a_full_product() {
        let info = extract(FULL, "RJ000001").unwrap();
        assert_eq!(info.title, "Sample Quest");
        assert_eq!(info.store, Store::DlSite);
        assert_eq!(
            info.store_url.as_str(),
            "https://www.dlsite.com/maniax/work/=/product_id/RJ000001.html"
        );
        assert_eq!(info.game_id.as_deref(), Some("RJ000001"));
        assert_eq!(info.developer.as_deref(), Some("Sample Circle EN"));
        assert!(info.publisher.is_none(), "label_name is null");
        assert_eq!(info.release_date.as_deref(), Some("2020-10-30"));
        assert_eq!(
            info.price.as_deref(),
            Some("$10.50 (-30%, regular price $15.00)")
        );
        assert_eq!(info.genres, ["Role-playing"]);
        assert_eq!(info.tags, ["Female Protagonist", "Dungeon Crawler"]);
        assert_eq!(info.supported_languages, ["Japanese", "English"]);
        assert_eq!(info.platforms, ["PC"]);
    }

    #[test]
    fn circle_link_and_cover_are_built_from_the_json() {
        let info = extract(FULL, "RJ000001").unwrap();
        assert_eq!(
            info.developer_link.as_ref().map(Url::as_str),
            Some("https://www.dlsite.com/maniax/circle/profile/=/maker_id/RG00001")
        );
        assert_eq!(
            info.cover_url.as_ref().map(Url::as_str),
            Some("https://img.dlsite.jp/modpub/images2/work/doujin/RJ001000/RJ000001_img_main.jpg")
        );
        let bare = extract(MINIMAL, "RJ000002");
        if let Ok(bare) = bare {
            assert_eq!(bare.cover_url, None);
        }
    }

    #[test]
    fn description_is_plain_text() {
        let info = extract(FULL, "RJ000001").unwrap();
        let d = info.short_description.unwrap();
        assert_eq!(d, r#"A short blurb with "quotes" & more."#);
    }

    #[test]
    fn screenshots_are_samples_only_resolved_and_deduplicated() {
        let info = extract(FULL, "RJ000001").unwrap();
        let urls: Vec<&str> = info.screenshot_urls.iter().map(Url::as_str).collect();
        assert_eq!(
            urls,
            [
                "https://img.dlsite.jp/modpub/images2/work/doujin/RJ001000/RJ000001_img_smp1.jpg",
                "https://img.dlsite.jp/modpub/images2/work/doujin/RJ001000/RJ000001_img_smp2.jpg",
            ],
            "cover, thumbnails, banner and logo excluded; duplicate dropped; // resolved to https"
        );
    }

    #[test]
    fn rating_is_computed_from_star_counts() {
        let info = extract(FULL, "RJ000001").unwrap();
        assert_eq!(info.review_count, Some(30_040));
        let r = info.user_rating.unwrap();
        assert_eq!(r.scale(), 5.0);
        assert!((r.score() - 4.747).abs() < 0.01, "{}", r.score());
    }

    #[test]
    fn commercial_product_with_label_and_language_editions() {
        let info = extract(COMMERCIAL, "RE000002").unwrap();
        assert_eq!(info.publisher.as_deref(), Some("Example Label"));
        assert_eq!(
            info.developer.as_deref(),
            Some("Studio JP"),
            "falls back to maker_name"
        );
        assert_eq!(
            info.price.as_deref(),
            Some("¥1,694"),
            "falls back to yen without a locale price"
        );
        assert!(
            info.genres.is_empty(),
            "unknown work type codes are not shown raw"
        );
        assert_eq!(info.supported_languages, ["Japanese", "Korean", "English"]);
        assert_eq!(info.release_date.as_deref(), Some("2022-01-05"));
        assert!(info.user_rating.is_none(), "ratings hidden by is_show_rate");
        assert!(info.review_count.is_none());
        assert!(info.screenshot_urls.is_empty());
    }

    #[test]
    fn missing_fields_are_handled() {
        let info = extract(MINIMAL, "RJ000003").unwrap();
        assert_eq!(info.title, "Bare Minimum");
        assert_eq!(info.price.as_deref(), Some("Free"));
        assert!(info.developer.is_none() && info.publisher.is_none());
        assert!(info.release_date.is_none() && info.short_description.is_none());
        assert!(
            info.genres.is_empty() && info.tags.is_empty() && info.supported_languages.is_empty()
        );
        assert!(info.platforms.is_empty());
        assert!(info.user_rating.is_none() && info.review_count.is_none());
        assert!(info.screenshot_urls.is_empty());
    }

    #[test]
    fn unavailable_products_fail_clearly() {
        for body in [EMPTY, "null", "{}", r#"[null]"#] {
            let err = extract(body, "RJ999999").unwrap_err();
            assert!(
                matches!(err, ScrapeError::GameUnavailable(_)),
                "{body:?}: {err:?}"
            );
            assert!(err.to_string().contains("RJ999999"));
        }
    }

    #[test]
    fn web_pages_instead_of_json_are_access_restrictions() {
        assert_eq!(
            extract(WEB_PAGE, "RJ000001").unwrap_err(),
            ScrapeError::AccessRestricted
        );
        assert_eq!(
            extract("  <html></html>", "RJ000001").unwrap_err(),
            ScrapeError::AccessRestricted
        );
    }

    #[test]
    fn malformed_responses_are_errors_not_panics() {
        for body in ["", "{", "[", "12", "\"text\"", "[1,2]"] {
            assert!(extract(body, "RJ000001").is_err(), "{body:?}");
        }
        let no_title = r#"[{"workno":"RJ000001","work_name":"  "}]"#;
        assert!(matches!(
            extract(no_title, "RJ000001").unwrap_err(),
            ScrapeError::Extraction(_)
        ));
    }

    #[test]
    fn numbers_encoded_as_strings_are_accepted() {
        let body = r#"[{"workno":"RJ000001","work_name":"X","locale_price":{"en_US":"4.5"},"rate_average_star":"45","rate_count_detail":{}}]"#;
        let info = extract(body, "RJ000001").unwrap();
        assert_eq!(info.price.as_deref(), Some("$4.50"));
        assert_eq!(info.user_rating.unwrap().score(), 4.5);
    }

    #[test]
    fn picks_the_matching_product_from_an_array() {
        let body = r#"[{"workno":"RJ000009","work_name":"Other"},{"workno":"RJ000001","work_name":"Wanted"}]"#;
        assert_eq!(extract(body, "RJ000001").unwrap().title, "Wanted");
    }

    // ---- live (manual) ----

    /// Needs internet access to DLsite: `cargo test -- --ignored live_dlsite`.
    #[tokio::test]
    #[ignore = "requires network access to www.dlsite.com"]
    async fn live_dlsite_product() {
        let http = HttpClient::new().unwrap();
        let g = game("https://www.dlsite.com/maniax/work/=/product_id/RJ266116.html");
        let page = DlsiteScraper.fetch_page(&http, &g).await.unwrap();
        let info = DlsiteScraper.extract(&page, &g).unwrap();
        assert_eq!(info.game_id.as_deref(), Some("RJ266116"));
        assert!(!info.screenshot_urls.is_empty());
        eprintln!("{info:#?}");
    }
}
