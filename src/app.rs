//! Application bootstrap: GPUI initialisation, theme and main window.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{
    App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowDecorations, WindowOptions, px,
    size,
};

use crate::ui::main_window::MainWindow;

/// Application name shown in the window title.
pub const APP_NAME: &str = "Game Scraper";

/// Application version, taken from `Cargo.toml` at compile time.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

const WINDOW_WIDTH: f32 = 900.0;
const WINDOW_HEIGHT: f32 = 680.0;
const MIN_WIDTH: f32 = 640.0;
const MIN_HEIGHT: f32 = 560.0;

/// Starts the GPUI application and blocks until it exits.
pub fn run() {
    // `Assets` bundles the icons that components draw; without it they render blank.
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx: &mut App| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);

            // Closing the window ends the program (and runs the quit handlers
            // that cancel a running scrape).
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let bounds = Bounds::centered(None, size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                // No system title bar: the window draws its own header with a
                // close button (see `MainWindow::header`). The title is still
                // used for the taskbar entry.
                titlebar: Some(TitlebarOptions {
                    title: Some(APP_NAME.into()),
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                window_decorations: Some(WindowDecorations::Client),
                app_owns_titlebar_drag: true,
                window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
                app_id: Some("game-scraper".into()),
                ..Default::default()
            };

            if let Err(err) = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| MainWindow::new(window, cx))
            }) {
                eprintln!("{APP_NAME}: failed to open the main window: {err:#}");
                cx.quit();
            }
        });
}
