//! The shared scraping workflow, identical for every store.

use std::path::PathBuf;
use std::time::SystemTime;

use super::StoreScraper;
use super::common::GameRef;
use super::control::{ExistingChoice, RunControl};
use super::error::ScrapeError;
use super::http::{HttpClient, ImageLimits};
use crate::downloader;
use crate::events::{EventSender, ScrapeEvent, TemplateSource};
use crate::models::GameInfo;
use crate::output::{self, OutputConfig, Placement};

/// Runs validation, page access and extraction, reporting progress as it goes.
async fn fetch_and_extract<S: StoreScraper>(
    scraper: &S,
    http: &HttpClient,
    game: &GameRef,
    events: &EventSender,
) -> Result<GameInfo, ScrapeError> {
    events.send(ScrapeEvent::ScrapeStarted {
        store: scraper.store(),
        url: game.url.to_string(),
    });

    events.send(ScrapeEvent::AccessingPage);
    let page = scraper.fetch_page(http, game).await?;

    events.send(ScrapeEvent::ExtractingInformation);
    scraper.extract(&page, game)
}

/// Downloads the screenshots into the reserved folder and writes the text
/// file. Any error is returned so the caller can remove the folder.
async fn fill_folder(
    http: &HttpClient,
    info: &GameInfo,
    template: &str,
    source: TemplateSource,
    folder: &output::GameFolder,
    limits: &ImageLimits,
    events: &EventSender,
) -> Result<(), ScrapeError> {
    // Individual screenshot failures are reported as events and do not stop the run.
    let mut outcome = downloader::download_screenshots(
        http,
        &info.screenshot_urls,
        folder.path(),
        limits,
        events,
    )
    .await?;
    downloader::download_cover(
        http,
        info.cover_url.as_ref(),
        folder.path(),
        limits,
        &mut outcome,
    )
    .await;
    downloader::download_dev_media(
        http,
        &info.about_media,
        folder.path(),
        limits,
        &mut outcome,
        events,
    )
    .await;
    events.send(ScrapeEvent::SavingInformation(source));
    let text = output::render_info(template, info, &outcome, SystemTime::now());
    output::write_info_file(folder, &text).await?;
    Ok(())
}

/// Decides where the game's files go, asking the user when a folder for this
/// game already exists. Returns `Cancelled` if the user gives up or goes away.
async fn choose_placement(
    output: &OutputConfig,
    info: &GameInfo,
    events: &EventSender,
    control: &mut RunControl,
) -> Result<Placement, ScrapeError> {
    let (folder_title, folder_id) = output::folder_naming(info);
    let Some((name, path)) = output::find_existing(&output.root, folder_title, folder_id) else {
        return Ok(Placement::New);
    };
    events.send(ScrapeEvent::ExistingFolderFound {
        title: info.title.clone(),
        path,
    });
    match control.next_choice().await {
        Some(ExistingChoice::Replace) => Ok(Placement::Replace(name)),
        Some(ExistingChoice::KeepBoth) => Ok(Placement::New),
        None => Err(ScrapeError::Cancelled),
    }
}

async fn scrape<S: StoreScraper>(
    scraper: &S,
    http: &HttpClient,
    game: &GameRef,
    output: &OutputConfig,
    limits: &ImageLimits,
    events: &EventSender,
    control: &mut RunControl,
) -> Result<(String, PathBuf), ScrapeError> {
    let info = fetch_and_extract(scraper, http, game, events).await?;
    events.send(ScrapeEvent::GameInfoFetched {
        title: info.title.clone(),
    });
    // Load the template first: a broken template must not leave a folder behind.
    let (template, source) = output::load_template(&output.template_path).await?;
    let placement = choose_placement(output, &info, events, control).await?;
    let (folder_title, folder_id) = output::folder_naming(&info);
    let (dir, ()) = output::with_game_folder(
        &output.root,
        folder_title,
        folder_id,
        &placement,
        async |folder| fill_folder(http, &info, &template, source, folder, limits, events).await,
    )
    .await?;
    Ok((info.title, dir))
}

/// Runs a whole scrape and always ends with a terminal event
/// ([`ScrapeEvent::ScrapeCompleted`], [`ScrapeEvent::ScrapeFailed`] or
/// [`ScrapeEvent::ScrapeCancelled`]).
///
/// The game folder is created inside `output.root` only after extraction
/// succeeded, and is removed again if anything after that fails or the run is
/// cancelled (cancelling drops the in-flight work, which closes its requests
/// and removes the unfinished folder).
pub async fn run<S: StoreScraper>(
    scraper: &S,
    http: &HttpClient,
    game: GameRef,
    output: &OutputConfig,
    limits: &ImageLimits,
    events: &EventSender,
    mut control: RunControl,
) {
    let started = std::time::Instant::now();
    let cancel = control.cancel.clone();
    let result = tokio::select! {
        biased;
        () = cancel.cancelled() => Err(ScrapeError::Cancelled),
        result = scrape(scraper, http, &game, output, limits, events, &mut control) => result,
    };
    match result {
        Ok((title, output_dir)) => events.send(ScrapeEvent::ScrapeCompleted {
            title,
            output_dir,
            elapsed: started.elapsed().saturating_sub(control.waited()),
        }),
        Err(ScrapeError::Cancelled) => events.send(ScrapeEvent::ScrapeCancelled),
        Err(error) => events.send(ScrapeEvent::ScrapeFailed {
            message: error.to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use reqwest::Url;

    use super::super::control::control_pair;
    use super::*;
    use crate::events::channel;
    use crate::models::Store;
    use crate::scraper::common::UrlError;
    use crate::scraper::http::FetchedPage;
    use crate::test_util::{TempDir, TestServer};

    /// A scraper that never touches the network for the game page itself.
    struct FakeScraper {
        screenshots: Vec<Url>,
        fetch_fails: bool,
    }

    impl StoreScraper for FakeScraper {
        fn store(&self) -> Store {
            Store::Itch
        }

        fn parse_url(&self, url: &Url) -> Result<GameRef, UrlError> {
            Ok(GameRef {
                store: Store::Itch,
                url: url.clone(),
                id: None,
            })
        }

        async fn fetch_page(
            &self,
            _http: &HttpClient,
            game: &GameRef,
        ) -> Result<FetchedPage, ScrapeError> {
            if self.fetch_fails {
                return Err(ScrapeError::HttpStatus {
                    status: 404,
                    url: game.url.to_string(),
                });
            }
            Ok(FetchedPage {
                final_url: game.url.clone(),
                body: String::new(),
                related: Vec::new(),
            })
        }

        fn extract(&self, _page: &FetchedPage, game: &GameRef) -> Result<GameInfo, ScrapeError> {
            let mut info = GameInfo::new("Fake: Game?", Store::Itch, game.url.clone());
            for url in &self.screenshots {
                info.add_screenshot(url.clone());
            }
            Ok(info)
        }
    }

    fn game() -> GameRef {
        GameRef {
            store: Store::Itch,
            url: Url::parse("https://dev.itch.io/game").unwrap(),
            id: None,
        }
    }

    fn fast_limits() -> ImageLimits {
        ImageLimits {
            min_interval: Duration::ZERO,
            ..ImageLimits::default()
        }
    }

    fn config(root: &TempDir) -> OutputConfig {
        OutputConfig::for_executable(&root.path().join("scrapped")).unwrap()
    }

    async fn collect(scraper: FakeScraper, output: &OutputConfig) -> Vec<ScrapeEvent> {
        let (_control, run_control) = control_pair();
        collect_with(scraper, output, run_control).await
    }

    async fn collect_with(
        scraper: FakeScraper,
        output: &OutputConfig,
        control: RunControl,
    ) -> Vec<ScrapeEvent> {
        let http = HttpClient::with_min_interval(Duration::ZERO).unwrap();
        let (tx, mut rx) = channel();
        run(
            &scraper,
            &http,
            game(),
            output,
            &fast_limits(),
            &tx,
            control,
        )
        .await;
        drop(tx);
        let mut events = Vec::new();
        while let Some(e) = rx.recv().await {
            events.push(e);
        }
        events
    }

    fn fake(screenshots: Vec<Url>) -> FakeScraper {
        FakeScraper {
            screenshots,
            fetch_fails: false,
        }
    }

    #[tokio::test]
    async fn without_screenshots_the_run_completes_with_a_text_file() {
        let root = TempDir::new();
        let output = config(&root);
        let events = collect(fake(vec![]), &output).await;
        assert!(matches!(
            events[0],
            ScrapeEvent::ScrapeStarted {
                store: Store::Itch,
                ..
            }
        ));
        assert_eq!(events[1], ScrapeEvent::AccessingPage);
        assert_eq!(events[2], ScrapeEvent::ExtractingInformation);
        assert_eq!(
            events[3],
            ScrapeEvent::GameInfoFetched {
                title: "Fake: Game?".into()
            }
        );
        assert_eq!(events[4], ScrapeEvent::DownloadingScreenshots { total: 0 });
        assert_eq!(
            events[5],
            ScrapeEvent::SavingInformation(TemplateSource::Default)
        );
        let dir = output.root.join("Fake_ Game_");
        assert!(matches!(
            &events[6],
            ScrapeEvent::ScrapeCompleted { title, output_dir, .. }
                if title == "Fake: Game?" && *output_dir == dir
        ));
        assert_eq!(events.len(), 7, "{events:?}");

        let text = std::fs::read_to_string(dir.join("game_info.txt")).unwrap();
        assert!(text.contains("Title: Fake: Game?"), "{text}");
        assert!(text.contains("Developer: N/A"));
        assert!(text.contains("Screenshots downloaded: N/A"));
        assert!(text.contains("Scrape status: Completed"));
        assert!(
            !dir.join("Screenshots").exists(),
            "no screenshots, no folder"
        );
    }

    #[tokio::test]
    async fn screenshots_and_text_file_end_up_in_the_game_folder() {
        let server = TestServer::start().await;
        let root = TempDir::new();
        let output = config(&root);
        let scraper = fake(vec![
            server.url("/a.png"),
            server.url("/missing"),
            server.url("/b.jpg"),
        ]);
        let events = collect(scraper, &output).await;

        let dir = output.root.join("Fake_ Game_");
        assert!(dir.join("Screenshots/01.png").is_file());
        assert!(dir.join("Screenshots/02.jpg").is_file());
        assert!(events.contains(&ScrapeEvent::ScreenshotsFinished {
            downloaded: 2,
            failed: 1,
            total: 3
        }));
        assert!(
            matches!(
                events.last().unwrap(),
                ScrapeEvent::ScrapeCompleted { title, output_dir, .. }
                    if title == "Fake: Game?" && *output_dir == dir
            ),
            "a failed screenshot must not fail the scrape"
        );

        let text = std::fs::read_to_string(dir.join("game_info.txt")).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(text.contains("01.png - 02.jpg"), "{text}");
        assert!(text.contains("Screenshots downloaded: 2/3"), "{text}");
        assert!(text.contains("Completed with warnings: 1 of 3"), "{text}");
        assert!(
            lines.windows(2).any(|pair| {
                pair == [
                    "========================================",
                    "GAME INFORMATION",
                ]
            }),
            "{text}"
        );
        assert!(!dir.join("Fake_ Game_.txt.part").exists());
    }

    #[tokio::test]
    async fn a_custom_template_next_to_the_program_is_used() {
        let root = TempDir::new();
        let output = config(&root);
        std::fs::write(&output.template_path, "# {TITLE} ({store})\n{unknown}\n").unwrap();
        collect(fake(vec![]), &output).await;
        let text = std::fs::read_to_string(output.root.join("Fake_ Game_/game_info.txt")).unwrap();
        assert_eq!(text, "# Fake: Game? (itch.io)\n{unknown}\n");
    }

    #[tokio::test]
    async fn a_broken_template_fails_the_run_and_leaves_nothing_behind() {
        let root = TempDir::new();
        let output = config(&root);
        std::fs::write(&output.template_path, [0xFF, 0xFE, 0x00]).unwrap();
        let events = collect(fake(vec![]), &output).await;
        assert!(
            matches!(events.last().unwrap(), ScrapeEvent::ScrapeFailed { message } if message.contains("UTF-8"))
        );
        assert!(!output.root.exists(), "no output folder is created");
    }

    #[tokio::test]
    async fn a_failure_while_saving_removes_the_incomplete_folder() {
        let server = TestServer::start().await;
        let root = TempDir::new();
        let output = config(&root);
        // The info file is game_info.txt; occupy it with a directory so the write fails
        // after the screenshots were already downloaded.
        let http = HttpClient::with_min_interval(Duration::ZERO).unwrap();
        let info = GameInfo::new("Fake: Game?", Store::Itch, game().url);
        let result = output::with_game_folder(
            &output.root,
            &info.title,
            None,
            &Placement::New,
            async |folder| {
                std::fs::create_dir(folder.path().join("game_info.txt")).unwrap();
                let (tx, _rx) = channel();
                let urls = [server.url("/a.png")];
                downloader::download_screenshots(&http, &urls, folder.path(), &fast_limits(), &tx)
                    .await?;
                output::write_info_file(folder, "x").await.map(|_| ())
            },
        )
        .await;
        assert!(result.is_err());
        assert!(
            std::fs::read_dir(&output.root).unwrap().next().is_none(),
            "folder was removed"
        );
    }

    #[tokio::test]
    async fn an_unusable_output_location_fails_cleanly() {
        let root = TempDir::new();
        std::fs::write(
            root.path().join("Scrapped"),
            b"a file where the folder should be",
        )
        .unwrap();
        let output = config(&root);
        let events = collect(fake(vec![]), &output).await;
        assert!(
            matches!(events.last().unwrap(), ScrapeEvent::ScrapeFailed { message } if message.contains("output folder"))
        );
        assert_eq!(
            std::fs::read(&output.root).unwrap(),
            b"a file where the folder should be"
        );
    }

    #[tokio::test]
    async fn fetch_failure_stops_before_extraction() {
        let root = TempDir::new();
        let output = config(&root);
        let events = collect(
            FakeScraper {
                screenshots: vec![],
                fetch_fails: true,
            },
            &output,
        )
        .await;
        assert_eq!(events.len(), 3, "{events:?}");
        assert_eq!(events[1], ScrapeEvent::AccessingPage);
        assert!(
            matches!(&events[2], ScrapeEvent::ScrapeFailed { message } if message.contains("404"))
        );
        assert!(!output.root.exists(), "nothing is written");
    }

    use super::super::control::ScrapeControl;

    /// Runs the pipeline in the background so the test can interact with it.
    fn spawn_run(
        scraper: FakeScraper,
        output: OutputConfig,
    ) -> (
        ScrapeControl,
        crate::events::EventReceiver,
        tokio::task::JoinHandle<()>,
    ) {
        let (control, run_control) = control_pair();
        let (tx, rx) = channel();
        let task = tokio::spawn(async move {
            let http = HttpClient::with_min_interval(Duration::ZERO).unwrap();
            run(
                &scraper,
                &http,
                game(),
                &output,
                &fast_limits(),
                &tx,
                run_control,
            )
            .await;
        });
        (control, rx, task)
    }

    async fn next_until(
        rx: &mut crate::events::EventReceiver,
        wanted: impl Fn(&ScrapeEvent) -> bool,
    ) -> ScrapeEvent {
        loop {
            let event = tokio::time::timeout(Duration::from_secs(10), rx.recv())
                .await
                .expect("timed out waiting for an event")
                .expect("channel closed before the wanted event");
            if wanted(&event) {
                return event;
            }
        }
    }

    fn seed_existing(output: &OutputConfig) -> PathBuf {
        let dir = output.root.join("Fake_ Game_");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("game_info.txt"), "OLD DATA").unwrap();
        std::fs::write(dir.join("old-only.txt"), "old").unwrap();
        dir
    }

    #[tokio::test]
    async fn an_existing_folder_pauses_the_run_until_the_user_chooses_replace() {
        let root = TempDir::new();
        let output = config(&root);
        let dir = seed_existing(&output);
        let (control, mut rx, task) = spawn_run(fake(vec![]), output.clone());

        let found = next_until(&mut rx, |e| {
            matches!(e, ScrapeEvent::ExistingFolderFound { .. })
        })
        .await;
        assert_eq!(
            found,
            ScrapeEvent::ExistingFolderFound {
                title: "Fake: Game?".into(),
                path: dir.clone()
            }
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            rx.try_recv().is_err(),
            "nothing happens while waiting for the answer"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("game_info.txt")).unwrap(),
            "OLD DATA"
        );

        control.choose(ExistingChoice::Replace);
        let last = next_until(&mut rx, |e| {
            matches!(e, ScrapeEvent::ScrapeCompleted { .. })
        })
        .await;
        assert!(matches!(
            &last,
            ScrapeEvent::ScrapeCompleted { title, output_dir, .. }
                if title == "Fake: Game?" && *output_dir == dir
        ));
        task.await.unwrap();
        let text = std::fs::read_to_string(dir.join("game_info.txt")).unwrap();
        assert!(text.contains("Title: Fake: Game?"), "{text}");
        assert!(!dir.join("old-only.txt").exists(), "old data replaced");
        assert_eq!(
            std::fs::read_dir(&output.root).unwrap().count(),
            1,
            "no staging folders left"
        );
    }

    #[tokio::test]
    async fn keep_both_creates_a_second_folder_and_leaves_the_first_alone() {
        let root = TempDir::new();
        let output = config(&root);
        let dir = seed_existing(&output);
        let (control, mut rx, task) = spawn_run(fake(vec![]), output.clone());
        next_until(&mut rx, |e| {
            matches!(e, ScrapeEvent::ExistingFolderFound { .. })
        })
        .await;
        control.choose(ExistingChoice::KeepBoth);
        let last = next_until(&mut rx, |e| {
            matches!(e, ScrapeEvent::ScrapeCompleted { .. })
        })
        .await;
        let second = output.root.join("Fake_ Game_ (2)");
        assert!(
            matches!(last, ScrapeEvent::ScrapeCompleted { output_dir, .. } if output_dir == second)
        );
        task.await.unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("game_info.txt")).unwrap(),
            "OLD DATA"
        );
        assert!(dir.join("old-only.txt").exists());
    }

    #[tokio::test]
    async fn cancelling_at_the_existing_folder_question_ends_cancelled_and_keeps_old_data() {
        let root = TempDir::new();
        let output = config(&root);
        let dir = seed_existing(&output);
        let (control, mut rx, task) = spawn_run(fake(vec![]), output.clone());
        next_until(&mut rx, |e| {
            matches!(e, ScrapeEvent::ExistingFolderFound { .. })
        })
        .await;
        control.cancel();
        assert_eq!(
            next_until(&mut rx, |_| true).await,
            ScrapeEvent::ScrapeCancelled
        );
        task.await.unwrap();
        assert!(rx.recv().await.is_none(), "cancelled is the last event");
        assert_eq!(
            std::fs::read_to_string(dir.join("game_info.txt")).unwrap(),
            "OLD DATA"
        );
        assert_eq!(std::fs::read_dir(&output.root).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn cancelling_during_a_download_stops_it_and_removes_the_incomplete_folder() {
        let server = TestServer::start().await;
        let root = TempDir::new();
        let output = config(&root);
        let (control, mut rx, task) = spawn_run(
            fake(vec![server.url("/a.png"), server.url("/slow.png")]),
            output.clone(),
        );
        next_until(&mut rx, |e| {
            matches!(e, ScrapeEvent::ScreenshotStarted { index: 2, .. })
        })
        .await;
        let started = std::time::Instant::now();
        control.cancel();
        assert_eq!(
            next_until(&mut rx, |_| true).await,
            ScrapeEvent::ScrapeCancelled
        );
        task.await.unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "cancel does not wait for the slow download"
        );
        assert!(rx.recv().await.is_none());
        assert!(
            std::fs::read_dir(&output.root).unwrap().next().is_none(),
            "no incomplete folder"
        );
    }

    #[tokio::test]
    async fn cancelling_before_anything_happens_never_reports_success() {
        let root = TempDir::new();
        let output = config(&root);
        let (control, run_control) = control_pair();
        control.cancel();
        let events = collect_with(fake(vec![]), &output, run_control).await;
        assert_eq!(events, [ScrapeEvent::ScrapeCancelled]);
        assert!(!output.root.exists());
    }

    #[tokio::test]
    async fn a_vanished_caller_cancels_the_question_instead_of_hanging() {
        let root = TempDir::new();
        let output = config(&root);
        let dir = seed_existing(&output);
        let (control, mut rx, task) = spawn_run(fake(vec![]), output.clone());
        next_until(&mut rx, |e| {
            matches!(e, ScrapeEvent::ExistingFolderFound { .. })
        })
        .await;
        drop(control);
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("game_info.txt")).unwrap(),
            "OLD DATA"
        );
    }
}
