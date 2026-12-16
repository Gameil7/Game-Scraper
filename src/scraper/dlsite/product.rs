//! Parsing of DLsite's public `product.json` endpoint.
//!
//! The endpoint returns a one-element array. Values are read through
//! `serde_json::Value` with tolerant accessors because fields are frequently
//! null, missing, or numbers encoded as strings.

use reqwest::Url;
use scraper::Html;
use serde_json::Value;

use crate::models::{GameInfo, Rating, Store, iso_date};
use crate::scraper::common::GameRef;
use crate::scraper::error::ScrapeError;

const DEFAULT_SITE: &str = "maniax";

/// DLsite section of a product URL (`maniax`, `home`, `girls`, ...).
/// Falls back to `maniax` when the URL has no section before `work`.
pub fn site_of(url: &Url) -> String {
    let first = url.path_segments().and_then(|mut s| s.next()).unwrap_or("");
    let first = first.strip_suffix("-touch").unwrap_or(first);
    let valid = !first.is_empty()
        && first != "work"
        && first != "announce"
        && first
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if valid {
        first.to_ascii_lowercase()
    } else {
        DEFAULT_SITE.to_owned()
    }
}

pub fn api_url(site: &str, product_id: &str) -> Result<Url, ScrapeError> {
    Url::parse(&format!(
        "https://www.dlsite.com/{site}/api/=/product.json?workno={product_id}&locale=en_US"
    ))
    .map_err(|e| ScrapeError::Extraction(format!("bad product API URL: {e}")))
}

pub fn canonical_store_url(site: &str, product_id: &str) -> Result<Url, ScrapeError> {
    Url::parse(&format!(
        "https://www.dlsite.com/{site}/work/=/product_id/{product_id}.html"
    ))
    .map_err(|e| ScrapeError::Extraction(format!("bad store URL: {e}")))
}

/// Finds the product object in the response, or explains why there is none.
pub fn product_object(body: &str, product_id: &str) -> Result<Value, ScrapeError> {
    let trimmed = body.trim_start();
    // A web page instead of JSON means an age check, login, block or maintenance page.
    if trimmed.starts_with('<') {
        return Err(ScrapeError::AccessRestricted);
    }
    let root: Value = serde_json::from_str(trimmed)
        .map_err(|e| ScrapeError::Extraction(format!("DLsite returned invalid JSON ({e})")))?;

    let found = match root {
        Value::Array(items) => {
            let matches_id = |v: &Value| {
                v.get("workno")
                    .and_then(Value::as_str)
                    .is_some_and(|w| w.eq_ignore_ascii_case(product_id))
            };
            let index =
                items
                    .iter()
                    .position(matches_id)
                    .or(if items.is_empty() { None } else { Some(0) });
            index.and_then(|i| items.into_iter().nth(i))
        }
        Value::Object(map) if map.contains_key("work_name") || map.contains_key("workno") => {
            Some(Value::Object(map))
        }
        _ => None,
    };
    found.filter(Value::is_object).ok_or_else(|| {
        ScrapeError::GameUnavailable(format!(
            "DLsite has no public data for product {product_id}. \
             It may be removed, not yet released, or unavailable in your region."
        ))
    })
}

/// Builds the shared model from a product object.
pub fn build_game(product: &Value, game: &GameRef) -> Result<GameInfo, ScrapeError> {
    let id = game
        .id
        .as_deref()
        .ok_or_else(|| ScrapeError::Extraction("missing DLsite product ID".into()))?;

    let title = ["work_name", "product_name", "work_name_masked"]
        .iter()
        .find_map(|key| string(product, key))
        .map(|t| plain_text(&t))
        .filter(|t| !t.is_empty())
        .ok_or_else(|| ScrapeError::Extraction("the product has no title".into()))?;

    let mut info = GameInfo::new(
        title,
        Store::DlSite,
        canonical_store_url(&site_of(&game.url), id)?,
    );
    info.game_id = Some(id.to_owned());
    // The English circle name is preferred when DLsite provides one.
    info.developer = string(product, "maker_name_en").or_else(|| string(product, "maker_name"));
    // `label_name` is set for commercial works released under a label.
    info.publisher = string(product, "label_name");
    info.release_date = string(product, "regist_date").and_then(|d| iso_date(&d));
    info.price = price(product);
    info.short_description = string(product, "intro_s")
        .map(|d| plain_text(&d))
        .filter(|d| !d.is_empty());

    if let Some(kind) = work_type_label(product) {
        info.add_genre(&kind);
    }
    // DLsite's own "genre" labels are the closest thing it has to tags.
    for genre in array(product, "genres") {
        if let Some(name) = genre.get("name").and_then(Value::as_str) {
            info.add_tag(&plain_text(name));
        }
    }
    for language in languages(product) {
        info.add_language(&language);
    }
    for platform in array(product, "platform").filter_map(Value::as_str) {
        let name = match platform.to_ascii_lowercase().as_str() {
            "pc" => "PC",
            "android" => "Android",
            "ios" => "iOS",
            _ => continue,
        };
        info.add_platform(name);
    }
    info.developer_link = string(product, "maker_id")
        .filter(|id| id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .and_then(|id| {
            Url::parse(&format!(
                "https://www.dlsite.com/maniax/circle/profile/=/maker_id/{id}"
            ))
            .ok()
        });
    info.cover_url = cover_url(product);
    apply_rating(&mut info, product);
    for url in screenshot_urls(product) {
        info.add_screenshot(url);
    }
    Ok(info)
}

fn string(v: &Value, key: &str) -> Option<String> {
    let s = v.get(key)?.as_str()?.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

fn array<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v.get(key).and_then(Value::as_array).into_iter().flatten()
}

/// A number that may be encoded as a JSON string.
fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Strips tags and decodes entities from store text.
fn plain_text(raw: &str) -> String {
    let text: String = Html::parse_fragment(raw).root_element().text().collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Readable names for DLsite's work type codes; unknown codes are skipped
/// rather than shown raw.
fn work_type_label(product: &Value) -> Option<String> {
    if let Some(label) = string(product, "work_type_string") {
        return Some(label);
    }
    let label = match string(product, "work_type")?.as_str() {
        "ACN" => "Action",
        "QIZ" => "Quiz",
        "ADV" => "Adventure",
        "RPG" => "Role-playing",
        "TBL" => "Table",
        "DNV" => "Digital novel",
        "SLN" => "Simulation",
        "TYP" => "Typing",
        "STG" => "Shooting",
        "PZL" => "Puzzle",
        "ETC" => "Miscellaneous game",
        _ => return None,
    };
    Some(label.to_owned())
}

// ---- price ----

fn usd(amount: f64) -> String {
    format!("${amount:.2}")
}

fn yen(amount: f64) -> String {
    let digits = (amount.round() as i64).to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("¥{out}")
}

/// Current price in USD (the `en_US` locale) with the yen price as fallback.
fn price(product: &Value) -> Option<String> {
    let usd_now = product.pointer("/locale_price/en_US").and_then(number);
    let yen_now = product.get("price").and_then(number);
    let (current, regular) = match usd_now {
        Some(now) => (
            (now > 0.0).then(|| usd(now)),
            product
                .pointer("/locale_official_price/en_US")
                .and_then(number)
                .map(usd),
        ),
        None => (
            yen_now.filter(|p| *p > 0.0).map(yen),
            product.get("official_price").and_then(number).map(yen),
        ),
    };
    let Some(current) = current else {
        // A known price of zero means the product is free.
        return (usd_now.or(yen_now) == Some(0.0)).then(|| "Free".to_owned());
    };
    let discount = product.get("discount_rate").and_then(number).unwrap_or(0.0);
    Some(match regular {
        Some(regular) if discount >= 1.0 && regular != current => {
            format!("{current} (-{discount:.0}%, regular price {regular})")
        }
        _ => current,
    })
}

// ---- languages ----

fn language_name(code: &str) -> Option<&'static str> {
    Some(
        match code.trim().to_ascii_uppercase().replace('-', "_").as_str() {
            "JPN" | "JA_JP" | "JA" => "Japanese",
            "ENG" | "EN_US" | "EN" => "English",
            "CHI_HANS" | "ZH_CN" => "Chinese (Simplified)",
            "CHI_HANT" | "ZH_TW" => "Chinese (Traditional)",
            "KO_KR" | "KOR" => "Korean",
            _ => return None,
        },
    )
}

/// Languages from the `options` flags (`MS2#JPN#ENG`), translated editions and
/// the translation info. Unknown codes are ignored.
fn languages(product: &Value) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut add = |name: String| {
        if !found.contains(&name) {
            found.push(name);
        }
    };
    if let Some(options) = product.get("options").and_then(Value::as_str) {
        options
            .split('#')
            .filter_map(language_name)
            .for_each(|n| add(n.to_owned()));
    }
    for edition in array(product, "language_editions") {
        let name = match edition {
            Value::String(code) => language_name(code).map(str::to_owned),
            Value::Object(_) => string(edition, "label").or_else(|| {
                string(edition, "lang").and_then(|c| language_name(&c).map(str::to_owned))
            }),
            _ => None,
        };
        name.into_iter().for_each(&mut add);
    }
    if let Some(lang) = product
        .pointer("/translation_info/lang")
        .and_then(Value::as_str)
    {
        language_name(lang)
            .into_iter()
            .for_each(|n| add(n.to_owned()));
    }
    found
}

// ---- ratings ----

/// Fills in the user rating and the number of ratings.
///
/// The average is computed from the per-star counts (more precise than DLsite's
/// half-star rounded `rate_average_star`, which is the fallback).
fn apply_rating(info: &mut GameInfo, product: &Value) {
    if product.get("is_show_rate").and_then(Value::as_bool) == Some(false) {
        return;
    }
    let mut total = 0.0;
    let mut weighted = 0.0;
    let mut any = false;
    if let Some(counts) = product.get("rate_count_detail").and_then(Value::as_object) {
        for (star, count) in counts {
            if let (Ok(star), Some(count)) = (star.parse::<f64>(), number(count)) {
                total += count;
                weighted += star * count;
                any = true;
            }
        }
    }
    if any {
        info.review_count = u32::try_from(total as u64).ok();
    }
    let average = if total > 0.0 {
        Some(weighted / total)
    } else {
        product
            .get("rate_average_star")
            .and_then(number)
            .filter(|s| *s > 0.0)
            .map(|s| s / 10.0)
    };
    info.user_rating = average.and_then(|a| Rating::new(a as f32, 5.0));
}

// ---- screenshots ----

/// The package image: `image_main.url`, resolved to https. `None` when absent or null.
fn cover_url(product: &Value) -> Option<Url> {
    let raw = product.get("image_main")?.get("url")?.as_str()?.trim();
    let url = Url::parse("https://www.dlsite.com/").ok()?.join(raw).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

/// Only `image_samples` are screenshots. `image_main` and the thumbnail sets
/// are the package/cover art, and circle logos or banners are other keys that
/// are deliberately not read. Protocol-relative URLs (`//img.dlsite.jp/...`)
/// are resolved to https.
fn screenshot_urls(product: &Value) -> Vec<Url> {
    let Ok(base) = Url::parse("https://www.dlsite.com/") else {
        return Vec::new();
    };
    array(product, "image_samples")
        .filter(|s| {
            s.get("type")
                .and_then(Value::as_str)
                .is_none_or(|t| t == "image_sample")
        })
        .filter_map(|s| s.get("url").and_then(Value::as_str))
        .filter_map(|raw| base.join(raw.trim()).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .collect()
}
