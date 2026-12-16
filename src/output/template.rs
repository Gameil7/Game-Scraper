//! The text template: loading `template.txt` and substituting `{variables}`.

use std::io::ErrorKind;
use std::path::Path;

use crate::events::TemplateSource;
use crate::scraper::error::ScrapeError;

/// Built-in template, used when there is no `template.txt` next to the program.
/// It is the same file that ships as `template.txt` in the project root.
pub const DEFAULT_TEMPLATE: &str = include_str!("../../template.txt");

/// Refuse absurdly large templates instead of reading them into memory.
const MAX_TEMPLATE_BYTES: u64 = 1024 * 1024;

/// Reads the template at `path`.
///
/// A missing file means "use the built-in default". Any other problem (not
/// UTF-8, unreadable, too large, a directory) is an error, so a broken custom
/// template is never silently replaced.
pub async fn load(path: &Path) -> Result<(String, TemplateSource), ScrapeError> {
    let fail = |reason: String| ScrapeError::Io(format!("template {} {reason}", path.display()));
    let bytes = match tokio::fs::metadata(path).await {
        Ok(meta) if meta.len() > MAX_TEMPLATE_BYTES => {
            return Err(fail("is larger than 1 MB".into()));
        }
        Ok(_) => tokio::fs::read(path)
            .await
            .map_err(|e| fail(format!("could not be read: {e}")))?,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Ok((DEFAULT_TEMPLATE.to_owned(), TemplateSource::Default));
        }
        Err(e) => return Err(fail(format!("could not be read: {e}"))),
    };
    let text = String::from_utf8(bytes).map_err(|_| fail("must be saved as UTF-8 text".into()))?;
    let text = text
        .strip_prefix('\u{feff}')
        .map(str::to_owned)
        .unwrap_or(text);
    Ok((text, TemplateSource::Custom))
}

/// Replaces `{name}` with its value. Names are case-insensitive.
///
/// - Substitution happens in a single pass, so a value that itself contains
///   `{title}` is not expanded again.
/// - `{{` and `}}` produce literal braces.
/// - Unknown or malformed placeholders are left exactly as written, which
///   makes typos visible in the output.
pub fn render(template: &str, variables: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(template.len() + 256);
    let mut rest = template;
    while let Some(pos) = rest.find(['{', '}']) {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let brace = &tail[..1];
        if tail[1..].starts_with(brace) {
            out.push_str(brace);
            rest = &tail[2..];
        } else if brace == "{" {
            match placeholder(tail, variables) {
                Some((value, len)) => {
                    out.push_str(value);
                    rest = &tail[len..];
                }
                None => {
                    out.push('{');
                    rest = &tail[1..];
                }
            }
        } else {
            out.push('}');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// If `text` starts with a known `{name}`, returns its value and the length consumed.
fn placeholder<'a>(text: &str, variables: &'a [(&str, String)]) -> Option<(&'a str, usize)> {
    let end = text.find('}')?;
    let name = &text[1..end];
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    variables
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| (value.as_str(), end + 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    fn vars() -> Vec<(&'static str, String)> {
        vec![
            ("title", "Portal 2".into()),
            ("store", "Steam".into()),
            ("tricky", "{title}".into()),
        ]
    }

    #[test]
    fn substitutes_known_variables() {
        assert_eq!(render("{title} on {store}", &vars()), "Portal 2 on Steam");
        assert_eq!(
            render("{TITLE}/{Store}", &vars()),
            "Portal 2/Steam",
            "names are case-insensitive"
        );
        assert_eq!(render("no variables", &vars()), "no variables");
        assert_eq!(render("", &vars()), "");
    }

    #[test]
    fn values_are_never_expanded_again() {
        assert_eq!(render("{tricky}", &vars()), "{title}");
    }

    #[test]
    fn unknown_and_malformed_placeholders_stay_visible() {
        assert_eq!(render("{nope}", &vars()), "{nope}");
        assert_eq!(render("{ title }", &vars()), "{ title }");
        assert_eq!(render("{title", &vars()), "{title");
        assert_eq!(render("title}", &vars()), "title}");
        assert_eq!(render("{}", &vars()), "{}");
        assert_eq!(render("{{{title}}}", &vars()), "{Portal 2}");
    }

    #[test]
    fn doubled_braces_are_literal() {
        assert_eq!(render("{{title}} = {title}", &vars()), "{title} = Portal 2");
    }

    #[test]
    fn international_text_is_preserved() {
        let v = [("title", "ゲーム — Ünïcödé 🎮".to_owned())];
        assert_eq!(render("【{title}】", &v), "【ゲーム — Ünïcödé 🎮】");
    }

    #[test]
    fn shipped_template_matches_the_built_in_default() {
        let shipped =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/template.txt")).unwrap();
        assert_eq!(shipped, DEFAULT_TEMPLATE);
        for section in [
            "GAME INFORMATION",
            "DESCRIPTION",
            "SCREENSHOTS",
            "SCRAPE INFORMATION",
        ] {
            assert!(DEFAULT_TEMPLATE.contains(section));
        }
    }

    #[tokio::test]
    async fn missing_template_falls_back_to_the_default() {
        let dir = TempDir::new();
        assert_eq!(
            load(&dir.path().join("template.txt")).await.unwrap(),
            (DEFAULT_TEMPLATE.to_owned(), TemplateSource::Default)
        );
    }

    #[tokio::test]
    async fn custom_template_is_used_and_a_bom_is_removed() {
        let dir = TempDir::new();
        let path = dir.path().join("template.txt");
        std::fs::write(&path, "\u{feff}Name: {title} ★\n").unwrap();
        assert_eq!(
            load(&path).await.unwrap(),
            ("Name: {title} ★\n".to_owned(), TemplateSource::Custom)
        );
    }

    #[tokio::test]
    async fn broken_templates_are_errors_not_silent_defaults() {
        let dir = TempDir::new();
        let path = dir.path().join("template.txt");
        std::fs::write(&path, [0xFF, 0xFE, b'x', 0]).unwrap();
        let err = load(&path).await.unwrap_err();
        assert!(err.to_string().contains("UTF-8"), "{err}");

        std::fs::write(&path, vec![b'x'; 1024 * 1024 + 1]).unwrap();
        assert!(load(&path).await.unwrap_err().to_string().contains("1 MB"));

        let as_dir = dir.path().join("dir");
        std::fs::create_dir(&as_dir).unwrap();
        assert!(load(&as_dir).await.is_err());
    }
}
