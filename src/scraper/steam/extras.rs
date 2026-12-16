//! Optional Steam data that `appdetails` does not carry: the user review
//! summary (documented `appreviews` endpoint) and user-defined tags (store page).

use reqwest::Url;
use scraper::{Html, Selector};
use serde_json::Value;

use crate::models::{GameInfo, Rating};
use crate::scraper::error::ScrapeError;

const MAX_TAGS: usize = 20;

pub fn reviews_url(app_id: &str) -> Result<Url, ScrapeError> {
    Url::parse(&format!(
        "https://store.steampowered.com/appreviews/{app_id}?json=1&language=all&purchase_type=all&num_per_page=0"
    ))
    .map_err(|e| ScrapeError::Extraction(format!("bad reviews URL: {e}")))
}

/// Fills in the rating, its label and the exact review count.
/// Leaves `info` unchanged if the response is not a usable summary.
pub fn apply_reviews(info: &mut GameInfo, body: &str) {
    let Ok(root) = serde_json::from_str::<Value>(body) else {
        return;
    };
    if root.get("success").and_then(Value::as_i64) != Some(1) {
        return;
    }
    let Some(summary) = root.get("query_summary") else {
        return;
    };
    let count = |key: &str| summary.get(key).and_then(Value::as_u64);
    let (Some(positive), Some(total)) = (count("total_positive"), count("total_reviews")) else {
        return;
    };
    info.review_count = u32::try_from(total).ok();
    if total > 0 {
        info.user_rating = Rating::new(positive as f32, total as f32);
        info.review_summary = summary
            .get("review_score_desc")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
}

/// Reads tags from the store page.
///
/// The page embeds all tags as JSON in an `InitAppTagModal(...)` call; if that
/// is missing, the visible tag links are used instead. Returns an empty list
/// when neither is present, including on age-check pages.
pub fn parse_tags(html: &str) -> Vec<String> {
    let mut tags = tags_from_script(html);
    if tags.is_empty() {
        tags = tags_from_markup(html);
    }
    tags.truncate(MAX_TAGS);
    tags
}

fn tags_from_script(html: &str) -> Vec<String> {
    let Some(call) = html.find("InitAppTagModal(") else {
        return Vec::new();
    };
    let rest = &html[call..];
    // The tag list is the first JSON array in the call's arguments.
    let Some(start) = rest.find('[') else {
        return Vec::new();
    };
    let mut values = serde_json::Deserializer::from_str(&rest[start..]).into_iter::<Value>();
    let Some(Ok(Value::Array(items))) = values.next() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|tag| tag.get("name").and_then(Value::as_str))
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
        .collect()
}

fn tags_from_markup(html: &str) -> Vec<String> {
    // Constant, valid selector: a failure here is a programming error.
    let selector = Selector::parse("div.popular_tags a.app_tag").expect("valid CSS selector");
    Html::parse_document(html)
        .select(&selector)
        .map(|el| el.text().collect::<String>().trim().to_owned())
        .filter(|t| !t.is_empty())
        .collect()
}
