//! Creating the per-game folder safely: unique names, never overwriting,
//! and removing a folder this run created if the run fails.

use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use super::sanitize_name;
use crate::scraper::error::ScrapeError;

/// How many alternative names to try before giving up.
const MAX_ATTEMPTS: usize = 1000;

/// A game folder created by this run. It is removed again unless
/// [`commit`](GameFolder::commit) is called, so failures (and even panics or
/// cancelled tasks) do not leave incomplete output behind.
#[derive(Debug)]
pub struct GameFolder {
    root: PathBuf,
    path: PathBuf,
    #[cfg(test)]
    name: String,
    /// Set when this folder replaces an existing one (by name) on commit.
    replaces: Option<String>,
    keep: bool,
}

/// The folder name to try on attempt `attempt` (0-based).
///
/// `Name`, then `Name [id]` if the game has an ID, then numeric suffixes
/// (`Name [id] (2)` or `Name (2)`, ...).
fn candidate_name(base: &str, id: Option<&str>, attempt: usize) -> String {
    let id_name = id.map(sanitize_name).map(|id| format!("{base} [{id}]"));
    match (attempt, id_name) {
        (0, _) => base.to_owned(),
        (1, Some(with_id)) => with_id,
        (n, with_id) => {
            let stem = with_id.unwrap_or_else(|| base.to_owned());
            let first_numbered = if id.is_some() { 2 } else { 1 };
            format!("{stem} ({})", n - first_numbered + 2)
        }
    }
}

/// A name that is exactly one plain path component.
fn is_single_component(name: &str) -> bool {
    let mut components = Path::new(name).components();
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    )
}

fn io_error(action: &str, path: &Path, error: std::io::Error) -> ScrapeError {
    ScrapeError::Io(format!("could not {action} {}: {error}", path.display()))
}

impl GameFolder {
    /// Creates a new, empty folder for `title` inside `root` (created if needed).
    ///
    /// Existing folders are never reused: if the name is taken, the game ID and
    /// then a number are added. `create_dir` fails when the name exists, so two
    /// scrapes racing for the same name cannot end up in the same folder.
    pub async fn reserve(root: &Path, title: &str, id: Option<&str>) -> Result<Self, ScrapeError> {
        tokio::fs::create_dir_all(root)
            .await
            .map_err(|e| io_error("create the output folder", root, e))?;
        let base = sanitize_name(title);
        for attempt in 0..MAX_ATTEMPTS {
            let name = candidate_name(&base, id, attempt);
            if !is_single_component(&name) {
                return Err(ScrapeError::Io(format!(
                    "refusing unsafe folder name {name:?}"
                )));
            }
            let path = root.join(&name);
            match tokio::fs::create_dir(&path).await {
                Ok(()) => {
                    return Ok(Self {
                        root: root.to_owned(),
                        path,
                        #[cfg(test)]
                        name,
                        replaces: None,
                        keep: false,
                    });
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(io_error("create the game folder", &path, e)),
            }
        }
        Err(ScrapeError::Io(format!(
            "could not find a free folder name for {base:?} in {}",
            root.display()
        )))
    }

    /// Creates a staging folder that will replace the existing folder `existing`
    /// when committed. The old folder is untouched until the new one is
    /// complete, so a failed or cancelled rescrape loses nothing.
    pub async fn reserve_replacement(root: &Path, existing: &str) -> Result<Self, ScrapeError> {
        if !is_single_component(existing) {
            return Err(ScrapeError::Io(format!(
                "refusing unsafe folder name {existing:?}"
            )));
        }
        let target = root.join(existing);
        match tokio::fs::symlink_metadata(&target).await {
            Ok(meta) if meta.is_dir() => {}
            _ => {
                return Err(ScrapeError::Io(format!(
                    "{} is no longer a folder",
                    target.display()
                )));
            }
        }
        for attempt in 1..=MAX_ATTEMPTS {
            let path = root.join(format!(".{existing}.new-{attempt}"));
            match tokio::fs::create_dir(&path).await {
                Ok(()) => {
                    return Ok(Self {
                        root: root.to_owned(),
                        path,
                        #[cfg(test)]
                        name: existing.to_owned(),
                        replaces: Some(existing.to_owned()),
                        keep: false,
                    });
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(io_error("create a temporary folder", &path, e)),
            }
        }
        Err(ScrapeError::Io(format!(
            "could not create a temporary folder in {}",
            root.display()
        )))
    }

    /// Where files are written while the run is in progress.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The folder's final name.
    #[cfg(test)]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Makes the folder final and returns its path.
    ///
    /// For a replacement, the old folder is renamed aside, the new one moved
    /// into place, and only then is the old one deleted. If any step fails the
    /// old folder is put back and the new one is removed.
    pub fn commit(mut self) -> Result<PathBuf, ScrapeError> {
        let Some(existing) = self.replaces.clone() else {
            self.keep = true;
            return Ok(self.path.clone());
        };
        let target = self.root.join(&existing);
        let backup = (1..=MAX_ATTEMPTS)
            .map(|n| self.root.join(format!(".{existing}.old-{n}")))
            .find(|p| std::fs::symlink_metadata(p).is_err())
            .ok_or_else(|| ScrapeError::Io("could not find a free backup name".into()))?;
        std::fs::rename(&target, &backup)
            .map_err(|e| io_error("move the old folder aside", &target, e))?;
        if let Err(e) = std::fs::rename(&self.path, &target) {
            if let Err(restore) = std::fs::rename(&backup, &target) {
                eprintln!("Output: could not restore {}: {restore}", target.display());
            }
            return Err(io_error("move the new folder into place", &target, e));
        }
        self.keep = true;
        if let Err(e) = std::fs::remove_dir_all(&backup) {
            eprintln!(
                "Output: could not remove the old data at {}: {e}",
                backup.display()
            );
        }
        Ok(target)
    }

    /// Removes the folder this run created, reporting any problem.
    pub async fn discard(mut self) -> Result<(), ScrapeError> {
        self.keep = true; // `Drop` has nothing left to do
        if self.path.parent() != Some(self.root.as_path()) {
            return Err(ScrapeError::Io(format!(
                "refusing to remove {}",
                self.path.display()
            )));
        }
        tokio::fs::remove_dir_all(&self.path)
            .await
            .map_err(|e| io_error("remove the incomplete folder", &self.path, e))
    }
}

impl Drop for GameFolder {
    /// Safety net for panics and cancelled tasks. A failure here cannot be
    /// reported (we may be unwinding), so the explicit `discard` is preferred.
    fn drop(&mut self) {
        if !self.keep && self.path.parent() == Some(self.root.as_path()) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// Where a new game folder goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Placement {
    /// A fresh folder; names are made unique, nothing existing is touched.
    New,
    /// Replace the existing folder with this name once the new one is complete.
    Replace(String),
}

/// Creates a game folder, runs `work` inside it, and keeps the folder only if
/// `work` and the final commit succeed. On failure the folder is removed and
/// the error returned.
pub async fn with_game_folder<T>(
    root: &Path,
    title: &str,
    id: Option<&str>,
    placement: &Placement,
    work: impl AsyncFnOnce(&GameFolder) -> Result<T, ScrapeError>,
) -> Result<(PathBuf, T), ScrapeError> {
    let folder = match placement {
        Placement::New => GameFolder::reserve(root, title, id).await?,
        Placement::Replace(name) => GameFolder::reserve_replacement(root, name).await?,
    };
    match work(&folder).await {
        // A failed commit drops the folder, which removes it.
        Ok(value) => folder.commit().map(|path| (path, value)),
        Err(error) => {
            if let Err(cleanup) = folder.discard().await {
                eprintln!("Output: {cleanup}");
            }
            Err(error)
        }
    }
}

/// The existing folder for this game, if any: `Name [ID]` first (it can only
/// be this game), then `Name`. Returns the folder's name and path.
pub fn find_existing(root: &Path, title: &str, id: Option<&str>) -> Option<(String, PathBuf)> {
    let base = sanitize_name(title);
    let mut names = Vec::new();
    if id.is_some() {
        names.push(candidate_name(&base, id, 1));
    }
    names.push(base);
    names.into_iter().find_map(|name| {
        let path = root.join(&name);
        (std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) && is_single_component(&name))
            .then_some((name, path))
    })
}

/// Writes `content` to `<folder>/<file_name>` as UTF-8 through a temporary
/// file. An existing file is never replaced.
pub async fn write_new_file(
    folder: &Path,
    file_name: &str,
    content: &str,
) -> Result<PathBuf, ScrapeError> {
    if !is_single_component(file_name) {
        return Err(ScrapeError::Io(format!(
            "refusing unsafe file name {file_name:?}"
        )));
    }
    let target = folder.join(file_name);
    let partial = folder.join(format!("{file_name}.part"));
    if tokio::fs::try_exists(&target)
        .await
        .map_err(|e| io_error("check", &target, e))?
    {
        return Err(ScrapeError::Io(format!(
            "{} already exists and was not replaced",
            target.display()
        )));
    }
    if let Err(e) = tokio::fs::write(&partial, content.as_bytes()).await {
        return Err(io_error("write", &partial, e));
    }
    if let Err(e) = tokio::fs::rename(&partial, &target).await {
        // Best effort: the rename error below is the one worth reporting.
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(io_error("save", &target, e));
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    #[test]
    fn candidate_names_follow_the_strategy() {
        assert_eq!(candidate_name("Game", Some("620"), 0), "Game");
        assert_eq!(candidate_name("Game", Some("620"), 1), "Game [620]");
        assert_eq!(candidate_name("Game", Some("620"), 2), "Game [620] (2)");
        assert_eq!(candidate_name("Game", Some("620"), 3), "Game [620] (3)");
        assert_eq!(candidate_name("Game", None, 0), "Game");
        assert_eq!(candidate_name("Game", None, 1), "Game (2)");
        assert_eq!(candidate_name("Game", None, 2), "Game (3)");
    }

    #[tokio::test]
    async fn duplicate_names_never_reuse_a_folder() {
        let root = TempDir::new();
        let a = GameFolder::reserve(root.path(), "Game", Some("620"))
            .await
            .unwrap();
        let b = GameFolder::reserve(root.path(), "Game", Some("620"))
            .await
            .unwrap();
        let c = GameFolder::reserve(root.path(), "Game", Some("620"))
            .await
            .unwrap();
        assert_eq!(
            (a.name(), b.name(), c.name()),
            ("Game", "Game [620]", "Game [620] (2)")
        );

        let x = GameFolder::reserve(root.path(), "Other", None)
            .await
            .unwrap();
        let y = GameFolder::reserve(root.path(), "Other", None)
            .await
            .unwrap();
        let z = GameFolder::reserve(root.path(), "Other", None)
            .await
            .unwrap();
        assert_eq!(
            (x.name(), y.name(), z.name()),
            ("Other", "Other (2)", "Other (3)")
        );
        for f in [&a, &b, &c, &x, &y, &z] {
            assert!(f.path().is_dir());
        }
    }

    #[tokio::test]
    async fn a_file_with_the_same_name_is_not_overwritten_either() {
        let root = TempDir::new();
        std::fs::write(root.path().join("Game"), b"i am a file").unwrap();
        let f = GameFolder::reserve(root.path(), "Game", None)
            .await
            .unwrap();
        assert_eq!(f.name(), "Game (2)");
        assert_eq!(
            std::fs::read(root.path().join("Game")).unwrap(),
            b"i am a file"
        );
    }

    #[tokio::test]
    async fn existing_data_is_left_untouched() {
        let root = TempDir::new();
        let first = GameFolder::reserve(root.path(), "Game", None)
            .await
            .unwrap();
        std::fs::write(first.path().join("game_info.txt"), "precious").unwrap();
        let first_path = first.commit().unwrap();
        let second = GameFolder::reserve(root.path(), "Game", None)
            .await
            .unwrap();
        second.discard().await.unwrap();
        assert_eq!(
            std::fs::read_to_string(first_path.join("game_info.txt")).unwrap(),
            "precious"
        );
    }

    #[tokio::test]
    async fn hostile_titles_stay_inside_the_root() {
        let root = TempDir::new();
        let titles = [
            "../../escape",
            "..",
            "/etc/passwd",
            "C:\\Windows\\System32",
            "a/../../b",
            "CON",
            "",
            "..\\..\\x",
        ];
        let mut folders = Vec::new();
        for title in titles {
            let f = GameFolder::reserve(root.path(), title, Some("../../id"))
                .await
                .unwrap();
            assert_eq!(
                f.path().parent(),
                Some(root.path()),
                "{title:?} -> {:?}",
                f.path()
            );
            assert!(f.path().is_dir());
            folders.push(f);
        }
        assert!(!root.path().parent().unwrap().join("escape").exists());
        assert!(!root.path().join("..").join("b").exists());
    }

    #[tokio::test]
    async fn unicode_names_are_kept() {
        let root = TempDir::new();
        let f = GameFolder::reserve(root.path(), "ゲーム タイトル", None)
            .await
            .unwrap();
        assert_eq!(f.name(), "ゲーム タイトル");
        assert!(root.path().join("ゲーム タイトル").is_dir());
    }

    #[tokio::test]
    async fn uncommitted_folders_are_removed() {
        let root = TempDir::new();
        let f = GameFolder::reserve(root.path(), "Game", None)
            .await
            .unwrap();
        std::fs::write(f.path().join("x.txt"), "x").unwrap();
        let path = f.path().to_owned();
        f.discard().await.unwrap();
        assert!(!path.exists());

        let dropped = GameFolder::reserve(root.path(), "Game", None)
            .await
            .unwrap();
        let path = dropped.path().to_owned();
        drop(dropped);
        assert!(!path.exists(), "dropping without commit cleans up");

        let kept = GameFolder::reserve(root.path(), "Game", None)
            .await
            .unwrap();
        let path = kept.commit().unwrap();
        assert!(path.is_dir());
    }

    #[tokio::test]
    async fn failed_work_removes_the_folder_and_successful_work_keeps_it() {
        let root = TempDir::new();
        let result: Result<(PathBuf, ()), _> =
            with_game_folder(root.path(), "Game", None, &Placement::New, async |folder| {
                std::fs::write(folder.path().join("partial.txt"), "half").unwrap();
                Err(ScrapeError::Io("disk full".into()))
            })
            .await;
        assert_eq!(result.unwrap_err(), ScrapeError::Io("disk full".into()));
        assert!(
            std::fs::read_dir(root.path()).unwrap().next().is_none(),
            "no leftovers"
        );

        let (path, value) =
            with_game_folder(root.path(), "Game", None, &Placement::New, async |folder| {
                std::fs::write(folder.path().join("a.txt"), "ok").unwrap();
                Ok(42)
            })
            .await
            .unwrap();
        assert_eq!(value, 42);
        assert!(path.join("a.txt").is_file());
    }

    #[tokio::test]
    async fn an_unusable_root_is_an_error() {
        let root = TempDir::new();
        let blocker = root.path().join("file");
        std::fs::write(&blocker, b"x").unwrap();
        let err = GameFolder::reserve(&blocker.join("Scrapped"), "Game", None)
            .await
            .unwrap_err();
        assert!(matches!(err, ScrapeError::Io(_)), "{err:?}");
    }

    #[tokio::test]
    async fn text_files_are_written_as_utf8_and_never_replaced() {
        let dir = TempDir::new();
        let text = "Title: ゲーム — Ünïcödé 🎮\nSecond line\n";
        let path = write_new_file(dir.path(), "game_info.txt", text)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), text.as_bytes());
        assert!(!dir.path().join("Game.txt.part").exists());

        let err = write_new_file(dir.path(), "game_info.txt", "other")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("already exists"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);

        for bad in ["../x.txt", "a/b.txt", "", ".."] {
            assert!(
                write_new_file(dir.path(), bad, "x").await.is_err(),
                "{bad:?}"
            );
        }
    }

    fn seed_game(root: &Path, name: &str, content: &str) {
        std::fs::create_dir(root.join(name)).unwrap();
        std::fs::write(root.join(name).join("game_info.txt"), content).unwrap();
    }

    fn entries(root: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn finds_existing_folders_by_id_first_then_name() {
        let root = TempDir::new();
        assert_eq!(find_existing(root.path(), "Game", Some("1")), None);
        std::fs::write(root.path().join("Game"), b"a file is not a folder").unwrap();
        assert_eq!(find_existing(root.path(), "Game", Some("1")), None);
        std::fs::create_dir(root.path().join("Game [1]")).unwrap();
        std::fs::remove_file(root.path().join("Game")).unwrap();
        std::fs::create_dir(root.path().join("Game")).unwrap();
        let (name, path) = find_existing(root.path(), "Game", Some("1")).unwrap();
        assert_eq!(
            (name.as_str(), path),
            ("Game [1]", root.path().join("Game [1]"))
        );
        assert_eq!(
            find_existing(root.path(), "Game", Some("2")).unwrap().0,
            "Game"
        );
        assert_eq!(
            find_existing(root.path(), "../Game", None),
            None,
            "titles are sanitised, never used as paths"
        );
    }

    #[tokio::test]
    async fn replacing_swaps_in_the_new_folder_and_removes_the_old_data() {
        let root = TempDir::new();
        seed_game(root.path(), "Game", "old");
        std::fs::write(root.path().join("Game/old-only.txt"), "gone after replace").unwrap();
        let (path, ()) = with_game_folder(
            root.path(),
            "Game",
            None,
            &Placement::Replace("Game".into()),
            async |f| {
                assert_eq!(f.name(), "Game");
                assert_ne!(
                    f.path(),
                    root.path().join("Game"),
                    "work happens in a staging folder"
                );
                assert_eq!(
                    std::fs::read_to_string(root.path().join("Game/game_info.txt")).unwrap(),
                    "old",
                    "old data intact meanwhile"
                );
                write_new_file(f.path(), "game_info.txt", "new")
                    .await
                    .map(|_| ())
            },
        )
        .await
        .unwrap();
        assert_eq!(path, root.path().join("Game"));
        assert_eq!(
            std::fs::read_to_string(path.join("game_info.txt")).unwrap(),
            "new"
        );
        assert_eq!(
            entries(root.path()),
            ["Game"],
            "no staging or backup folders remain"
        );
        assert!(!path.join("old-only.txt").exists());
    }

    #[tokio::test]
    async fn a_failed_replacement_keeps_the_old_data_untouched() {
        let root = TempDir::new();
        seed_game(root.path(), "Game", "old");
        let result: Result<(PathBuf, ()), _> = with_game_folder(
            root.path(),
            "Game",
            None,
            &Placement::Replace("Game".into()),
            async |f| {
                std::fs::write(f.path().join("partial.txt"), "half").unwrap();
                Err(ScrapeError::Io("boom".into()))
            },
        )
        .await;
        assert!(result.is_err());
        assert_eq!(entries(root.path()), ["Game"]);
        assert_eq!(
            std::fs::read_to_string(root.path().join("Game/game_info.txt")).unwrap(),
            "old"
        );
    }

    #[tokio::test]
    async fn a_cancelled_replacement_keeps_the_old_data_untouched() {
        let root = TempDir::new();
        seed_game(root.path(), "Game", "old");
        let placement = Placement::Replace("Game".into());
        let work = with_game_folder(root.path(), "Game", None, &placement, async |f| {
            std::fs::write(f.path().join("partial.txt"), "half").unwrap();
            std::future::pending::<Result<(), ScrapeError>>().await
        });
        let _ = tokio::time::timeout(std::time::Duration::from_millis(100), work).await;
        assert_eq!(
            entries(root.path()),
            ["Game"],
            "dropping the run removes the staging folder"
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("Game/game_info.txt")).unwrap(),
            "old"
        );
    }

    #[tokio::test]
    async fn replacing_a_folder_that_vanished_or_has_an_unsafe_name_fails() {
        let root = TempDir::new();
        assert!(
            GameFolder::reserve_replacement(root.path(), "Missing")
                .await
                .is_err()
        );
        for bad in ["..", "a/b", ""] {
            assert!(
                GameFolder::reserve_replacement(root.path(), bad)
                    .await
                    .is_err(),
                "{bad:?}"
            );
        }
    }
}
