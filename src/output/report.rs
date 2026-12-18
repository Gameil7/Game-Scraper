//! Turns a scraped game into the values for the text template.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::downloader::DownloadOutcome;
use reqwest::Url;

use crate::models::{GameInfo, Rating, Store};

pub const NOT_AVAILABLE: &str = "N/A";
/// Shown for `{version}` when the store gives no game version.
const DEFAULT_VERSION: &str = "1.0";

/// The variable names a template may use; checked by the tests.
#[cfg(test)]
pub const VARIABLES: [&str; 26] = [
    "title",
    "store",
    "store_url",
    "game_id",
    "developer",
    "dev_link",
    "dev_links",
    "publisher",
    "pub_link",
    "version",
    "censored",
    "release_date",
    "price",
    "genres",
    "tags",
    "languages",
    "platforms",
    "rating",
    "review_count",
    "description",
    "about",
    "screenshots",
    "screenshots_downloaded",
    "screenshot_failures",
    "date_scraped",
    "scrape_status",
];

/// Single-line text: control characters (including line breaks) become spaces.
fn line(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The long description: line breaks are kept, other control characters are removed.
fn about_text(info: &GameInfo) -> String {
    let cleaned: String = info
        .about
        .as_deref()
        .unwrap_or("")
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        NOT_AVAILABLE.to_owned()
    } else {
        cleaned.to_owned()
    }
}

fn text_or_na(text: Option<&str>) -> String {
    text.map(line)
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| NOT_AVAILABLE.to_owned())
}

fn list_or_na(items: &[String]) -> String {
    let items: Vec<String> = items
        .iter()
        .map(|i| line(i))
        .filter(|i| !i.is_empty())
        .collect();
    if items.is_empty() {
        NOT_AVAILABLE.to_owned()
    } else {
        items.join(", ")
    }
}

fn rating_text(rating: Option<Rating>, label: Option<&str>) -> String {
    let Some(rating) = rating else {
        return text_or_na(label);
    };
    let percent = rating.percent();
    // Small scales (stars) are shown as score/scale; large ones (review totals) as a percentage only.
    let measure = if rating.scale() <= 10.0 {
        format!(
            "{:.1}/{:.0} ({percent:.0}%)",
            rating.score(),
            rating.scale()
        )
    } else {
        format!("{percent:.0}%")
    };
    match label.map(line).filter(|l| !l.is_empty()) {
        Some(label) => format!("{label} - {measure}"),
        None => measure,
    }
}

/// The site a link belongs to, such as `itch.io` for `https://scarletpaper.itch.io/`:
/// the last two parts of the host (three for `co.jp`-style endings).
fn get_site_name(url: &Url) -> Option<String> {
    let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() < 2 || parts.iter().any(|p| p.is_empty()) {
        return Some(host);
    }
    let second_level = ["co", "com", "ne", "or", "ac", "go"].contains(&parts[parts.len() - 2]);
    let keep = if parts.len() >= 3 && parts[parts.len() - 1].len() == 2 && second_level {
        3
    } else {
        2
    };
    let site_name = parts[parts.len() - keep..].join(".");
    Some(match site_name.as_str() {
        "steampowered.com" => "STEAM".to_string(),
        "itch.io" => "Itch".to_string(),
        "dlsite.com" => "DLsite".to_string(),
        _ => {
            let name = site_name.split('.').next()?;
            let mut chars = name.chars();

            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => return Some(site_name),
            }
        }
    })
}

/// All developer links as `[URL='link']site[/URL]`, one per website, separated
/// by ` - `. The developer's store page comes first, then the extra links;
/// duplicates and unusable links are dropped.
fn dev_links_text(info: &GameInfo) -> String {
    let mut seen: Vec<String> = Vec::new();
    let mut items: Vec<String> = Vec::new();
    for url in info.developer_link.iter().chain(&info.developer_links) {
        let Some(site) = get_site_name(url) else {
            continue;
        };
        if seen.contains(&site) {
            continue;
        }
        items.push(format!("[URL='{url}']{site}[/URL]"));
        seen.push(site);
    }
    if items.is_empty() {
        String::new()
    } else {
        items.join(" - ")
    }
}

/// `[url="link"]website[/url]` for the publisher's website, if there is one.
fn pub_link_text(info: &GameInfo) -> Option<String> {
    info.publisher_link
        .as_ref()
        .and_then(|url| get_site_name(url).map(|site| format!("[url=\"{url}\"]{site}[/url]")))
}

/// Steam only, and only when the game has a publisher: a line break and
/// `[b]Publishers[/b]: names - [url="site"]website[/url]`. Empty otherwise, so
/// it can sit at the end of another line in a template.
fn publishers_text(info: &GameInfo) -> String {
    let names = info
        .publisher
        .as_deref()
        .map(line)
        .filter(|n| !n.is_empty());
    match (info.store, names) {
        (Store::Steam, Some(names)) => {
            let mut text = format!("\n[b]Publisher[/b]: {names}");
            if let Some(link) = pub_link_text(info) {
                text.push_str(" - ");
                text.push_str(&link);
            }
            text
        }
        _ => String::new(),
    }
}

fn status_text(outcome: &DownloadOutcome) -> String {
    let mut warnings = Vec::new();
    if !outcome.failures.is_empty() {
        warnings.push(format!(
            "{} of {} screenshots could not be downloaded",
            outcome.failures.len(),
            outcome.total
        ));
    }
    if !outcome.dev_media_failures.is_empty() {
        warnings.push(format!(
            "{} developer images could not be downloaded",
            outcome.dev_media_failures.len()
        ));
    }
    if let Some(reason) = &outcome.cover_failure {
        warnings.push(format!(
            "the cover image could not be downloaded ({})",
            line(reason)
        ));
    }
    if warnings.is_empty() {
        "Completed".to_owned()
    } else {
        format!("Completed with warnings: {}", warnings.join("; "))
    }
}

/// Builds every template variable. Missing data is `N/A`.
pub fn variables(
    info: &GameInfo,
    outcome: &DownloadOutcome,
    scraped_at: SystemTime,
) -> Vec<(&'static str, String)> {
    let screenshot_names: Vec<String> = outcome
        .saved
        .iter()
        .filter_map(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .collect();
    let failures: Vec<String> = outcome
        .failures
        .iter()
        .map(|f| format!("#{} {} - {}", f.index, line(&f.url), line(&f.reason)))
        .collect();
    let screenshots_downloaded = if outcome.total == 0 {
        NOT_AVAILABLE.to_owned()
    } else {
        format!("{}/{}", outcome.saved.len(), outcome.total)
    };

    vec![
        ("title", text_or_na(Some(&info.title))),
        ("store", info.store.name().to_owned()),
        ("store_url", info.store_url.to_string()),
        ("game_id", text_or_na(info.game_id.as_deref())),
        ("developer", text_or_na(info.developer.as_deref())),
        (
            "dev_link",
            text_or_na(info.developer_link.as_ref().map(Url::as_str)),
        ),
        ("dev_links", dev_links_text(info)),
        ("publisher", publishers_text(info)),
        (
            "pub_link",
            pub_link_text(info).unwrap_or_else(|| NOT_AVAILABLE.to_owned()),
        ),
        (
            "version",
            text_or_na(Some(info.version.as_deref().unwrap_or(DEFAULT_VERSION))),
        ),
        (
            "censored",
            if info.store == Store::DlSite {
                "Yes"
            } else {
                "No"
            }
            .to_owned(),
        ),
        ("release_date", text_or_na(info.release_date.as_deref())),
        ("price", text_or_na(info.price.as_deref())),
        ("genres", list_or_na(&info.genres)),
        ("tags", list_or_na(&info.tags)),
        ("languages", list_or_na(&info.supported_languages)),
        ("platforms", list_or_na(&info.platforms)),
        (
            "rating",
            rating_text(info.user_rating, info.review_summary.as_deref()),
        ),
        (
            "review_count",
            info.review_count
                .map_or_else(|| NOT_AVAILABLE.to_owned(), |n| n.to_string()),
        ),
        ("description", text_or_na(info.short_description.as_deref())),
        ("about", about_text(info)),
        (
            "screenshots",
            if screenshot_names.is_empty() {
                NOT_AVAILABLE.to_owned()
            } else {
                screenshot_names.join(" - ")
            },
        ),
        ("screenshots_downloaded", screenshots_downloaded),
        (
            "screenshot_failures",
            if failures.is_empty() {
                NOT_AVAILABLE.to_owned()
            } else {
                failures.join("\n")
            },
        ),
        ("date_scraped", format_utc(scraped_at)),
        ("scrape_status", status_text(outcome)),
    ]
}

/// `YYYY-MM-DD`. UTC is used because the local time zone is not
/// available without extra dependencies.
pub fn format_utc(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);

    let days = secs.div_euclid(86_400);
    let (year, month, day) = civil_from_days(days);

    format!("{year:04}-{month:02}-{day:02}")
}

/// Days since 1970-01-01 to (year, month, day); Howard Hinnant's civil-date algorithm.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use reqwest::Url;

    use super::*;
    use crate::downloader::ScreenshotFailure;
    use crate::models::Store;

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn get<'a>(vars: &'a [(&str, String)], name: &str) -> &'a str {
        &vars
            .iter()
            .find(|(k, _)| *k == name)
            .unwrap_or_else(|| panic!("no variable {name}"))
            .1
    }

    fn info() -> GameInfo {
        GameInfo::new(
            "Portal 2",
            Store::Steam,
            Url::parse("https://store.steampowered.com/app/620/").unwrap(),
        )
    }

    #[test]
    fn formats_utc_dates() {
        assert_eq!(format_utc(at(0)), "1970-01-01");
        assert_eq!(format_utc(at(951_782_400)), "2000-02-29", "leap day");
        assert_eq!(format_utc(at(1_700_000_000)), "2023-11-14");
        assert_eq!(format_utc(at(1_798_761_599)), "2026-12-31");
        assert_eq!(format_utc(at(4_102_444_800)), "2100-01-01");
    }

    #[test]
    fn missing_fields_are_na() {
        let vars = variables(&info(), &DownloadOutcome::default(), at(0));
        for name in [
            "game_id",
            "developer",
            "dev_link",
            "release_date",
            "price",
            "genres",
            "tags",
            "languages",
            "platforms",
            "rating",
            "review_count",
            "description",
            "about",
            "screenshots",
            "screenshots_downloaded",
            "screenshot_failures",
        ] {
            assert_eq!(get(&vars, name), "N/A", "{name}");
        }
        assert_eq!(get(&vars, "publisher"), "", "publisher");
        assert_eq!(get(&vars, "title"), "Portal 2");
        assert_eq!(get(&vars, "store"), "Steam");
        assert_eq!(
            get(&vars, "store_url"),
            "https://store.steampowered.com/app/620/"
        );
        assert_eq!(get(&vars, "scrape_status"), "Completed");
        assert_eq!(
            get(&vars, "version"),
            "1.0",
            "default when no version is known"
        );
        assert_eq!(get(&vars, "censored"), "No");
        for name in VARIABLES {
            assert!(
                vars.iter().any(|(k, _)| *k == name),
                "{name} is documented but not produced"
            );
        }
        assert_eq!(vars.len(), VARIABLES.len());
    }

    #[test]
    fn fills_every_field_and_keeps_international_text() {
        let mut g = info();
        g.title = "ポータル２ — Ünïcödé".into();
        g.game_id = Some("620".into());
        g.developer = Some("Valve".into());
        g.short_description = Some("Line one\nline two\t\u{7}end".into());
        g.add_genre("Action");
        g.add_genre("Adventure");
        g.add_tag("パズル");
        g.add_language("日本語");
        g.add_platform("Windows");
        g.review_count = Some(1000);
        g.user_rating = Rating::new(900.0, 1000.0);
        g.review_summary = Some("Very Positive".into());
        let outcome = DownloadOutcome {
            total: 3,
            saved: vec![
                PathBuf::from("/x/Screenshots/01.jpg"),
                PathBuf::from("/x/Screenshots/02.png"),
            ],
            cover: None,
            cover_failure: None,
            failures: vec![ScreenshotFailure {
                index: 2,
                url: "https://a/b.png".into(),
                reason: "HTTP 404".into(),
            }],
            ..Default::default()
        };
        let vars = variables(&g, &outcome, at(1_700_000_000));
        assert_eq!(get(&vars, "title"), "ポータル２ — Ünïcödé");
        assert_eq!(get(&vars, "genres"), "Action, Adventure");
        assert_eq!(get(&vars, "tags"), "パズル");
        assert_eq!(get(&vars, "languages"), "日本語");
        assert_eq!(get(&vars, "platforms"), "Windows");
        assert_eq!(get(&vars, "rating"), "Very Positive - 90%");
        assert_eq!(get(&vars, "review_count"), "1000");
        assert_eq!(get(&vars, "description"), "Line one line two end");
        assert_eq!(get(&vars, "screenshots"), "01.jpg - 02.png");
        assert_eq!(get(&vars, "screenshots_downloaded"), "2/3");
        assert_eq!(
            get(&vars, "screenshot_failures"),
            "#2 https://a/b.png - HTTP 404"
        );
        assert_eq!(
            get(&vars, "scrape_status"),
            "Completed with warnings: 1 of 3 screenshots could not be downloaded"
        );
        assert_eq!(get(&vars, "date_scraped"), "2023-11-14");
    }

    #[test]
    fn developer_links_version_and_censored_are_filled_from_the_game() {
        let mut g = info();
        g.developer_link = Url::parse("https://dev.example/").ok();
        g.add_developer_link(Url::parse("https://www.patreon.com/dev").unwrap());
        g.add_developer_link(Url::parse("https://x.com/dev").unwrap());
        g.version = Some("v2.3".into());
        let vars = variables(&g, &DownloadOutcome::default(), UNIX_EPOCH);
        assert_eq!(get(&vars, "dev_link"), "https://dev.example/");
        assert_eq!(
            get(&vars, "dev_links"),
            "[URL='https://dev.example/']Dev[/URL] - \
             [URL='https://www.patreon.com/dev']Patreon[/URL] - \
             [URL='https://x.com/dev']X[/URL]"
        );
        assert_eq!(get(&vars, "version"), "v2.3");
        assert_eq!(get(&vars, "censored"), "No");

        g.store = Store::DlSite;
        let vars = variables(&g, &DownloadOutcome::default(), UNIX_EPOCH);
        assert_eq!(get(&vars, "censored"), "Yes");
    }

    #[test]
    fn dev_links_use_one_link_per_website_and_the_site_name() {
        let url = |s: &str| Url::parse(s).unwrap();
        let mut g = info();
        g.developer_link = Some(url("https://scarletpaper.itch.io/"));
        g.add_developer_link(url("https://other.itch.io/"));
        g.add_developer_link(url("https://www.patreon.com/a"));
        g.add_developer_link(url("https://www.patreon.com/b"));
        g.add_developer_link(url("https://ci-en.dlsite.com/creator/1"));
        g.add_developer_link(url("https://example.co.jp/x"));
        let vars = variables(&g, &DownloadOutcome::default(), UNIX_EPOCH);
        assert_eq!(
            get(&vars, "dev_links"),
            "[URL='https://scarletpaper.itch.io/']Itch[/URL] - \
             [URL='https://www.patreon.com/a']Patreon[/URL] - \
             [URL='https://ci-en.dlsite.com/creator/1']DLsite[/URL] - \
             [URL='https://example.co.jp/x']Example[/URL]"
        );
        let one = Url::parse("https://valvesoftware.com/").unwrap();
        g.developer_link = None;
        g.developer_links = vec![one];
        let vars = variables(&g, &DownloadOutcome::default(), UNIX_EPOCH);
        assert_eq!(
            get(&vars, "dev_links"),
            "[URL='https://valvesoftware.com/']Valvesoftware[/URL]"
        );
    }

    #[test]
    fn steam_publishers_and_the_website_link_form_one_bbcode_line() {
        let mut g = info();
        g.publisher = Some("Kagura".into());
        g.publisher_link = Url::parse("https://kagura.com/").ok();
        let vars = variables(&g, &DownloadOutcome::default(), UNIX_EPOCH);
        assert_eq!(
            get(&vars, "publisher"),
            "\n[b]Publisher[/b]: Kagura - [url=\"https://kagura.com/\"]Kagura[/url]"
        );
        assert_eq!(
            get(&vars, "pub_link"),
            "[url=\"https://kagura.com/\"]Kagura[/url]"
        );

        g.publisher_link = None;
        let vars = variables(&g, &DownloadOutcome::default(), UNIX_EPOCH);
        assert_eq!(get(&vars, "publisher"), "\n[b]Publisher[/b]: Kagura");
        assert_eq!(get(&vars, "pub_link"), "N/A");

        g.publisher = None;
        let vars = variables(&g, &DownloadOutcome::default(), UNIX_EPOCH);
        assert_eq!(get(&vars, "publisher"), "", "no publisher, no line");

        g.publisher = Some("Kagura".into());
        g.store = Store::Itch;
        let vars = variables(&g, &DownloadOutcome::default(), UNIX_EPOCH);
        assert_eq!(get(&vars, "publisher"), "", "Steam only");
    }

    #[test]
    fn a_failed_cover_shows_as_a_warning() {
        let outcome = DownloadOutcome {
            cover_failure: Some("HTTP 404".into()),
            ..Default::default()
        };
        assert_eq!(
            status_text(&outcome),
            "Completed with warnings: the cover image could not be downloaded (HTTP 404)"
        );
    }

    #[test]
    fn about_keeps_line_breaks_and_media_failures_warn() {
        let mut g = info();
        g.about = Some("A\n\n[dev_img_1]\n\nB\u{7}".into());
        let outcome = DownloadOutcome {
            dev_media_failures: vec!["#1 HTTP 404".into()],
            ..Default::default()
        };
        let vars = variables(&g, &outcome, SystemTime::UNIX_EPOCH);
        assert_eq!(get(&vars, "about"), "A\n\n[dev_img_1]\n\nB");
        assert_eq!(
            get(&vars, "scrape_status"),
            "Completed with warnings: 1 developer images could not be downloaded"
        );
    }

    #[test]
    fn star_ratings_show_score_and_percentage() {
        assert_eq!(rating_text(Rating::new(4.5, 5.0), None), "4.5/5 (90%)");
        assert_eq!(rating_text(None, Some("Mixed")), "Mixed");
        assert_eq!(rating_text(None, None), "N/A");
    }
}
