//! Subtle store branding in the bottom-right corner of the window.
//!
//! Each store's logo is an SVG looked up first in an `assets/stores/` folder
//! next to the executable (so it can be swapped without rebuilding), then in
//! the copy built into the program. If neither can be used, the store's name
//! is drawn as text in the same place and at the same scale.

use std::sync::Arc;

use gpui_kit::{
    AnyElement, FontWeight, Hsla, Image, ImageFormat, IntoElement, ParentElement, Pixels, Size,
    Styled, div, img, px, rgb,
};

use crate::models::Store;

/// Share of the window (each dimension) the mark may fill.
const WINDOW_FRACTION: f32 = 0.75;
const MARGIN: f32 = 24.0;
/// Longest side the SVG is rasterised at, so scaled-up logos stay sharp.
const RASTER_SIDE: f32 = 900.0;

const EMBEDDED: [(Store, &str); 3] = [
    (Store::Steam, include_str!("../../assets/stores/steam.svg")),
    (
        Store::DlSite,
        include_str!("../../assets/stores/dlsite.svg"),
    ),
    (Store::Itch, include_str!("../../assets/stores/itch.svg")),
];

fn file_name(store: Store) -> &'static str {
    match store {
        Store::Steam => "steam.svg",
        Store::DlSite => "dlsite.svg",
        Store::Itch => "itch.svg",
    }
}

fn accent(store: Store) -> Hsla {
    let hex = match store {
        Store::Steam => 0x66c0f4,
        Store::DlSite => 0x6c7bff,
        Store::Itch => 0xfa5c5c,
    };
    rgb(hex).into()
}

/// Opacity that keeps each logo subtle on the dark background (DLsite's
/// navy needs more than the brighter marks).
fn opacity(store: Store) -> f32 {
    match store {
        Store::Steam | Store::Itch => 0.16,
        Store::DlSite => 0.3,
    }
}

/// A logo ready to draw.
#[derive(Clone)]
pub struct Logo {
    image: Arc<Image>,
    /// Width divided by height.
    aspect: f32,
}

/// Loaded logos; `None` means "use the text fallback" for that store.
pub struct Brands {
    steam: Option<Logo>,
    dlsite: Option<Logo>,
    itch: Option<Logo>,
}

impl Brands {
    /// Reads the logos once at startup.
    pub fn load() -> Self {
        let dir = std::env::current_exe()
            .ok()
            .and_then(|exe| Some(exe.parent()?.join("assets").join("stores")));
        let load = |store| {
            let from_disk = dir
                .as_ref()
                .and_then(|dir| std::fs::read_to_string(dir.join(file_name(store))).ok())
                .and_then(|text| logo_from_svg(&text));
            from_disk.or_else(|| {
                let embedded = EMBEDDED.iter().find(|(s, _)| *s == store)?.1;
                logo_from_svg(embedded)
            })
        };
        Self {
            steam: load(Store::Steam),
            dlsite: load(Store::DlSite),
            itch: load(Store::Itch),
        }
    }

    fn get(&self, store: Store) -> Option<&Logo> {
        match store {
            Store::Steam => self.steam.as_ref(),
            Store::DlSite => self.dlsite.as_ref(),
            Store::Itch => self.itch.as_ref(),
        }
    }
}

fn logo_from_svg(text: &str) -> Option<Logo> {
    let (svg, aspect) = normalise_svg(text)?;
    Some(Logo {
        image: Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes())),
        aspect,
    })
}

/// The root `<svg ...>` tag's attributes as (name, value) pairs, with the byte
/// range of the whole tag.
type Attributes = Vec<(String, String)>;

fn root_tag(text: &str) -> Option<(std::ops::Range<usize>, Attributes)> {
    let start = text.find("<svg")?;
    let end = start + text[start..].find('>')? + 1;
    let inner = text[start + 4..end - 1].trim_end_matches('/');
    let mut attrs = Vec::new();
    let mut rest = inner.trim_start();
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq].trim().to_owned();
        let after = rest[eq + 1..].trim_start();
        let quote = after.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let close = after[1..].find(quote)? + 1;
        attrs.push((name, after[1..close].to_owned()));
        rest = after[close + 1..].trim_start();
    }
    Some((start..end, attrs))
}

fn number(value: &str) -> Option<f32> {
    let trimmed = value.trim().trim_end_matches("px");
    trimmed
        .parse::<f32>()
        .ok()
        .filter(|n| n.is_finite() && *n > 0.0)
}

/// Gives the SVG an explicit large size and a `viewBox`, so it is drawn
/// sharply when scaled up, and returns it with its aspect ratio. `None` if the
/// SVG has no usable size information.
fn normalise_svg(text: &str) -> Option<(String, f32)> {
    let (range, attrs) = root_tag(text)?;
    let get = |name: &str| {
        attrs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    };
    let view_box = get("viewBox").and_then(|v| {
        let parts: Vec<f32> = v
            .split([' ', ','])
            .filter(|p| !p.is_empty())
            .filter_map(|p| p.parse().ok())
            .collect();
        (parts.len() == 4 && parts[2] > 0.0 && parts[3] > 0.0)
            .then(|| (parts[0], parts[1], parts[2], parts[3]))
    });
    let (min_x, min_y, w, h) = match view_box {
        Some(vb) => vb,
        None => (0.0, 0.0, number(get("width")?)?, number(get("height")?)?),
    };
    let aspect = w / h;
    let (out_w, out_h) = if aspect >= 1.0 {
        (RASTER_SIDE, RASTER_SIDE / aspect)
    } else {
        (RASTER_SIDE * aspect, RASTER_SIDE)
    };
    let mut tag = String::from("<svg");
    for (name, value) in attrs
        .iter()
        .filter(|(n, _)| !matches!(n.as_str(), "width" | "height" | "viewBox"))
    {
        tag.push_str(&format!(" {name}=\"{value}\""));
    }
    tag.push_str(&format!(
        " width=\"{out_w:.0}\" height=\"{out_h:.0}\" viewBox=\"{min_x} {min_y} {w} {h}\">"
    ));
    Some((
        format!("{}{tag}{}", &text[..range.start], &text[range.end..]),
        aspect,
    ))
}

/// Size of the mark: it fits inside `WINDOW_FRACTION` of the window in both
/// directions and keeps its aspect ratio.
fn mark_size(window: Size<Pixels>, aspect: f32) -> (f32, f32) {
    let max_w = f32::from(window.width) * WINDOW_FRACTION;
    let max_h = f32::from(window.height) * WINDOW_FRACTION;
    let w = max_w.min(max_h * aspect);
    (w, w / aspect)
}

/// The branding for `store` placed bottom-right, or `None` for the neutral background.
pub fn watermark(
    store: Option<Store>,
    brands: &Brands,
    window: Size<Pixels>,
) -> Option<AnyElement> {
    let store = store?;
    let holder = div().absolute().right(px(MARGIN)).bottom(px(MARGIN));
    Some(match brands.get(store) {
        Some(logo) => {
            let (w, h) = mark_size(window, logo.aspect);
            holder
                .w(px(w))
                .h(px(h))
                .child(
                    img(Arc::clone(&logo.image))
                        .size_full()
                        .opacity(opacity(store)),
                )
                .into_any_element()
        }
        None => {
            // Same box as a logo would get: as wide as possible within it.
            let name = store.name();
            let (w, h) = mark_size(window, name.chars().count() as f32 * 0.6);
            holder
                .w(px(w))
                .h(px(h))
                .flex()
                .items_center()
                .justify_end()
                .child(
                    div()
                        .text_size(px(h))
                        .line_height(px(h))
                        .font_weight(FontWeight::BOLD)
                        .text_color(accent(store).opacity(0.13))
                        .child(name),
                )
                .into_any_element()
        }
    })
}

impl Brands {
    /// All logos missing, forcing the text fallback (used in tests).
    #[cfg(test)]
    fn none() -> Self {
        Self {
            steam: None,
            dlsite: None,
            itch: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::size;

    #[test]
    fn the_shipped_logos_are_usable() {
        for (store, text) in EMBEDDED {
            let (svg, aspect) = normalise_svg(text).unwrap_or_else(|| panic!("{store:?}"));
            assert!(aspect > 0.2 && aspect < 8.0, "{store:?} {aspect}");
            assert!(svg.contains("width=\"") && svg.contains("viewBox=\""));
        }
        let brands = Brands::load();
        assert!(brands.steam.is_some() && brands.dlsite.is_some() && brands.itch.is_some());
    }

    #[test]
    fn aspect_ratios_come_from_view_box_or_size() {
        let (svg, a) =
            normalise_svg(r##"<svg xmlns="x" viewBox="0 0 65 65" fill="#fff"><g/></svg>"##)
                .unwrap();
        assert_eq!(a, 1.0);
        assert!(
            svg.contains(r#"width="900" height="900" viewBox="0 0 65 65""#)
                && svg.contains(r##"fill="#fff""##)
        );
        let (svg, a) = normalise_svg(r#"<svg width="402" height="114"><g/></svg>"#).unwrap();
        assert!((a - 402.0 / 114.0).abs() < 1e-6);
        assert!(svg.contains(r#"viewBox="0 0 402 114""#) && svg.matches("width=").count() == 1);
        let (svg, _) = normalise_svg(
            r#"<svg viewBox="0 0 774.7776 198.92646" height="198.93" width="774.78"><g/></svg>"#,
        )
        .unwrap();
        assert_eq!(
            svg.matches("height=").count(),
            1,
            "old size attributes are replaced"
        );
    }

    #[test]
    fn unusable_svgs_are_rejected() {
        for bad in [
            "",
            "not svg",
            "<svg>",
            "<svg width=\"0\" height=\"5\"></svg>",
            "<svg></svg>",
            "<svg width=\"a\" height=\"b\"></svg>",
        ] {
            assert!(normalise_svg(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn the_mark_fits_inside_the_window_fraction() {
        let window = size(px(900.0), px(680.0));
        let (w, h) = mark_size(window, 1.0);
        assert!(
            (h - 680.0 * WINDOW_FRACTION).abs() < 0.01 && (w - h).abs() < 0.01,
            "square logos are limited by height"
        );
        let (w, h) = mark_size(window, 4.0);
        assert!(
            (w - 900.0 * WINDOW_FRACTION).abs() < 0.01 && (w / h - 4.0).abs() < 0.01,
            "wide logos by width"
        );
    }

    #[test]
    fn nothing_is_drawn_without_a_store_and_text_is_the_fallback() {
        let window = size(px(900.0), px(680.0));
        assert!(watermark(None, &Brands::none(), window).is_none());
        assert!(watermark(Some(Store::Itch), &Brands::none(), window).is_some());
        assert!(watermark(Some(Store::Itch), &Brands::load(), window).is_some());
    }
}
