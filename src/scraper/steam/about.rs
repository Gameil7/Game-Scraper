//! Converts Steam's `about_the_game` HTML into plain text.
//!
//! Images and videos are replaced by numbered placeholders (`[dev_img_1]`,
//! `[dev_img_2]`, ...) and their URLs are returned in the same order, so the
//! downloader can save them as `dev_img_<number>.<ext>`.

use reqwest::Url;
use scraper::{ElementRef, Html};

/// Most media files taken from one description.
const MAX_MEDIA: usize = 60;

const BASE: &str = "https://store.steampowered.com/";

/// Placeholder text for the media file with this 1-based number.
pub fn placeholder(number: usize) -> String {
    format!("[dev_img_{number}]")
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct About {
    /// Plain text with a placeholder line for each media file.
    pub text: String,
    /// Media URLs; the placeholder number is the position here plus one.
    pub media: Vec<Url>,
}

pub fn parse(html: &str) -> About {
    let fragment = Html::parse_fragment(html);
    let mut walker = Walker::default();
    walker.walk(fragment.root_element());
    About {
        text: tidy(&walker.out),
        media: walker.media,
    }
}

#[derive(Default)]
struct Walker {
    out: String,
    media: Vec<Url>,
}

impl Walker {
    fn walk(&mut self, node: ElementRef<'_>) {
        for child in node.children() {
            if let Some(text) = child.value().as_text() {
                self.text(text);
                continue;
            }
            let Some(element) = ElementRef::wrap(child) else {
                continue;
            };
            {
                {
                    let el = element.value();
                    let name = el.name();
                    match name {
                        "script" | "style" | "iframe" | "noscript" | "template" => {}
                        "br" => self.out.push('\n'),
                        "img" => {
                            let src = el.attr("src").or_else(|| el.attr("data-src"));
                            self.add_media(src);
                        }
                        "video" => {
                            let src = el.attr("src").or_else(|| {
                                element
                                    .children()
                                    .filter_map(|c| c.value().as_element())
                                    .filter(|e| e.name() == "source")
                                    .find_map(|e| e.attr("src"))
                            });
                            self.add_media(src);
                        }
                        "li" => {
                            if !self.out.ends_with('\n') {
                                self.out.push('\n');
                            }
                            self.out.push_str("- ");
                            self.walk(element);
                            self.out.push('\n');
                        }
                        "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol"
                        | "blockquote" | "table" | "tr" => {
                            self.out.push_str("\n\n");
                            self.walk(element);
                            self.out.push_str("\n\n");
                        }
                        _ => self.walk(element),
                    }
                }
            }
        }
    }

    /// Text nodes: whitespace (including source line breaks) becomes single spaces.
    fn text(&mut self, text: &str) {
        let starts = text.starts_with(char::is_whitespace);
        let ends = text.ends_with(char::is_whitespace);
        let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if words.is_empty() {
            if !text.is_empty() && !self.out.ends_with([' ', '\n']) {
                self.out.push(' ');
            }
            return;
        }
        if starts && !self.out.ends_with([' ', '\n']) {
            self.out.push(' ');
        }
        self.out.push_str(&words);
        if ends {
            self.out.push(' ');
        }
    }

    fn add_media(&mut self, src: Option<&str>) {
        let Some(url) = src.and_then(resolve) else {
            return;
        };
        let number = match self.media.iter().position(|u| *u == url) {
            Some(i) => i + 1,
            None if self.media.len() < MAX_MEDIA => {
                self.media.push(url);
                self.media.len()
            }
            None => return,
        };
        self.out.push_str("\n\n");
        self.out.push_str(&placeholder(number));
        self.out.push_str("\n\n");
    }
}

/// Absolute http(s) URL without query or fragment (Steam adds `?t=` cache stamps).
fn resolve(src: &str) -> Option<Url> {
    let base = Url::parse(BASE).ok()?;
    let mut url = base.join(src.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    Some(url)
}

/// Trims every line and keeps at most one blank line in a row.
fn tidy(raw: &str) -> String {
    let mut lines: Vec<&str> = Vec::new();
    for line in raw.lines().map(str::trim) {
        if line.is_empty() && lines.last().is_none_or(|l| l.is_empty()) {
            continue;
        }
        lines.push(line);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<p class="bb_paragraph" > <span class="bb_img_ctn"><img class="bb_img" src="https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/1551530/extras/a.avif?t=1749381325" width=616 height=72 /></span>Just as Alcy's about to graduate, a &quot;mystery&quot; appears.</p><p class="bb_paragraph" ><strong>Saving the world through kindness</strong> <br>Everyone on Anatol is nice.</p>"#;

    #[test]
    fn replaces_images_with_numbered_placeholders_and_strips_tags() {
        let about = parse(SAMPLE);
        assert_eq!(
            about.text,
            "[dev_img_1]\n\nJust as Alcy's about to graduate, a \"mystery\" appears.\n\n\
             Saving the world through kindness\nEveryone on Anatol is nice."
        );
        assert_eq!(about.media.len(), 1);
        assert_eq!(
            about.media[0].as_str(),
            "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/1551530/extras/a.avif"
        );
        assert!(!about.text.contains('<'));
    }

    #[test]
    fn repeated_media_reuses_its_number_and_order_is_kept() {
        let about = parse(
            r#"<img src="/a.gif"><p>x</p><img src="https://cdn.example/b.png"><img src="/a.gif?t=2">"#,
        );
        assert_eq!(about.media.len(), 2);
        assert_eq!(about.text, "[dev_img_1]\n\nx\n\n[dev_img_2]\n\n[dev_img_1]");
        assert_eq!(
            about.media[0].as_str(),
            "https://store.steampowered.com/a.gif"
        );
    }

    #[test]
    fn videos_lists_and_unsafe_sources() {
        let about = parse(
            r#"<h2>Features</h2><ul><li>One</li><li>Two <b>bold</b></li></ul>
            <video><source src="https://cdn.example/t.webm" type="video/webm"></video>
            <img src="data:image/png;base64,AAAA"><img src="javascript:x"><script>alert(1)</script>"#,
        );
        assert_eq!(about.text, "Features\n\n- One\n- Two bold\n\n[dev_img_1]");
        assert_eq!(about.media.len(), 1);
        assert_eq!(about.media[0].as_str(), "https://cdn.example/t.webm");
    }

    #[test]
    fn empty_input_gives_nothing() {
        assert_eq!(parse(" <p> </p> "), About::default());
    }

    #[test]
    fn media_count_is_capped() {
        let html: String = (0..80)
            .map(|i| format!(r#"<img src="https://cdn.example/{i}.png">"#))
            .collect();
        assert_eq!(parse(&html).media.len(), MAX_MEDIA);
    }
}
