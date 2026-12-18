//! Parsing of Steam's public `appdetails` JSON.
//!
//! Everything is read through `serde_json::Value` with tolerant accessors:
//! Steam omits fields freely and some values change type (for example
//! `required_age` is sometimes a number and sometimes a string).

use reqwest::Url;
use scraper::Html;
use serde_json::Value;

use crate::models::{GameInfo, Store, iso_date};
use crate::scraper::common::GameRef;
use crate::scraper::error::ScrapeError;

/// Games asking for this age or higher are treated as age-gated and skipped.
/// This is a conservative heuristic: Steam's own gate is based on content
/// descriptors that this endpoint does not fully expose.
const AGE_GATE_FROM: u64 = 17;

pub fn details_url(app_id: &str) -> Result<Url, ScrapeError> {
    Url::parse(&format!(
        "https://store.steampowered.com/api/appdetails?appids={app_id}&l=english"
    ))
    .map_err(|e| ScrapeError::Extraction(format!("bad appdetails URL: {e}")))
}

pub fn canonical_store_url(app_id: &str) -> Result<Url, ScrapeError> {
    Url::parse(&format!("https://store.steampowered.com/app/{app_id}/"))
        .map_err(|e| ScrapeError::Extraction(format!("bad store URL: {e}")))
}

/// Finds the `data` object for `app_id`, or explains why there is none.
pub fn app_data(body: &str, app_id: &str) -> Result<Value, ScrapeError> {
    let mut root: Value = serde_json::from_str(body)
        .map_err(|e| ScrapeError::Extraction(format!("Steam returned invalid JSON ({e})")))?;
    if !root.is_object() {
        return Err(ScrapeError::Extraction(
            "Steam returned an unexpected response".into(),
        ));
    }
    let unavailable = || {
        ScrapeError::GameUnavailable(format!(
            "Steam has no public store data for app {app_id}. \
             It may be removed, not yet released, or unavailable in your region."
        ))
    };
    let mut entry = root
        .get_mut(app_id)
        .map(Value::take)
        .ok_or_else(unavailable)?;
    if entry.get("success").and_then(Value::as_bool) != Some(true) {
        return Err(unavailable());
    }
    let data = entry
        .get_mut("data")
        .map(Value::take)
        .filter(Value::is_object)
        .ok_or_else(unavailable)?;

    if required_age(&data) >= AGE_GATE_FROM {
        return Err(ScrapeError::AgeRestricted);
    }
    Ok(data)
}

fn required_age(data: &Value) -> u64 {
    match data.get("required_age") {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

pub fn build_game(data: &Value, game: &GameRef) -> Result<GameInfo, ScrapeError> {
    let app_id = game
        .id
        .as_deref()
        .ok_or_else(|| ScrapeError::Extraction("missing Steam app ID".into()))?;

    let title = text(data, "name")
        .map(|t| plain_text(&t))
        .filter(|t| !t.is_empty())
        .ok_or_else(|| ScrapeError::Extraction("the game has no title".into()))?;

    let mut info = GameInfo::new(title, Store::Steam, canonical_store_url(app_id)?);
    info.game_id = Some(app_id.to_owned());
    info.developer = joined(data, "developers");
    info.publisher = joined(data, "publishers");
    info.release_date = data
        .pointer("/release_date/date")
        .and_then(Value::as_str)
        .map(str::trim)
        .and_then(iso_date);
    info.price = price(data);
    info.short_description = text(data, "short_description")
        .map(|d| plain_text(&d))
        .filter(|d| !d.is_empty());

    for genre in data
        .get("genres")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(name) = genre.get("description").and_then(Value::as_str) {
            info.add_genre(name);
        }
    }
    if let Some(raw) = data.get("supported_languages").and_then(Value::as_str) {
        for language in parse_languages(raw) {
            info.add_language(&language);
        }
    }
    for (key, name) in [("windows", "Windows"), ("mac", "macOS"), ("linux", "Linux")] {
        if data
            .pointer(&format!("/platforms/{key}"))
            .and_then(Value::as_bool)
            == Some(true)
        {
            info.add_platform(name);
        }
    }
    info.publisher_link = text(data, "website")
        .and_then(|raw| Url::parse(raw.trim()).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host());
    info.cover_url = cover_url(data);
    if let Some(raw) = text(data, "about_the_game") {
        let about = super::about::parse(&raw);
        info.about = Some(about.text).filter(|t| !t.is_empty());
        info.about_media = about.media;
    }
    for url in screenshot_urls(data) {
        info.add_screenshot(url);
    }
    // Total recommendations approximate the review count; the review summary
    // (if it can be fetched) replaces this with an exact figure.
    info.review_count = data
        .pointer("/recommendations/total")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    Ok(info)
}

fn text(data: &Value, key: &str) -> Option<String> {
    data.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn joined(data: &Value, key: &str) -> Option<String> {
    let names: Vec<&str> = data
        .get(key)?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

/// Strips tags and decodes entities (`&quot;`, `&amp;`, ...) from store text.
pub fn plain_text(raw: &str) -> String {
    // Line breaks carry no text of their own; without a space the words around
    // them would be glued together.
    let spaced = raw
        .replace("<br>", " ")
        .replace("<br/>", " ")
        .replace("<br />", " ");
    let text: String = Html::parse_fragment(&spaced)
        .root_element()
        .text()
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn price(data: &Value) -> Option<String> {
    if data.get("is_free").and_then(Value::as_bool) == Some(true) {
        return Some("Free".to_owned());
    }
    let overview = data.get("price_overview")?;
    let current = overview
        .get("final_formatted")
        .and_then(Value::as_str)?
        .trim();
    if current.is_empty() {
        return None;
    }
    let discount = overview
        .get("discount_percent")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let initial = overview
        .get("initial_formatted")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    Some(match (discount, initial) {
        (1.., Some(initial)) => format!("{current} (-{discount}%, regular price {initial})"),
        _ => current.to_owned(),
    })
}

/// Steam lists languages as HTML: `English<strong>*</strong>, French, ...<br>
/// <strong>*</strong>languages with full audio support`. Only the part before
/// the `<br>` is the language list; the `*` audio marker is dropped.
pub fn parse_languages(raw: &str) -> Vec<String> {
    let list = raw.split("<br").next().unwrap_or(raw);
    plain_text(list)
        .split(',')
        .map(|l| l.replace('*', "").trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect()
}

/// The store capsule art in its larger size: Steam's `capsule_image` points
/// at `capsule_231x84`, and `capsule_616x353` is the same picture at 616x353.
/// `None` when the game has no capsule image.
fn cover_url(data: &Value) -> Option<Url> {
    let raw = text(data, "capsule_image")?;
    let raw = raw.trim();
    let resized = match raw.find("capsule_231x") {
        Some(start) => {
            let height_start = start + "capsule_231x".len();
            let digits = raw[height_start..]
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
            format!(
                "{}capsule_616x353{}",
                &raw[..start],
                &raw[height_start + digits..]
            )
        }
        None => raw.to_owned(),
    };
    let mut url = Url::parse(&resized).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    Some(url)
}

/// Real screenshots only. `screenshots` in `appdetails` never contains the
/// header/capsule art, logos, avatars or trailers (those live in other keys
/// that are deliberately not read). Cache-busting query strings are removed.
fn screenshot_urls(data: &Value) -> Vec<Url> {
    data.get("screenshots")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|shot| shot.get("path_full").and_then(Value::as_str))
        .filter_map(|raw| Url::parse(raw.trim()).ok())
        .map(|mut url| {
            url.set_query(None);
            url.set_fragment(None);
            url
        })
        .collect()
}
