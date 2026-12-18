//! Background runtime that runs scrapes off the UI thread.

use std::sync::{Arc, OnceLock};

use tokio::runtime::{Builder, Runtime};

use super::common::GameRef;
use super::control::{ScrapeControl, control_pair};
use super::dlsite::DlsiteScraper;
use super::error::ScrapeError;
use super::http::{HttpClient, ImageLimits};
use super::itch::ItchScraper;
use super::pipeline;
use super::steam::SteamScraper;
use crate::events::{self, EventReceiver};
use crate::models::Store;
use crate::output::OutputConfig;

struct Service {
    runtime: Runtime,
    http: Arc<HttpClient>,
}

/// Created on first use and shared, so the request rate limit applies across scrapes.
fn service() -> Result<&'static Service, ScrapeError> {
    static SERVICE: OnceLock<Result<Service, ScrapeError>> = OnceLock::new();
    SERVICE
        .get_or_init(|| {
            let runtime = Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("game-scraper-worker")
                .enable_all()
                .build()
                .map_err(|e| ScrapeError::Setup(e.to_string()))?;
            Ok(Service {
                runtime,
                http: Arc::new(HttpClient::new()?),
            })
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// Downloads a small public text file (used by the update check) on the
/// background runtime, so the caller can be awaited from any executor.
pub async fn fetch_text(url: &str) -> Result<String, ScrapeError> {
    let url = reqwest::Url::parse(url).map_err(|e| ScrapeError::Setup(format!("bad URL: {e}")))?;
    let service = service()?;
    let http = Arc::clone(&service.http);
    service
        .runtime
        .spawn(async move { http.get_page(&url).await.map(|page| page.body) })
        .await
        .map_err(|e| ScrapeError::Setup(e.to_string()))?
}

/// Downloads `url` to `dest` on the background runtime (used by the updater).
pub async fn download_file(
    url: &str,
    dest: std::path::PathBuf,
    max_bytes: u64,
) -> Result<(), ScrapeError> {
    let url = reqwest::Url::parse(url).map_err(|e| ScrapeError::Setup(format!("bad URL: {e}")))?;
    let service = service()?;
    let http = Arc::clone(&service.http);
    service
        .runtime
        .spawn(async move { http.get_file(&url, &dest, max_bytes).await })
        .await
        .map_err(|e| ScrapeError::Setup(e.to_string()))?
}

/// Starts scraping `game` on the background runtime and returns immediately.
///
/// Progress arrives on the returned receiver, and the returned control cancels
/// the run or answers its questions. The UI awaits the receiver from a GPUI
/// task, so nothing here ever blocks the interface. Every run ends with
/// `ScrapeCompleted`, `ScrapeFailed` or `ScrapeCancelled`; if the channel closes
/// without one, the worker stopped unexpectedly.
pub fn start(game: GameRef) -> Result<(EventReceiver, ScrapeControl), ScrapeError> {
    let service = service()?;
    let output = OutputConfig::next_to_executable()?;
    let (tx, rx) = events::channel();
    let http = Arc::clone(&service.http);
    let (mut control, run_control) = control_pair();
    let task = service.runtime.spawn(async move {
        let limits = ImageLimits::default();
        match game.store {
            Store::Steam => {
                pipeline::run(
                    &SteamScraper,
                    &http,
                    game,
                    &output,
                    &limits,
                    &tx,
                    run_control,
                )
                .await
            }
            Store::DlSite => {
                pipeline::run(
                    &DlsiteScraper,
                    &http,
                    game,
                    &output,
                    &limits,
                    &tx,
                    run_control,
                )
                .await
            }
            Store::Itch => {
                pipeline::run(
                    &ItchScraper,
                    &http,
                    game,
                    &output,
                    &limits,
                    &tx,
                    run_control,
                )
                .await
            }
        }
    });
    control.attach(service.runtime.handle().clone(), task);
    Ok((rx, control))
}
