// Hide the console window on Windows release builds.
#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

mod app;
mod downloader;
mod events;
mod models;
mod output;
mod scraper;
#[cfg(test)]
mod test_util;
mod ui;
mod update;

fn main() {
    app::run();
}
