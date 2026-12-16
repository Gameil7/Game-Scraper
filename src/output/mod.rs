//! The output manager: where files go, how folders are named, and the text file.
//!
//! Layout, next to the program:
//!
//! ```text
//! Scrapped/
//!   Example Game/
//!     game_info.txt
//!     cover.jpg
//!     Screenshots/01.jpg ...
//! ```

mod folder;
mod open;
mod report;
mod template;

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::downloader::DownloadOutcome;
use crate::models::{GameInfo, Store};
use crate::scraper::error::ScrapeError;

pub use folder::{GameFolder, Placement, find_existing, with_game_folder, write_new_file};
pub use open::{open_folder, open_url};
pub use template::load as load_template;

/// Name of the output folder created next to the executable.
pub const OUTPUT_FOLDER: &str = "Scrapped";
/// Optional template file next to the executable.
pub const TEMPLATE_FILE: &str = "template.txt";

/// Where output goes and where the optional template is read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputConfig {
    /// The `Scrapped` folder that holds one folder per game.
    pub root: PathBuf,
    pub template_path: PathBuf,
}

impl OutputConfig {
    /// Locations next to the running executable (never the working directory).
    pub fn next_to_executable() -> Result<Self, ScrapeError> {
        let exe = std::env::current_exe()
            .map_err(|e| ScrapeError::Io(format!("could not find the program's location: {e}")))?;
        Self::for_executable(&exe)
    }

    /// Locations next to the executable at `exe`.
    pub fn for_executable(exe: &Path) -> Result<Self, ScrapeError> {
        let dir = exe.parent().ok_or_else(|| {
            ScrapeError::Io(format!("the program path {} has no folder", exe.display()))
        })?;
        Ok(Self {
            root: dir.join(OUTPUT_FOLDER),
            template_path: dir.join(TEMPLATE_FILE),
        })
    }
}

/// Renders the information file from `template` (see [`load_template`]).
pub fn render_info(
    template: &str,
    info: &GameInfo,
    outcome: &DownloadOutcome,
    scraped_at: SystemTime,
) -> String {
    template::render(template, &report::variables(info, outcome, scraped_at))
}

/// True if `text` contains Japanese script (kana or kanji).
fn has_japanese(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(c,
            '\u{3040}'..='\u{30FF}'   // hiragana, katakana
            | '\u{31F0}'..='\u{31FF}' // katakana extensions
            | '\u{3400}'..='\u{4DBF}' // CJK extension A
            | '\u{4E00}'..='\u{9FFF}' // CJK ideographs
            | '\u{FF66}'..='\u{FF9F}') // half-width katakana
    })
}

/// The title and game ID that name a game's folder. A DLsite game with a
/// Japanese title is named by its RJ code instead (the ID is then not added
/// a second time when the name has to be made unique).
pub fn folder_naming(info: &GameInfo) -> (&str, Option<&str>) {
    let id = info.game_id.as_deref();
    match id {
        Some(code) if info.store == Store::DlSite && has_japanese(&info.title) => (code, None),
        _ => (&info.title, id),
    }
}

/// Name of the information file inside every game folder.
pub const INFO_FILE: &str = "game_info.txt";

/// Writes `<folder>/game_info.txt`.
pub async fn write_info_file(
    folder: &folder::GameFolder,
    content: &str,
) -> Result<PathBuf, ScrapeError> {
    write_new_file(folder.path(), INFO_FILE, content).await
}

const FALLBACK_NAME: &str = "Untitled Game";
const MAX_NAME_CHARS: usize = 80;
/// Names Windows refuses as file or folder names, with or without an extension.
const WINDOWS_RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Turns arbitrary text (a game title) into one safe path component that is
/// valid on Windows and Linux: no separators or reserved characters, no
/// trailing dots or spaces, no reserved device names, and a bounded length.
pub fn sanitize_name(name: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let collapsed = replaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let shortened: String = collapsed.chars().take(MAX_NAME_CHARS).collect();
    let trimmed = shortened.trim_matches(|c: char| c == '.' || c == ' ');
    if trimmed.is_empty() || trimmed.chars().all(|c| c == '_') {
        return FALLBACK_NAME.to_owned();
    }
    let base = trimmed.split('.').next().unwrap_or(trimmed).trim_end();
    if WINDOWS_RESERVED
        .iter()
        .any(|r| r.eq_ignore_ascii_case(base))
    {
        return format!("_{trimmed}");
    }
    trimmed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_template_puts_the_steam_publisher_line_under_the_developer_links() {
        let mut info = GameInfo::new(
            "Game",
            Store::Steam,
            reqwest::Url::parse("https://store.steampowered.com/app/1/").unwrap(),
        );
        info.publisher = Some("Kagura".into());
        info.publisher_link = reqwest::Url::parse("https://kagura.com/").ok();
        let text = render_info(
            template::DEFAULT_TEMPLATE,
            &info,
            &DownloadOutcome::default(),
            SystemTime::UNIX_EPOCH,
        );
        assert!(
            text.contains(
                "Developer Links: N/A\n[b]Publishers[/b]: Kagura - [url=\"https://kagura.com/\"]website[/url]\nVersion: v1.0"
            ),
            "{text}"
        );
        info.store = Store::Itch;
        let text = render_info(
            template::DEFAULT_TEMPLATE,
            &info,
            &DownloadOutcome::default(),
            SystemTime::UNIX_EPOCH,
        );
        assert!(
            text.contains("Developer Links: N/A\nVersion: v1.0"),
            "{text}"
        );
    }

    #[test]
    fn japanese_dlsite_titles_use_the_rj_code_for_the_folder() {
        let url = || reqwest::Url::parse("https://www.dlsite.com/").unwrap();
        let mut info = GameInfo::new("ダンジョン探索 RPG", Store::DlSite, url());
        info.game_id = Some("RJ123456".into());
        assert_eq!(folder_naming(&info), ("RJ123456", None));

        info.title = "Sample Quest".into();
        assert_eq!(folder_naming(&info), ("Sample Quest", Some("RJ123456")));

        let mut other = GameInfo::new("ゲーム", Store::Steam, url());
        other.game_id = Some("620".into());
        assert_eq!(
            folder_naming(&other),
            ("ゲーム", Some("620")),
            "only DLsite"
        );

        let no_id = GameInfo::new("ゲーム", Store::DlSite, url());
        assert_eq!(folder_naming(&no_id), ("ゲーム", None));
    }

    #[test]
    fn locations_are_next_to_the_executable() {
        let exe = Path::new("/opt/games/tools/scrapped");
        let c = OutputConfig::for_executable(exe).unwrap();
        assert_eq!(c.root, Path::new("/opt/games/tools/Scrapped"));
        assert_eq!(c.template_path, Path::new("/opt/games/tools/template.txt"));
        assert!(OutputConfig::for_executable(Path::new("/")).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_locations_are_next_to_the_executable() {
        let c = OutputConfig::for_executable(Path::new(r"C:\Tools\scrapped.exe")).unwrap();
        assert_eq!(c.root, Path::new(r"C:\Tools\Scrapped"));
    }

    #[test]
    fn the_real_executable_location_is_used_not_the_working_directory() {
        let c = OutputConfig::next_to_executable().unwrap();
        let exe_dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .to_owned();
        assert_eq!(c.root, exe_dir.join("Scrapped"));
        assert_eq!(c.template_path, exe_dir.join("template.txt"));
    }

    #[test]
    fn keeps_normal_titles() {
        assert_eq!(sanitize_name("Portal 2"), "Portal 2");
        assert_eq!(sanitize_name("  Spaced   Out  "), "Spaced Out");
        assert_eq!(sanitize_name("ゲーム タイトル"), "ゲーム タイトル");
    }

    #[test]
    fn removes_path_separators_and_reserved_characters() {
        assert_eq!(sanitize_name("../../etc/passwd"), "_.._etc_passwd");
        for bad in [
            "a/b", "a\\b", "a:b", "a*b", "a?b", "a\"b", "a<b>", "a|b", "a\0b", "a\nb",
        ] {
            let clean = sanitize_name(bad);
            assert!(
                !clean.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|', '\0', '\n']),
                "{bad:?} -> {clean:?}"
            );
        }
        assert_eq!(sanitize_name("Half/Life: Alyx?"), "Half_Life_ Alyx_");
    }

    #[test]
    fn never_yields_a_traversal_or_empty_name() {
        for bad in ["", "   ", "..", ".", "...", "/", "///", "???", "\\"] {
            assert_eq!(sanitize_name(bad), FALLBACK_NAME, "{bad:?}");
        }
        let p = Path::new("root").join(sanitize_name("../../escape"));
        assert_eq!(p.parent(), Some(Path::new("root")), "{p:?}");
        assert!(p.components().all(|c| c != std::path::Component::ParentDir));
    }

    #[test]
    fn trims_trailing_dots_and_spaces_for_windows() {
        assert_eq!(sanitize_name("Game."), "Game");
        assert_eq!(sanitize_name("Game . "), "Game");
    }

    #[test]
    fn avoids_windows_device_names() {
        assert_eq!(sanitize_name("CON"), "_CON");
        assert_eq!(sanitize_name("nul"), "_nul");
        assert_eq!(sanitize_name("COM1.txt"), "_COM1.txt");
        assert_eq!(sanitize_name("Console"), "Console");
    }

    #[test]
    fn limits_length() {
        let long = "x".repeat(500);
        assert_eq!(sanitize_name(&long).chars().count(), MAX_NAME_CHARS);
    }

    /// Every store's extracted data renders into a complete info file with an
    /// ISO release date and no leftover placeholders.
    #[test]
    fn every_store_renders_a_complete_info_file() {
        use crate::scraper::StoreScraper;
        use crate::scraper::dlsite::DlsiteScraper;
        use crate::scraper::http::FetchedPage;
        use crate::scraper::itch::ItchScraper;
        use crate::scraper::steam::SteamScraper;
        use crate::scraper::{GameRef, parse_game_url};

        fn page(body: &str, game: &GameRef) -> FetchedPage {
            FetchedPage {
                final_url: game.url.clone(),
                body: body.to_owned(),
                related: Vec::new(),
            }
        }
        let steam = parse_game_url("https://store.steampowered.com/app/620/").unwrap();
        let dlsite =
            parse_game_url("https://www.dlsite.com/maniax/work/=/product_id/RJ000001.html")
                .unwrap();
        let itch = parse_game_url("https://starlight-studio.itch.io/cafe-nebula").unwrap();
        let infos = [
            SteamScraper.extract(
                &page(
                    include_str!("../../fixtures/steam/appdetails_portal2.json"),
                    &steam,
                ),
                &steam,
            ),
            DlsiteScraper.extract(
                &page(
                    include_str!("../../fixtures/dlsite/product_full.json"),
                    &dlsite,
                ),
                &dlsite,
            ),
            ItchScraper.extract(
                &page(
                    include_str!("../../fixtures/itch/game_full_paid.html"),
                    &itch,
                ),
                &itch,
            ),
        ];
        for info in infos {
            let info = info.unwrap();
            let text = render_info(
                template::DEFAULT_TEMPLATE,
                &info,
                &DownloadOutcome::default(),
                SystemTime::UNIX_EPOCH,
            );
            let date = text
                .lines()
                .find_map(|l| l.strip_prefix("Release Date: "))
                .unwrap();
            let iso = date.len() == 10
                && date.bytes().enumerate().all(|(i, b)| {
                    if i == 4 || i == 7 {
                        b == b'-'
                    } else {
                        b.is_ascii_digit()
                    }
                });
            assert!(
                iso,
                "{:?}: release date {date:?} is not YYYY-MM-DD",
                info.store
            );
            assert!(text.contains(&format!("Title: {}", info.title)), "{text}");
            assert!(
                !text.contains('{') && !text.contains("<b>") && !text.contains("&amp;"),
                "{text}"
            );
            assert!(
                text.contains("Screenshots downloaded: N/A"),
                "nothing was downloaded in this test"
            );
        }
    }
}
