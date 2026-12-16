use reqwest::Url;

use super::Store;

/// A user rating normalised to a score on a store-specific scale
/// (for example 4.5 out of 5, or 92 out of 100).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rating {
    score: f32,
    scale: f32,
}

// Rating and GameInfo are filled in by the store scrapers added in later stages.
#[allow(dead_code)]
impl Rating {
    /// Returns `None` if the scale is not positive or the score is outside `0..=scale`.
    pub fn new(score: f32, scale: f32) -> Option<Self> {
        let valid =
            score.is_finite() && scale.is_finite() && scale > 0.0 && (0.0..=scale).contains(&score);
        valid.then_some(Self { score, scale })
    }

    pub fn score(&self) -> f32 {
        self.score
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The rating as a percentage of the scale, so ratings from different stores compare.
    pub fn percent(&self) -> f32 {
        self.score / self.scale * 100.0
    }
}

/// Store-independent description of one game.
///
/// Fields a store does not provide stay `None` (or empty for lists).
#[derive(Clone, Debug, PartialEq)]
pub struct GameInfo {
    pub title: String,
    pub store: Store,
    pub store_url: Url,
    pub game_id: Option<String>,
    pub developer: Option<String>,
    pub publisher: Option<String>,
    /// Release date as the store displays it; formats differ between stores.
    pub release_date: Option<String>,
    /// Price as the store displays it, including currency.
    pub price: Option<String>,
    pub short_description: Option<String>,
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    pub supported_languages: Vec<String>,
    /// Operating systems or devices the game runs on, e.g. "Windows".
    pub platforms: Vec<String>,
    pub user_rating: Option<Rating>,
    /// The store's own wording for the rating, e.g. "Very Positive".
    pub review_summary: Option<String>,
    pub review_count: Option<u32>,
    pub screenshot_urls: Vec<Url>,
    /// The developer's page on the store.
    pub developer_link: Option<Url>,
    /// The publisher's website (Steam's `website`).
    pub publisher_link: Option<Url>,
    /// Additional developer links: Patreon, X, ci-en, Gumroad, a website, ...
    pub developer_links: Vec<Url>,
    /// Game version, when a store provides one.
    pub version: Option<String>,
    /// Cover image (store capsule or header art), when the store has one.
    pub cover_url: Option<Url>,
}

#[allow(dead_code)]
impl GameInfo {
    pub fn new(title: impl AsRef<str>, store: Store, store_url: Url) -> Self {
        Self {
            title: title.as_ref().trim().to_owned(),
            store,
            store_url,
            game_id: None,
            developer: None,
            publisher: None,
            release_date: None,
            price: None,
            short_description: None,
            genres: Vec::new(),
            tags: Vec::new(),
            supported_languages: Vec::new(),
            platforms: Vec::new(),
            user_rating: None,
            review_summary: None,
            review_count: None,
            screenshot_urls: Vec::new(),
            developer_link: None,
            publisher_link: None,
            developer_links: Vec::new(),
            version: None,
            cover_url: None,
        }
    }

    /// Adds an extra developer link unless it is present already. Only http(s) URLs are accepted.
    pub fn add_developer_link(&mut self, mut url: Url) -> bool {
        url.set_fragment(None);
        let is_web = matches!(url.scheme(), "http" | "https") && url.has_host();
        if !is_web || self.developer_links.contains(&url) {
            return false;
        }
        self.developer_links.push(url);
        true
    }

    /// Adds a genre unless it is blank or already present (case-insensitive).
    pub fn add_genre(&mut self, genre: &str) -> bool {
        push_unique(&mut self.genres, genre)
    }

    /// Adds a tag unless it is blank or already present (case-insensitive).
    pub fn add_tag(&mut self, tag: &str) -> bool {
        push_unique(&mut self.tags, tag)
    }

    /// Adds a language unless it is blank or already present (case-insensitive).
    pub fn add_language(&mut self, language: &str) -> bool {
        push_unique(&mut self.supported_languages, language)
    }

    /// Adds a platform unless it is blank or already present (case-insensitive).
    pub fn add_platform(&mut self, platform: &str) -> bool {
        push_unique(&mut self.platforms, platform)
    }

    /// Adds a screenshot URL unless it is already present. Only http(s) URLs are accepted.
    pub fn add_screenshot(&mut self, url: Url) -> bool {
        let is_web = matches!(url.scheme(), "http" | "https");
        if !is_web || self.screenshot_urls.contains(&url) {
            return false;
        }
        self.screenshot_urls.push(url);
        true
    }
}

fn push_unique(list: &mut Vec<String>, value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() || list.iter().any(|v| v.eq_ignore_ascii_case(value)) {
        return false;
    }
    list.push(value.to_owned());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn game() -> GameInfo {
        GameInfo::new(
            "  Portal 2 ",
            Store::Steam,
            url("https://store.steampowered.com/app/620"),
        )
    }

    #[test]
    fn new_trims_title_and_leaves_optionals_empty() {
        let g = game();
        assert_eq!(g.title, "Portal 2");
        assert_eq!(g.store, Store::Steam);
        assert!(g.game_id.is_none() && g.developer.is_none() && g.publisher.is_none());
        assert!(g.release_date.is_none() && g.price.is_none() && g.short_description.is_none());
        assert!(g.user_rating.is_none() && g.review_count.is_none() && g.review_summary.is_none());
        assert!(g.genres.is_empty() && g.tags.is_empty() && g.screenshot_urls.is_empty());
        assert!(g.platforms.is_empty());
    }

    #[test]
    fn lists_reject_blank_and_duplicates() {
        let mut g = game();
        assert!(g.add_tag("Puzzle"));
        assert!(!g.add_tag("puzzle"));
        assert!(!g.add_tag("   "));
        assert!(g.add_genre(" Action "));
        assert!(g.add_platform("Windows"));
        assert!(!g.add_platform("windows"));
        assert!(g.add_language("English"));
        assert!(!g.add_language("ENGLISH"));
        assert_eq!(g.tags, ["Puzzle"]);
        assert_eq!(g.genres, ["Action"]);
        assert_eq!(g.supported_languages, ["English"]);
    }

    #[test]
    fn screenshots_are_deduplicated_and_web_only() {
        let mut g = game();
        assert!(g.add_screenshot(url("https://cdn.example/1.jpg")));
        assert!(!g.add_screenshot(url("https://cdn.example/1.jpg")));
        assert!(!g.add_screenshot(url("file:///etc/passwd")));
        assert!(!g.add_screenshot(url("ftp://example.com/a.png")));
        assert!(g.add_screenshot(url("http://cdn.example/2.jpg")));
        assert_eq!(g.screenshot_urls.len(), 2);
    }

    #[test]
    fn rating_validates_and_normalises() {
        assert_eq!(Rating::new(4.5, 5.0).unwrap().percent(), 90.0);
        assert_eq!(Rating::new(92.0, 100.0).unwrap().percent(), 92.0);
        assert!(Rating::new(0.0, 5.0).is_some());
        assert!(Rating::new(5.1, 5.0).is_none());
        assert!(Rating::new(-1.0, 5.0).is_none());
        assert!(Rating::new(1.0, 0.0).is_none());
        assert!(Rating::new(f32::NAN, 5.0).is_none());
    }
}
