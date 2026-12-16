//! Parsing of a public itch.io game page.
//!
//! itch.io has no public JSON API for a game page, so the HTML is parsed.
//! The parser prefers the page's own structured markup (the "About" info
//! panel, `itemprop` ratings, the screenshot list, `<meta>` tags) and falls
//! back to other places when a layout lacks it. Anything missing stays empty.

use reqwest::Url;
use scraper::{ElementRef, Html, Selector};
use serde_json::Value;

use crate::models::{GameInfo, Rating, Store, iso_date};
use crate::scraper::error::ScrapeError;

const MAX_SCREENSHOTS: usize = 50;
const MAX_TAGS: usize = 30;
const MAX_DEVELOPER_LINKS: usize = 20;
const MAX_DESCRIPTION_CHARS: usize = 400;

/// Containers whose contents belong to *other* games or to the site chrome,
/// never to the page's own game.
const FOREIGN_CONTAINERS: [&str; 6] = [
    "game_cell",
    "game_grid_widget",
    "more_from_widget",
    "recommended_games",
    "related_games",
    "footer",
];

fn sel(css: &str) -> Selector {
    Selector::parse(css).unwrap_or_else(|e| panic!("invalid built-in selector {css:?}: {e}"))
}

/// Visible text with whitespace collapsed to single spaces.
fn text_of(el: ElementRef) -> String {
    clean(&el.text().collect::<String>())
}

fn clean(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

fn inside_foreign_container(el: ElementRef) -> bool {
    el.ancestors()
        .filter_map(ElementRef::wrap)
        .any(|a| a.value().classes().any(|c| FOREIGN_CONTAINERS.contains(&c)))
}

/// First element matching `css` that belongs to this page's own game.
fn own<'a>(doc: &'a Html, css: &str) -> Option<ElementRef<'a>> {
    doc.select(&sel(css))
        .find(|el| !inside_foreign_container(*el))
}

fn meta(doc: &Html, key: &str) -> Option<String> {
    let css = format!("meta[property=\"{key}\"], meta[name=\"{key}\"]");
    doc.select(&sel(&css))
        .filter_map(|m| m.value().attr("content"))
        .map(clean)
        .find(|c| !c.is_empty())
}

/// The first JSON-LD object that describes the game (name, rating or offers).
fn json_ld(doc: &Html) -> Option<Value> {
    doc.select(&sel("script[type=\"application/ld+json\"]"))
        .find_map(|script| {
            let value: Value = serde_json::from_str(&script.text().collect::<String>()).ok()?;
            let object = match value {
                Value::Array(items) => items.into_iter().find(Value::is_object)?,
                other => other,
            };
            let describes_game = ["name", "aggregateRating", "offers"]
                .iter()
                .any(|key| object.get(*key).is_some());
            (object.is_object() && describes_game).then_some(object)
        })
}

fn json_str(value: &Value, key: &str) -> Option<String> {
    match value.get(key)? {
        Value::String(s) => non_empty(clean(s)),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

// ---- the "About" info panel -------------------------------------------------

/// One row of the info panel: lowercase label and its value cell.
struct Row<'a> {
    label: String,
    cell: ElementRef<'a>,
}

fn rows_in<'a>(scope: ElementRef<'a>) -> Vec<Row<'a>> {
    let (rows, cells) = (sel("tr"), sel("td, th"));
    scope
        .select(&rows)
        .filter_map(|tr| {
            let mut cells = tr.select(&cells);
            let label = text_of(cells.next()?).to_lowercase();
            let cell = cells.next()?;
            (!label.is_empty()).then_some(Row { label, cell })
        })
        .collect()
}

fn info_rows(doc: &Html) -> Vec<Row<'_>> {
    own(doc, ".game_info_panel_widget")
        .map(rows_in)
        .unwrap_or_default()
}

fn row<'a, 'b>(rows: &'b [Row<'a>], labels: &[&str]) -> Option<&'b Row<'a>> {
    rows.iter().find(|r| labels.iter().any(|l| r.label == *l))
}

/// The cell's link texts, or its text split on commas when it has no links.
fn cell_items(cell: ElementRef) -> Vec<String> {
    let links: Vec<String> = cell
        .select(&sel("a"))
        .map(text_of)
        .filter(|t| !t.is_empty())
        .collect();
    if !links.is_empty() {
        return links;
    }
    text_of(cell)
        .split(',')
        .map(clean)
        .filter(|t| !t.is_empty())
        .collect()
}

fn leading_number(token: &str) -> Option<f32> {
    let digits: String = token
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    digits.parse().ok()
}

fn count_of(text: &str) -> Option<u32> {
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// Rating and count from the info panel's rating cell: `itemprop` values if
/// present, otherwise the text "Rated 3.7 out of 5 stars (10 total ratings)".
fn rating_from_cell(cell: ElementRef) -> (Option<Rating>, Option<u32>) {
    let prop = |name: &str| {
        cell.select(&sel(&format!("[itemprop=\"{name}\"]")))
            .find_map(|el| {
                el.value()
                    .attr("content")
                    .map(clean)
                    .or_else(|| non_empty(text_of(el)))
            })
    };
    let mut score = prop("ratingValue").and_then(|v| leading_number(&v));
    let mut count = prop("ratingCount")
        .or_else(|| prop("reviewCount"))
        .and_then(|v| count_of(&v));
    let mut scale = prop("bestRating")
        .and_then(|v| leading_number(&v))
        .unwrap_or(5.0);

    if score.is_none() {
        let text = text_of(cell);
        let tokens: Vec<&str> = text.split_whitespace().collect();
        let after = |word: &str| {
            tokens
                .iter()
                .position(|t| t.eq_ignore_ascii_case(word))
                .and_then(|i| tokens.get(i + 1))
        };
        score = after("rated").and_then(|t| leading_number(t));
        if let Some(s) = after("of").and_then(|t| leading_number(t)) {
            scale = s;
        }
        if count.is_none() {
            count = tokens
                .iter()
                .find(|t| t.starts_with('(') && t.chars().any(|c| c.is_ascii_digit()))
                .and_then(|t| count_of(t));
        }
    }
    (score.and_then(|s| Rating::new(s, scale)), count)
}

/// The row's date as ISO: the precise `title` of its `<abbr>` if there is
/// one, otherwise the displayed text.
fn release_date(cell: ElementRef) -> Option<String> {
    let titled = cell
        .select(&sel("abbr[title]"))
        .find_map(|a| a.value().attr("title").and_then(iso_date));
    titled.or_else(|| iso_date(&text_of(cell)))
}

// ---- price -----------------------------------------------------------------

fn price(doc: &Html, ld: Option<&Value>) -> Option<String> {
    let current = own(
        doc,
        ".buy_row .price_value, .header_buy_row .price_value, .price_value",
    )
    .map(text_of)
    .and_then(non_empty);
    if let Some(current) = current {
        let original = own(
            doc,
            ".buy_row .original_price, .header_buy_row .original_price, .original_price",
        )
        .map(text_of)
        .and_then(non_empty);
        return Some(match original {
            Some(original) if original != current => format!("{current} (was {original})"),
            _ => current,
        });
    }
    let buy_text = own(doc, ".buy_row, .header_buy_row").map(text_of);
    if let Some(text) = &buy_text
        && text.to_lowercase().contains("name your own price")
    {
        return Some("Name your own price".to_owned());
    }
    let offer = ld.and_then(|ld| ld.get("offers")).map(|o| match o {
        Value::Array(items) => items.first().unwrap_or(o),
        other => other,
    });
    if let Some(amount) = offer.and_then(|o| json_str(o, "price")) {
        let is_zero = amount.parse::<f64>().is_ok_and(|n| n == 0.0);
        return Some(if is_zero {
            "Free".to_owned()
        } else {
            match offer.and_then(|o| json_str(o, "priceCurrency")) {
                Some(currency) => format!("{amount} {currency}"),
                None => amount,
            }
        });
    }
    // A download/play button without any price means a free game.
    buy_text.is_some().then(|| "Free".to_owned())
}

// ---- screenshots ------------------------------------------------------------

const IMAGE_EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];

fn is_image_url(url: &Url) -> bool {
    let host_ok = url
        .host_str()
        .is_some_and(|h| h == "itch.zone" || h.ends_with(".itch.zone"));
    let ext_ok = url
        .path()
        .rsplit('.')
        .next()
        .is_some_and(|ext| IMAGE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()));
    host_ok || ext_ok
}

/// The same upload appears at several sizes as
/// `img.itch.zone/<token>/<size>/<file>`; token and file identify it.
fn identity(url: &Url) -> String {
    let segments: Vec<&str> = url
        .path_segments()
        .map(Iterator::collect)
        .unwrap_or_default();
    match segments.as_slice() {
        [token, _size, file] => format!("{}|{token}|{file}", url.host_str().unwrap_or("")),
        _ => url.as_str().to_owned(),
    }
}

fn screenshots(doc: &Html, base: &Url) -> Vec<Url> {
    let anchors = sel(".screenshot_list a, .screenshots a");
    let images = sel("img");
    let mut candidates: Vec<(Option<&str>, Option<&str>)> = Vec::new();
    for a in doc
        .select(&anchors)
        .filter(|a| !inside_foreign_container(*a))
    {
        let thumb = a.select(&images).next().and_then(|i| {
            i.value()
                .attr("src")
                .or_else(|| i.value().attr("data-lazy_src"))
        });
        candidates.push((a.value().attr("href"), thumb));
    }
    if candidates.is_empty() {
        // Layout variant without the list wrapper: lightbox links outside the
        // written description (which holds the developer's own images).
        for a in doc.select(&sel("a[data-image_lightbox]")) {
            let in_description = a.ancestors().filter_map(ElementRef::wrap).any(|p| {
                p.value()
                    .classes()
                    .any(|c| c == "formatted_description" || c == "user_formatted")
            });
            if !in_description && !inside_foreign_container(a) {
                let thumb = a.select(&images).next().and_then(|i| i.value().attr("src"));
                candidates.push((a.value().attr("href"), thumb));
            }
        }
    }

    let mut seen = Vec::new();
    let mut out = Vec::new();
    for (href, thumb) in candidates {
        // The link points at the full-size image. The thumbnail is used only
        // when there is no link at all, so a link to a video or another page
        // never turns its preview picture into a "screenshot".
        let raw = match href.map(str::trim).filter(|h| !h.is_empty()) {
            Some(link) => Some(link),
            None => thumb,
        };
        let url = raw
            .and_then(|raw| base.join(raw.trim()).ok())
            .filter(|u| matches!(u.scheme(), "http" | "https") && is_image_url(u));
        let Some(mut url) = url else { continue };
        url.set_fragment(None);
        let id = identity(&url);
        if !seen.contains(&id) {
            seen.push(id);
            out.push(url);
        }
        if out.len() >= MAX_SCREENSHOTS {
            break;
        }
    }
    out
}

// ---- text fields -------------------------------------------------------------

fn strip_suffix_ci<'a>(text: &'a str, suffix: &str) -> Option<&'a str> {
    let split = text.len().checked_sub(suffix.len())?;
    (text.is_char_boundary(split) && text[split..].eq_ignore_ascii_case(suffix))
        .then(|| &text[..split])
}

/// Removes site and author decoration from a title such as `X-Moon by leafo - itch.io`.
pub fn clean_title(raw: &str, authors: &[&str]) -> String {
    let mut title = clean(raw);
    for site in [" - itch.io", " | itch.io", " — itch.io"] {
        if let Some(rest) = strip_suffix_ci(&title, site) {
            title = rest.trim_end().to_owned();
        }
    }
    for author in authors.iter().filter(|a| !a.is_empty()) {
        if let Some(rest) = strip_suffix_ci(&title, &format!(" by {author}")) {
            title = rest.trim_end().to_owned();
            break;
        }
    }
    title
}

pub fn truncate_words(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let cut: String = text.chars().take(max_chars).collect();
    let end = cut.rfind(' ').unwrap_or(cut.len());
    format!(
        "{}…",
        cut[..end].trim_end_matches([',', ';', ':', '.', ' '])
    )
}

/// The creator name used in the page's subdomain, e.g. `leafo` for `leafo.itch.io`.
pub fn creator_of(url: &Url) -> Option<String> {
    let host = url.host_str()?.to_ascii_lowercase();
    host.strip_suffix(".itch.io").map(str::to_owned)
}

/// The numeric game ID from `<meta name="itch:path" content="games/3">`.
fn game_id(doc: &Html) -> Option<String> {
    let path = meta(doc, "itch:path")?;
    let id = path.strip_prefix("games/")?;
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then(|| id.to_owned())
}

// ---- restricted / unavailable pages ---------------------------------------------

const BLOCK_MARKERS: [&str; 8] = [
    "just a moment",
    "checking your browser",
    "verify you are human",
    "captcha",
    "enable javascript and cookies",
    "attention required",
    "access denied",
    "unusual traffic",
];
const RESTRICTED_MARKERS: [&str; 9] = [
    "log in to view",
    "you must be logged in",
    "this page is restricted",
    "restricted to",
    "password protected",
    "enter the password",
    "adult content",
    "verify your age",
    "over 18",
];
const MISSING_MARKERS: [&str; 3] = ["page not found", "could not be found", "404"];

/// Explains why a page without game content is not scrapeable.
fn classify_empty(doc: &Html) -> ScrapeError {
    let text = doc.root_element().text().collect::<String>().to_lowercase();
    let title = doc
        .select(&sel("title"))
        .next()
        .map(text_of)
        .unwrap_or_default()
        .to_lowercase();
    let has = |markers: &[&str]| {
        markers
            .iter()
            .any(|m| text.contains(m) || title.contains(m))
    };
    let password_form = doc
        .select(&sel("input[type=\"password\"]"))
        .next()
        .is_some();
    if has(&BLOCK_MARKERS) || has(&RESTRICTED_MARKERS) || password_form {
        ScrapeError::AccessRestricted
    } else if has(&MISSING_MARKERS) {
        ScrapeError::GameUnavailable(
            "This itch.io page could not be found. It may have been removed or is not public."
                .into(),
        )
    } else {
        ScrapeError::Extraction("The itch.io page has an unrecognised layout.".into())
    }
}

// ---- entry point -------------------------------------------------------------------

/// Extracts everything public from a game page's HTML.
pub fn parse(html: &str, page_url: &Url) -> Result<GameInfo, ScrapeError> {
    let doc = Html::parse_document(html);
    let rows = info_rows(&doc);
    let ld = json_ld(&doc);

    let heading = own(&doc, "h1.game_title, .game_title")
        .map(text_of)
        .and_then(non_empty);
    let looks_like_game_page = heading.is_some()
        || !rows.is_empty()
        || own(
            &doc,
            ".buy_row, .header_buy_row, .screenshot_list, .formatted_description",
        )
        .is_some()
        || game_id(&doc).is_some();
    if !looks_like_game_page {
        return Err(classify_empty(&doc));
    }

    let mut authors: Vec<String> = row(&rows, &["author", "authors", "developer", "developers"])
        .map(|r| cell_items(r.cell))
        .unwrap_or_default();
    if authors.is_empty() {
        authors.extend(
            ld.as_ref()
                .and_then(|ld| ld.get("author"))
                .and_then(|a| match a {
                    Value::String(s) => non_empty(clean(s)),
                    other => json_str(other, "name"),
                }),
        );
    }
    let creator = creator_of(page_url);
    if authors.is_empty() {
        // The account name in the address is the author's public name.
        authors.extend(creator.clone());
    }
    let mut author_hints: Vec<&str> = authors.iter().map(String::as_str).collect();
    author_hints.extend(creator.as_deref());

    let raw_title = heading
        .or_else(|| meta(&doc, "og:title"))
        .or_else(|| meta(&doc, "twitter:title"))
        .or_else(|| ld.as_ref().and_then(|ld| json_str(ld, "name")))
        .or_else(|| doc.select(&sel("title")).next().map(text_of));
    let title = raw_title
        .map(|t| clean_title(&t, &author_hints))
        .filter(|t| !t.is_empty())
        .ok_or_else(|| ScrapeError::Extraction("The itch.io page has no game title.".into()))?;

    let mut info = GameInfo::new(title, Store::Itch, page_url.clone());
    info.game_id = game_id(&doc);
    if !authors.is_empty() {
        info.developer = Some(authors.join(", "));
    }
    info.publisher = row(&rows, &["publisher", "publishers"])
        .map(|r| text_of(r.cell))
        .and_then(non_empty);
    info.release_date =
        row(&rows, &["release date", "published"]).and_then(|r| release_date(r.cell));
    info.price = price(&doc, ld.as_ref());

    info.short_description = meta(&doc, "og:description")
        .or_else(|| meta(&doc, "description"))
        .or_else(|| meta(&doc, "twitter:description"))
        .or_else(|| ld.as_ref().and_then(|ld| json_str(ld, "description")))
        .or_else(|| {
            own(&doc, ".formatted_description p")
                .map(text_of)
                .and_then(non_empty)
        })
        .map(|d| truncate_words(&d, MAX_DESCRIPTION_CHARS));

    if let Some(r) = row(&rows, &["genre", "genres"]) {
        for genre in cell_items(r.cell) {
            info.add_genre(&genre);
        }
    }
    if let Some(r) = row(&rows, &["tags"]) {
        for tag in cell_items(r.cell).iter().take(MAX_TAGS) {
            info.add_tag(tag);
        }
    }
    if let Some(r) = row(&rows, &["languages", "language"]) {
        for language in cell_items(r.cell) {
            info.add_language(&language);
        }
    }
    let platforms = match row(&rows, &["platforms", "platform"]) {
        Some(r) => cell_items(r.cell),
        None => platforms_from_icons(&doc)
            .into_iter()
            .map(str::to_owned)
            .collect(),
    };
    for platform in platforms {
        info.add_platform(&platform);
    }

    let (mut rating, mut count) =
        row(&rows, &["rating"]).map_or((None, None), |r| rating_from_cell(r.cell));
    if rating.is_none()
        && let Some(agg) = ld.as_ref().and_then(|ld| ld.get("aggregateRating"))
    {
        let score = json_str(agg, "ratingValue").and_then(|v| leading_number(&v));
        let scale = json_str(agg, "bestRating")
            .and_then(|v| leading_number(&v))
            .unwrap_or(5.0);
        rating = score.and_then(|s| Rating::new(s, scale));
        count = count.or_else(|| {
            json_str(agg, "ratingCount")
                .or_else(|| json_str(agg, "reviewCount"))
                .and_then(|v| count_of(&v))
        });
    }
    info.user_rating = rating;
    info.review_count = count;

    for url in screenshots(&doc, page_url) {
        info.add_screenshot(url);
    }
    info.developer_link = developer_link(&rows, creator.as_deref(), page_url);
    for url in developer_links(&doc, &rows, page_url) {
        info.add_developer_link(url);
    }
    info.cover_url = cover_url(&doc, page_url);
    Ok(info)
}

// ---- developer links and cover --------------------------------------------------

/// Parses `raw` against the page URL, keeping only web URLs.
fn web_url(raw: &str, base: &Url) -> Option<Url> {
    let url = base.join(raw.trim()).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.has_host()).then_some(url)
}

fn is_itch_host(url: &Url) -> bool {
    url.host_str()
        .is_some_and(|h| h == "itch.io" || h.ends_with(".itch.io") || h.ends_with(".itch.zone"))
}

/// The developer's itch.io page: the author link in the info panel, or the
/// creator's subdomain when the panel has none.
fn developer_link(rows: &[Row], creator: Option<&str>, base: &Url) -> Option<Url> {
    let from_panel = row(rows, &["author", "authors", "developer", "developers"])
        .and_then(|r| r.cell.select(&sel("a[href]")).next())
        .and_then(|a| a.value().attr("href"))
        .and_then(|href| web_url(href, base))
        .filter(is_itch_host);
    from_panel.or_else(|| {
        let creator = creator.filter(|c| !c.is_empty())?;
        Url::parse(&format!("https://{creator}.itch.io/")).ok()
    })
}

/// Sites where developers usually link their own pages. YouTube is left out
/// on purpose: on game pages it mostly means trailer videos, not the developer.
const DEVELOPER_SITES: [&str; 21] = [
    "patreon.com",
    "twitter.com",
    "x.com",
    "ci-en.net",
    "ci-en.dlsite.com",
    "gumroad.com",
    "ko-fi.com",
    "fanbox.cc",
    "fantia.jp",
    "subscribestar.adult",
    "subscribestar.com",
    "boosty.to",
    "discord.gg",
    "discord.com",
    "bsky.app",
    "twitch.tv",
    "booth.pm",
    "pixiv.net",
    "tumblr.com",
    "instagram.com",
    "mastodon.social",
];

fn is_developer_site(url: &Url) -> bool {
    let host = url.host_str().unwrap_or("").trim_start_matches("www.");
    DEVELOPER_SITES
        .iter()
        .any(|site| host == *site || host.ends_with(&format!(".{site}")))
}

/// Links the developer publishes for themselves: everything in the info
/// panel's "Links" row, plus links to well-known creator sites anywhere in
/// the game's own page content.
fn developer_links(doc: &Html, rows: &[Row], base: &Url) -> Vec<Url> {
    let mut out: Vec<Url> = Vec::new();
    let mut push = |url: Url| {
        if out.len() < MAX_DEVELOPER_LINKS && !is_itch_host(&url) {
            out.push(url);
        }
    };
    if let Some(r) = row(rows, &["links", "link"]) {
        for a in r.cell.select(&sel("a[href]")) {
            if let Some(url) = a.value().attr("href").and_then(|h| web_url(h, base)) {
                push(url);
            }
        }
    }
    for a in doc.select(&sel("a[href]")) {
        if inside_foreign_container(a) {
            continue;
        }
        if let Some(url) = a
            .value()
            .attr("href")
            .and_then(|h| web_url(h, base))
            .filter(is_developer_site)
        {
            push(url);
        }
    }
    out
}

/// The `<img>` under the element with id `header`, if the page has one.
fn cover_url(doc: &Html, base: &Url) -> Option<Url> {
    let img = doc.select(&sel("#header img")).next()?;
    let raw = img
        .value()
        .attr("src")
        .or_else(|| img.value().attr("data-lazy_src"))?;
    web_url(raw, base)
}

/// Platform icons in the buy area, for layouts without a "Platforms" row.
fn platforms_from_icons(doc: &Html) -> Vec<&'static str> {
    const ICONS: [(&str, &str); 5] = [
        ("icon-windows8", "Windows"),
        ("icon-apple", "macOS"),
        ("icon-tux", "Linux"),
        ("icon-android", "Android"),
        ("icon-html5", "Web"),
    ];
    let Some(area) = own(doc, ".buy_row, .header_buy_row, .game_info_panel_widget") else {
        return Vec::new();
    };
    ICONS
        .iter()
        .filter(|(class, _)| area.select(&sel(&format!(".{class}"))).next().is_some())
        .map(|(_, name)| *name)
        .collect()
}
