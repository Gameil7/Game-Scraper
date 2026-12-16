//! Opening a folder in the system file manager.

use std::path::Path;
use std::process::Command;

/// The program and arguments that open `path` on this platform.
fn command_for(path: &Path) -> Command {
    #[cfg(windows)]
    let mut command = Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    let mut command = Command::new("open");
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut command = Command::new("xdg-open");
    command.arg(path);
    command
}

/// Opens `path` (a folder) in Explorer on Windows or the default file manager
/// on Linux. Returns an error if the folder is missing or the opener cannot
/// be started. The opener runs in the background; this never blocks.
pub fn open_folder(path: &Path) -> Result<(), String> {
    if !path.is_dir() {
        return Err(format!("The folder {} no longer exists.", path.display()));
    }
    let mut child = command_for(path)
        .spawn()
        .map_err(|e| format!("Could not open {}: {e}", path.display()))?;
    // Reap the process so it does not linger as a zombie. Explorer reports
    // exit code 1 even on success, so the status is deliberately ignored.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Opens a web page in the default browser.
pub fn open_url(url: &str) -> Result<(), String> {
    let mut child = command_for(Path::new(url))
        .spawn()
        .map_err(|e| format!("Could not open {url}: {e}"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    #[test]
    fn missing_folders_are_reported_without_starting_anything() {
        let dir = TempDir::new();
        let err = open_folder(&dir.path().join("nope")).unwrap_err();
        assert!(err.contains("no longer exists"), "{err}");
        let file = dir.path().join("f");
        std::fs::write(&file, "x").unwrap();
        assert!(open_folder(&file).is_err(), "files are not folders");
    }

    #[test]
    fn the_command_receives_the_exact_path() {
        let path = Path::new("/some/exact/Game Name [1]");
        let command = command_for(path);
        assert_eq!(command.get_args().collect::<Vec<_>>(), [path.as_os_str()]);
        #[cfg(not(any(windows, target_os = "macos")))]
        assert_eq!(command.get_program(), "xdg-open");
        #[cfg(windows)]
        assert_eq!(command.get_program(), "explorer.exe");
    }
}
