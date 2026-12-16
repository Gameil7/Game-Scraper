//! Events sent from the scraping workflow (running on a background runtime)
//! to the UI, which consumes them asynchronously.

use std::path::PathBuf;
use std::time::Duration;

use tokio::sync::mpsc;

use crate::models::Store;

/// Progress of one scraping run, in the order it normally happens.
// Some variants are only produced by stages implemented later (downloads, saving).
#[allow(dead_code)]
/// Which template the information file is rendered from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateSource {
    /// The user's `template.txt` next to the program.
    Custom,
    /// The built-in template, because no `template.txt` was found.
    Default,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ScrapeEvent {
    ScrapeStarted {
        store: Store,
        url: String,
    },
    AccessingPage,
    ExtractingInformation,
    /// The game's information was read; carries its title for display.
    GameInfoFetched {
        title: String,
    },
    /// `total` is the number of screenshots about to be downloaded (may be 0).
    DownloadingScreenshots {
        total: usize,
    },
    /// Screenshot number `index` (1-based) of `total` is now downloading.
    ScreenshotStarted {
        index: usize,
        total: usize,
    },
    /// One more screenshot was saved; `downloaded` counts those saved so far.
    ScreenshotDownloaded {
        downloaded: usize,
        total: usize,
    },
    /// Screenshot number `index` failed; `failed` counts failures so far.
    /// The scrape continues with the next screenshot.
    ScreenshotFailed {
        index: usize,
        failed: usize,
        total: usize,
        reason: String,
    },
    /// All screenshots were attempted.
    ScreenshotsFinished {
        downloaded: usize,
        failed: usize,
        total: usize,
    },
    /// The information file is being written, using the given template.
    SavingInformation(TemplateSource),
    /// A folder for this game already exists. The run now waits for the
    /// user's choice (replace, keep both, or cancel).
    ExistingFolderFound {
        title: String,
        path: PathBuf,
    },
    ScrapeCompleted {
        title: String,
        output_dir: PathBuf,
        /// Time the scrape took, not counting waits for the user's answers.
        elapsed: Duration,
    },
    /// The run was cancelled; nothing from it was kept.
    ScrapeCancelled,
    ScrapeFailed {
        message: String,
    },
}

pub type EventReceiver = mpsc::UnboundedReceiver<ScrapeEvent>;

/// Cloneable handle the scraping code uses to report progress.
#[derive(Clone, Debug)]
pub struct EventSender(mpsc::UnboundedSender<ScrapeEvent>);

/// Creates a connected sender/receiver pair. The receiver's `recv()` future
/// works on any executor, including GPUI's, so the UI never blocks on it.
pub fn channel() -> (EventSender, EventReceiver) {
    let (tx, rx) = mpsc::unbounded_channel();
    (EventSender(tx), rx)
}

impl EventSender {
    pub fn send(&self, event: ScrapeEvent) {
        // A closed receiver means the window is gone, so nobody is left to inform.
        let _ = self.0.send(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn delivers_events_in_order() {
        let (tx, mut rx) = channel();
        tx.send(ScrapeEvent::AccessingPage);
        tx.send(ScrapeEvent::DownloadingScreenshots { total: 3 });
        tx.send(ScrapeEvent::ScreenshotDownloaded {
            downloaded: 1,
            total: 3,
        });
        drop(tx);
        assert_eq!(rx.recv().await, Some(ScrapeEvent::AccessingPage));
        assert_eq!(
            rx.recv().await,
            Some(ScrapeEvent::DownloadingScreenshots { total: 3 })
        );
        assert_eq!(
            rx.recv().await,
            Some(ScrapeEvent::ScreenshotDownloaded {
                downloaded: 1,
                total: 3
            })
        );
        assert_eq!(
            rx.recv().await,
            None,
            "channel closes when all senders drop"
        );
    }

    #[test]
    fn sending_after_receiver_dropped_does_not_panic() {
        let (tx, rx) = channel();
        drop(rx);
        tx.send(ScrapeEvent::AccessingPage);
    }
}
