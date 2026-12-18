use std::path::PathBuf;
use std::time::Duration;

use super::activity::{Step, StepState};
use crate::events::{ScrapeEvent, TemplateSource};

/// Overall phase of the current scraping session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

/// A folder for the game being scraped already exists; the run is waiting for
/// the user to decide what to do about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExistingFolder {
    pub title: String,
    pub path: PathBuf,
}

/// Progress of the screenshot download step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ScreenshotProgress {
    total: usize,
    downloaded: usize,
    failed: usize,
    /// 1-based number of the screenshot being downloaded right now.
    current: Option<usize>,
}

/// `850 ms`, `3.2 s`, `1 min 05 s`: short, readable run times.
pub fn format_elapsed(elapsed: Duration) -> String {
    let secs = elapsed.as_secs_f64();
    if secs < 1.0 {
        format!("{} ms", elapsed.as_millis())
    } else if secs < 60.0 {
        format!("{secs:.1} s")
    } else {
        let total = elapsed.as_secs();
        format!("{} min {:02} s", total / 60, total % 60)
    }
}

/// UI-independent state of the current (or last) scraping run.
///
/// The UI only reads this and feeds it [`ScrapeEvent`]s from the scraper, so
/// progress is always driven by what actually happened.
#[derive(Clone, Debug)]
pub struct ScrapeSession {
    phase: Phase,
    steps: [StepState; Step::ALL.len()],
    screenshots: Option<ScreenshotProgress>,
    dev_media: Option<ScreenshotProgress>,
    output_dir: Option<PathBuf>,
    error: Option<String>,
    existing: Option<ExistingFolder>,
    cancelling: bool,
    game_title: Option<String>,
    template: Option<TemplateSource>,
    elapsed: Option<Duration>,
}

impl Default for ScrapeSession {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            steps: [StepState::Pending; Step::ALL.len()],
            screenshots: None,
            dev_media: None,
            output_dir: None,
            error: None,
            existing: None,
            cancelling: false,
            game_title: None,
            template: None,
            elapsed: None,
        }
    }
}

impl ScrapeSession {
    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn is_running(&self) -> bool {
        self.phase == Phase::Running
    }

    pub fn step_state(&self, step: Step) -> StepState {
        self.steps[step.index()]
    }

    /// Extra progress text for a step, such as "3/8" for screenshots, with
    /// the failure count and the image in progress when there are any.
    pub fn step_detail(&self, step: Step) -> Option<String> {
        if step == Step::Completed {
            return self.elapsed.map(|e| format!("Took {}", format_elapsed(e)));
        }
        if step == Step::SavingInfo {
            return self.template.map(|source| match source {
                TemplateSource::Custom => "Using template.txt".to_owned(),
                TemplateSource::Default => {
                    "Using default template (template.txt not found)".to_owned()
                }
            });
        }
        let p = self.progress_of(step)?;
        let mut text = format!("{}/{}", p.downloaded, p.total);
        if p.failed > 0 {
            text.push_str(&format!(" ({} failed)", p.failed));
        }
        if let Some(current) = p.current {
            let unit = if step == Step::DownloadingDevImages {
                "file"
            } else {
                "image"
            };
            text.push_str(&format!(" · {unit} {current}"));
        }
        Some(text)
    }

    fn progress_of(&self, step: Step) -> Option<ScreenshotProgress> {
        match step {
            Step::DownloadingScreenshots => self.screenshots,
            Step::DownloadingDevImages => self.dev_media,
            _ => None,
        }
    }

    /// Share of a download step that is done (0.0 to 1.0), counting failed files as handled.
    pub fn step_progress(&self, step: Step) -> Option<f32> {
        let p = self.progress_of(step)?;
        (p.total > 0).then(|| ((p.downloaded + p.failed) as f32 / p.total as f32).min(1.0))
    }

    pub fn output_dir(&self) -> Option<&PathBuf> {
        self.output_dir.as_ref()
    }

    /// The game's title, once its information has been fetched.
    pub fn game_title(&self) -> Option<&str> {
        self.game_title.as_deref()
    }

    /// Set while the run waits for the user to decide about an existing folder.
    pub fn existing_folder(&self) -> Option<&ExistingFolder> {
        self.existing.as_ref()
    }

    /// The user answered the existing-folder question; the run continues.
    pub fn answer_existing(&mut self) {
        self.existing = None;
    }

    /// Records that cancelling was requested. The run only counts as cancelled
    /// once the scraper confirms it, because it may have finished just before.
    pub fn request_cancel(&mut self) {
        if self.is_running() {
            self.cancelling = true;
        }
    }

    pub fn is_cancelling(&self) -> bool {
        self.cancelling && self.is_running()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Starts a new run. Returns `false` (and changes nothing) if one is
    /// already running, so two scrapes can never overlap.
    pub fn begin(&mut self) -> bool {
        if self.is_running() {
            return false;
        }
        *self = Self::default();
        self.phase = Phase::Running;
        self.set(Step::Waiting, StepState::Running);
        true
    }

    /// Records a failure that happened before any run started
    /// (for example an invalid URL).
    pub fn fail_early(&mut self, message: impl Into<String>) {
        *self = Self::default();
        self.phase = Phase::Failed;
        self.error = Some(message.into());
    }

    /// Applies an event from the scraper. Events that arrive while no run is
    /// active are stale and ignored.
    pub fn apply(&mut self, event: &ScrapeEvent) {
        if !self.is_running() {
            return;
        }
        match event {
            ScrapeEvent::ScrapeStarted { .. } => self.finish_running(StepState::Completed),
            ScrapeEvent::AccessingPage => self.enter(Step::AccessingPage),
            ScrapeEvent::ExtractingInformation => self.enter(Step::ExtractingInfo),
            ScrapeEvent::GameInfoFetched { title } => self.game_title = Some(title.clone()),
            ScrapeEvent::DownloadingScreenshots { total } => {
                if *total == 0 {
                    self.finish_running(StepState::Completed);
                    self.set(Step::DownloadingScreenshots, StepState::Skipped);
                } else {
                    self.enter(Step::DownloadingScreenshots);
                    self.screenshots = Some(ScreenshotProgress {
                        total: *total,
                        ..Default::default()
                    });
                }
            }
            ScrapeEvent::ScreenshotStarted { index, total } => {
                let progress = self.progress(*total);
                progress.current = Some(*index);
            }
            ScrapeEvent::ScreenshotDownloaded { downloaded, total } => {
                let progress = self.progress(*total);
                progress.downloaded = *downloaded;
                progress.current = None;
            }
            ScrapeEvent::ScreenshotFailed { failed, total, .. } => {
                let progress = self.progress(*total);
                progress.failed = *failed;
                progress.current = None;
            }
            ScrapeEvent::ScreenshotsFinished {
                downloaded,
                failed,
                total,
            } => {
                self.screenshots = Some(ScreenshotProgress {
                    total: *total,
                    downloaded: *downloaded,
                    failed: *failed,
                    current: None,
                });
            }
            ScrapeEvent::DownloadingDevMedia { total } => {
                self.enter(Step::DownloadingDevImages);
                self.dev_media = Some(ScreenshotProgress {
                    total: *total,
                    ..Default::default()
                });
            }
            ScrapeEvent::DevMediaStarted { index, total } => {
                let p = self.dev_progress(*total);
                p.current = Some(*index);
            }
            ScrapeEvent::DevMediaDownloaded { downloaded, total } => {
                let p = self.dev_progress(*total);
                p.downloaded = *downloaded;
                p.current = None;
            }
            ScrapeEvent::DevMediaFailed { failed, total } => {
                let p = self.dev_progress(*total);
                p.failed = *failed;
                p.current = None;
            }
            ScrapeEvent::SavingInformation(source) => {
                self.template = Some(*source);
                self.enter(Step::SavingInfo)
            }
            ScrapeEvent::ScrapeCompleted {
                output_dir,
                elapsed,
                ..
            } => {
                self.elapsed = Some(*elapsed);
                self.finish_running(StepState::Completed);
                self.set(Step::Completed, StepState::Completed);
                self.phase = Phase::Succeeded;
                self.output_dir = Some(output_dir.clone());
            }
            ScrapeEvent::ExistingFolderFound { title, path } => {
                // Extraction is done; what follows depends on the user's answer.
                self.finish_running(StepState::Completed);
                self.existing = Some(ExistingFolder {
                    title: title.clone(),
                    path: path.clone(),
                });
            }
            ScrapeEvent::ScrapeCancelled => {
                self.finish_running(StepState::Cancelled);
                self.existing = None;
                self.phase = Phase::Cancelled;
            }
            ScrapeEvent::ScrapeFailed { message } => self.fail(message.clone()),
        }
    }

    /// Fails the run, marking whichever step was in progress as failed.
    pub fn fail(&mut self, message: String) {
        if !self.is_running() {
            return;
        }
        self.finish_running(StepState::Failed);
        self.existing = None;
        self.phase = Phase::Failed;
        self.error = Some(message);
    }

    /// Completes whatever step is running, then starts `step`.
    fn enter(&mut self, step: Step) {
        self.finish_running(StepState::Completed);
        self.set(step, StepState::Running);
    }

    fn finish_running(&mut self, outcome: StepState) {
        for state in &mut self.steps {
            if *state == StepState::Running {
                *state = outcome;
            }
        }
    }

    fn progress(&mut self, total: usize) -> &mut ScreenshotProgress {
        self.screenshots.get_or_insert(ScreenshotProgress {
            total,
            ..Default::default()
        })
    }

    fn dev_progress(&mut self, total: usize) -> &mut ScreenshotProgress {
        self.dev_media.get_or_insert(ScreenshotProgress {
            total,
            ..Default::default()
        })
    }

    fn set(&mut self, step: Step, state: StepState) {
        self.steps[step.index()] = state;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Store;

    fn started() -> ScrapeEvent {
        ScrapeEvent::ScrapeStarted {
            store: Store::Steam,
            url: "https://x".into(),
        }
    }

    #[test]
    fn dev_media_step_tracks_progress() {
        let mut s = running();
        s.apply(&ScrapeEvent::DownloadingDevMedia { total: 4 });
        assert_eq!(s.step_state(Step::DownloadingDevImages), StepState::Running);
        assert_eq!(s.step_progress(Step::DownloadingDevImages), Some(0.0));
        s.apply(&ScrapeEvent::DevMediaStarted { index: 1, total: 4 });
        assert_eq!(
            s.step_detail(Step::DownloadingDevImages).as_deref(),
            Some("0/4 · file 1")
        );
        s.apply(&ScrapeEvent::DevMediaDownloaded {
            downloaded: 1,
            total: 4,
        });
        s.apply(&ScrapeEvent::DevMediaFailed {
            failed: 1,
            total: 4,
        });
        assert_eq!(s.step_progress(Step::DownloadingDevImages), Some(0.5));
        assert_eq!(
            s.step_detail(Step::DownloadingDevImages).as_deref(),
            Some("1/4 (1 failed)")
        );
        s.apply(&ScrapeEvent::SavingInformation(TemplateSource::Default));
        assert_eq!(
            s.step_state(Step::DownloadingDevImages),
            StepState::Completed
        );
    }

    fn running() -> ScrapeSession {
        let mut s = ScrapeSession::default();
        assert!(s.begin());
        s
    }

    #[test]
    fn events_outside_a_run_are_ignored() {
        let mut s = ScrapeSession::default();
        s.apply(&ScrapeEvent::AccessingPage);
        assert_eq!(s.step_state(Step::AccessingPage), StepState::Pending);
    }

    #[test]
    fn full_run_moves_through_every_step() {
        let mut s = running();
        s.apply(&started());
        assert_eq!(s.step_state(Step::Waiting), StepState::Completed);
        s.apply(&ScrapeEvent::AccessingPage);
        assert_eq!(s.step_state(Step::AccessingPage), StepState::Running);
        s.apply(&ScrapeEvent::ExtractingInformation);
        assert_eq!(s.step_state(Step::AccessingPage), StepState::Completed);
        s.apply(&ScrapeEvent::DownloadingScreenshots { total: 3 });
        assert_eq!(s.step_state(Step::ExtractingInfo), StepState::Completed);
        assert_eq!(
            s.step_detail(Step::DownloadingScreenshots).as_deref(),
            Some("0/3")
        );
        s.apply(&ScrapeEvent::ScreenshotStarted { index: 1, total: 3 });
        assert_eq!(
            s.step_detail(Step::DownloadingScreenshots).as_deref(),
            Some("0/3 · image 1")
        );
        s.apply(&ScrapeEvent::ScreenshotDownloaded {
            downloaded: 1,
            total: 3,
        });
        s.apply(&ScrapeEvent::ScreenshotStarted { index: 2, total: 3 });
        s.apply(&ScrapeEvent::ScreenshotFailed {
            index: 2,
            failed: 1,
            total: 3,
            reason: "404".into(),
        });
        assert_eq!(
            s.step_detail(Step::DownloadingScreenshots).as_deref(),
            Some("1/3 (1 failed)")
        );
        s.apply(&ScrapeEvent::ScreenshotStarted { index: 3, total: 3 });
        s.apply(&ScrapeEvent::ScreenshotDownloaded {
            downloaded: 2,
            total: 3,
        });
        s.apply(&ScrapeEvent::ScreenshotsFinished {
            downloaded: 2,
            failed: 1,
            total: 3,
        });
        assert_eq!(
            s.step_detail(Step::DownloadingScreenshots).as_deref(),
            Some("2/3 (1 failed)")
        );
        s.apply(&ScrapeEvent::SavingInformation(TemplateSource::Default));
        assert_eq!(
            s.step_state(Step::DownloadingScreenshots),
            StepState::Completed
        );
        s.apply(&ScrapeEvent::ScrapeCompleted {
            title: "T".into(),
            output_dir: "/tmp/out".into(),
            elapsed: Duration::from_millis(83_400),
        });
        assert_eq!(s.phase(), Phase::Succeeded);
        assert!(
            Step::ALL
                .iter()
                .filter(|st| **st != Step::DownloadingDevImages)
                .all(|st| s.step_state(*st) == StepState::Completed)
        );
        assert_eq!(
            s.step_state(Step::DownloadingDevImages),
            StepState::Pending,
            "games without developer media never show that step"
        );
        assert_eq!(s.output_dir(), Some(&PathBuf::from("/tmp/out")));
        assert!(s.begin(), "a finished run can be restarted");
        assert!(s.output_dir().is_none());
    }

    #[test]
    fn zero_screenshots_skips_that_step() {
        let mut s = running();
        s.apply(&started());
        s.apply(&ScrapeEvent::AccessingPage);
        s.apply(&ScrapeEvent::ExtractingInformation);
        s.apply(&ScrapeEvent::DownloadingScreenshots { total: 0 });
        assert_eq!(s.step_state(Step::ExtractingInfo), StepState::Completed);
        assert_eq!(
            s.step_state(Step::DownloadingScreenshots),
            StepState::Skipped
        );
        s.apply(&ScrapeEvent::SavingInformation(TemplateSource::Default));
        assert_eq!(
            s.step_state(Step::DownloadingScreenshots),
            StepState::Skipped
        );
        assert_eq!(s.step_state(Step::SavingInfo), StepState::Running);
    }

    #[test]
    fn failure_marks_the_running_step_and_keeps_the_message() {
        let mut s = running();
        s.apply(&started());
        s.apply(&ScrapeEvent::AccessingPage);
        s.apply(&ScrapeEvent::ScrapeFailed {
            message: "offline".into(),
        });
        assert_eq!(s.phase(), Phase::Failed);
        assert_eq!(s.step_state(Step::Waiting), StepState::Completed);
        assert_eq!(s.step_state(Step::AccessingPage), StepState::Failed);
        assert_eq!(s.step_state(Step::ExtractingInfo), StepState::Pending);
        assert_eq!(s.error(), Some("offline"));
        assert!(s.output_dir().is_none());
    }

    #[test]
    fn early_failure_leaves_steps_pending() {
        let mut s = ScrapeSession::default();
        s.fail_early("nope");
        assert_eq!(s.phase(), Phase::Failed);
        assert_eq!(s.step_state(Step::Waiting), StepState::Pending);
        assert!(s.begin());
    }

    #[test]
    fn existing_folder_pauses_then_continues() {
        let mut s = running();
        s.apply(&started());
        s.apply(&ScrapeEvent::AccessingPage);
        s.apply(&ScrapeEvent::ExtractingInformation);
        s.apply(&ScrapeEvent::ExistingFolderFound {
            title: "G".into(),
            path: "/x/G".into(),
        });
        assert!(s.is_running());
        assert_eq!(s.step_state(Step::ExtractingInfo), StepState::Completed);
        assert_eq!(s.existing_folder().unwrap().path, PathBuf::from("/x/G"));
        s.answer_existing();
        assert!(s.existing_folder().is_none());
        s.apply(&ScrapeEvent::DownloadingScreenshots { total: 0 });
        assert_eq!(
            s.step_state(Step::DownloadingScreenshots),
            StepState::Skipped
        );
    }

    #[test]
    fn cancelling_marks_progress_cancelled_and_never_succeeds() {
        let mut s = running();
        s.apply(&started());
        s.apply(&ScrapeEvent::AccessingPage);
        s.request_cancel();
        assert!(
            s.is_cancelling() && s.is_running(),
            "still running until the scraper confirms"
        );
        s.apply(&ScrapeEvent::ScrapeCancelled);
        assert_eq!(s.phase(), Phase::Cancelled);
        assert_eq!(s.step_state(Step::AccessingPage), StepState::Cancelled);
        assert_eq!(s.step_state(Step::Completed), StepState::Pending);
        assert!(s.output_dir().is_none() && !s.is_cancelling());
        s.apply(&ScrapeEvent::ScrapeCompleted {
            title: "x".into(),
            output_dir: "/x".into(),
            elapsed: Duration::ZERO,
        });
        assert_eq!(s.phase(), Phase::Cancelled);
        assert!(s.begin(), "a new scrape can start afterwards");
        assert!(!s.is_cancelling());
    }

    #[test]
    fn a_run_that_finishes_before_cancel_lands_is_reported_as_completed() {
        let mut s = running();
        s.request_cancel();
        s.apply(&ScrapeEvent::ScrapeCompleted {
            title: "x".into(),
            output_dir: "/x".into(),
            elapsed: Duration::ZERO,
        });
        assert_eq!(s.phase(), Phase::Succeeded);
    }

    #[test]
    fn the_game_title_appears_when_fetched_and_is_cleared_for_a_new_run() {
        let mut s = running();
        s.apply(&started());
        assert_eq!(s.game_title(), None);
        s.apply(&ScrapeEvent::GameInfoFetched {
            title: "Portal 2".into(),
        });
        assert_eq!(s.game_title(), Some("Portal 2"));
        s.fail("x".into());
        assert_eq!(
            s.game_title(),
            Some("Portal 2"),
            "kept for the error display"
        );
        assert!(s.begin());
        assert_eq!(s.game_title(), None);
    }

    #[test]
    fn the_completed_step_shows_how_long_the_scrape_took() {
        assert_eq!(format_elapsed(Duration::from_millis(850)), "850 ms");
        assert_eq!(format_elapsed(Duration::from_millis(3_240)), "3.2 s");
        assert_eq!(format_elapsed(Duration::from_secs(65)), "1 min 05 s");

        let mut s = running();
        assert_eq!(s.step_detail(Step::Completed), None);
        s.apply(&ScrapeEvent::ScrapeCompleted {
            title: "T".into(),
            output_dir: "/tmp/out".into(),
            elapsed: Duration::from_millis(83_400),
        });
        assert_eq!(
            s.step_detail(Step::Completed).as_deref(),
            Some("Took 1 min 23 s")
        );
        assert!(s.begin());
        assert_eq!(
            s.step_detail(Step::Completed),
            None,
            "cleared for a new run"
        );
    }
}
