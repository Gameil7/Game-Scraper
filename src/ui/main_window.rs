//! The main application window view.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Task, Window,
    WindowControlArea, div, px,
};

use crate::app::{APP_AUTHOR, APP_VERSION};
use crate::update::{self, UpdateStatus};
use std::time::Duration;

use crate::events::{EventReceiver, ScrapeEvent};
use crate::models::{Phase, ScrapeSession, Step, StepState};
use crate::output;
use crate::scraper::{self, ExistingChoice, ScrapeControl};
use crate::ui::branding::{self, Brands};
use crate::ui::components::{activity_row, section_title};

const HEADER_HEIGHT: f32 = 56.0;
/// Pause before showing the next workflow step, so quick steps stay visible
/// instead of flashing from "processing" to "done" in a single frame.
const STEP_PACING: Duration = Duration::from_millis(400);
/// Delay before the automatic update check, so it never slows down startup.
const STARTUP_CHECK_DELAY: Duration = Duration::from_secs(5);
/// How long "latest version" / error messages stay before the version returns.
const MESSAGE_DURATION: Duration = Duration::from_secs(5);
const URL_PLACEHOLDER: &str = "Enter Steam, DLsite or itch.io game URL...";

/// What the version label in the bottom-right corner shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum UpdateUi {
    /// Just the version number.
    Idle,
    Checking,
    UpToDate,
    Failed,
    Available {
        version: String,
        /// This system's program on the release; `None` falls back to the releases page.
        url: Option<String>,
    },
    /// Downloading and installing the new version.
    Updating,
    UpdateFailed,
    /// Installed, but the new version could not be started automatically.
    Updated,
}

pub struct MainWindow {
    input: Entity<InputState>,
    session: ScrapeSession,
    brands: Brands,
    /// Cancels the current run and answers its questions; `None` when idle.
    control: Option<ScrapeControl>,
    /// Receives the current run's events. Replacing or dropping it stops listening.
    listener: Option<Task<()>>,
    /// Why the last "Open Folder" attempt failed, if it did.
    open_error: Option<String>,
    update: UpdateUi,
    /// True while a check runs; also stops double clicks starting a second one.
    update_checking: bool,
    /// Whether the running check was started by the user (so its outcome is shown).
    update_manual: bool,
    update_task: Option<Task<()>>,
    /// Returns the label to the version number after a short message.
    update_reset: Option<Task<()>>,
    startup_check: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// Events that move the workflow on to its next step.
fn starts_new_step(event: &ScrapeEvent) -> bool {
    matches!(
        event,
        ScrapeEvent::ExtractingInformation
            | ScrapeEvent::DownloadingScreenshots { .. }
            | ScrapeEvent::DownloadingDevMedia { .. }
            | ScrapeEvent::SavingInformation(_)
            | ScrapeEvent::ScrapeCompleted { .. }
    )
}

impl MainWindow {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        update::remove_old_version();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(URL_PLACEHOLDER));
        let subscription = cx.subscribe_in(&input, window, Self::on_input_event);
        input.update(cx, |state, cx| state.focus(window, cx));

        // On quit, cancel the running scrape and give it a moment to remove
        // its unfinished folder (GPUI allows about 200 ms for this).
        let quit = cx.on_app_quit(|this, _| {
            let control = this.control.clone();
            if let Some(control) = &control {
                control.cancel();
            }
            async move {
                if let Some(control) = control {
                    control.finish(Duration::from_millis(150));
                }
            }
        });

        let mut this = Self {
            input,
            session: ScrapeSession::default(),
            brands: Brands::load(),
            control: None,
            listener: None,
            open_error: None,
            update: UpdateUi::Idle,
            update_checking: false,
            update_manual: false,
            update_task: None,
            update_reset: None,
            startup_check: None,
            _subscriptions: vec![subscription, quit],
        };
        this.startup_check = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STARTUP_CHECK_DELAY).await;
            this.update(cx, |this, cx| this.check_for_update(false, cx))
                .ok();
        }));
        this
    }

    /// Starts an update check. Automatic checks stay silent unless an update
    /// exists; manual ones (a click on the version) always report their outcome.
    fn check_for_update(&mut self, manual: bool, cx: &mut Context<Self>) {
        if manual {
            self.update_manual = true;
            self.update_reset = None;
            self.update = UpdateUi::Checking;
            cx.notify();
        }
        if self.update_checking {
            return;
        }
        self.update_checking = true;
        self.update_task = Some(cx.spawn(async move |this, cx| {
            let result = update::check().await;
            this.update(cx, |this, cx| this.finish_update_check(result, cx))
                .ok();
        }));
    }

    fn finish_update_check(
        &mut self,
        result: Result<UpdateStatus, String>,
        cx: &mut Context<Self>,
    ) {
        self.update_checking = false;
        let manual = std::mem::take(&mut self.update_manual);
        match result {
            Ok(UpdateStatus::Available {
                version,
                download_url,
            }) => {
                self.update = UpdateUi::Available {
                    version,
                    url: download_url,
                };
                self.update_reset = None;
            }
            Ok(UpdateStatus::UpToDate) => self.show_update_message(UpdateUi::UpToDate, manual, cx),
            Err(err) => {
                eprintln!("{}: update check failed: {err}", crate::app::APP_NAME);
                self.show_update_message(UpdateUi::Failed, manual, cx);
            }
        }
        cx.notify();
    }

    /// Shows `message` for a few seconds (only for user-started checks), then
    /// goes back to the plain version number.
    fn show_update_message(&mut self, message: UpdateUi, manual: bool, cx: &mut Context<Self>) {
        if !manual {
            self.update = UpdateUi::Idle;
            return;
        }
        self.update = message;
        self.update_reset = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MESSAGE_DURATION).await;
            this.update(cx, |this, cx| {
                this.update = UpdateUi::Idle;
                cx.notify();
            })
            .ok();
        }));
    }

    fn on_version_click(&mut self, cx: &mut Context<Self>) {
        match self.update.clone() {
            UpdateUi::Checking | UpdateUi::Updating | UpdateUi::Updated => {}
            UpdateUi::Available { url: Some(url), .. } => self.start_update(url, cx),
            UpdateUi::Available { url: None, .. } | UpdateUi::UpdateFailed => {
                if let Err(err) = output::open_url(update::RELEASES_URL) {
                    eprintln!("{}: {err}", crate::app::APP_NAME);
                }
            }
            _ => self.check_for_update(true, cx),
        }
    }

    /// Downloads the new version, swaps it in and restarts. A running scrape
    /// is cancelled cleanly by the quit handler.
    fn start_update(&mut self, url: String, cx: &mut Context<Self>) {
        self.update = UpdateUi::Updating;
        self.update_task = Some(cx.spawn(async move |this, cx| {
            let installed = update::install(&url).await;
            let started = match &installed {
                Ok(exe) => update::restart(exe),
                Err(err) => Err(err.clone()),
            };
            this.update(cx, |this, cx| {
                match (installed, started) {
                    (Ok(_), Ok(())) => {
                        cx.quit();
                        return;
                    }
                    (Ok(_), Err(err)) => {
                        eprintln!("{}: {err}", crate::app::APP_NAME);
                        this.update = UpdateUi::Updated;
                    }
                    (Err(err), _) => {
                        eprintln!("{}: update failed: {err}", crate::app::APP_NAME);
                        this.update = UpdateUi::UpdateFailed;
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The version label in the header, left of the close button: it checks for updates
    /// when clicked and turns green when a new version exists.
    fn version_label(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (text, color) = match &self.update {
            UpdateUi::Idle => (format!("v{APP_VERSION}"), theme.muted_foreground),
            UpdateUi::Checking => ("Checking for update...".to_owned(), theme.muted_foreground),
            UpdateUi::UpToDate => (
                "You are using the latest version".to_owned(),
                theme.muted_foreground,
            ),
            UpdateUi::Failed => ("Could not check for updates".to_owned(), theme.warning),
            UpdateUi::Available { version, url } => (
                format!(
                    "Update available (v{version}) - click to {}",
                    if url.is_some() { "install" } else { "download" }
                ),
                theme.success,
            ),
            UpdateUi::Updating => ("Downloading update...".to_owned(), theme.muted_foreground),
            UpdateUi::UpdateFailed => (
                "Update failed - click to open the download page".to_owned(),
                theme.warning,
            ),
            UpdateUi::Updated => (
                "Update installed - please restart".to_owned(),
                theme.success,
            ),
        };
        let idle = self.update == UpdateUi::Idle;
        div()
            .id("version")
            .flex_shrink_0()
            .mr(px(8.0))
            .px(px(10.0))
            .py(px(4.0))
            .rounded(theme.radius)
            .text_xs()
            .text_color(color)
            .cursor_pointer()
            .hover(|style| style.bg(theme.muted).text_color(theme.foreground))
            .when(idle, |label| {
                label.tooltip(|window, cx| {
                    Tooltip::new("Click to check for update").build(window, cx)
                })
            })
            .child(text)
            .on_click(cx.listener(|this, _, _, cx| this.on_version_click(cx)))
    }

    fn on_input_event(
        &mut self,
        _input: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => self.start_scrape(cx),
            _ => {}
        }
    }

    /// Applies a progress event from the scraper. Background scraping tasks
    /// call this (via the window entity) to drive the activity list.
    fn apply_event(&mut self, event: &ScrapeEvent, cx: &mut Context<Self>) {
        self.session.apply(event);
        if !self.session.is_running() {
            self.control = None;
        }
        cx.notify();
    }

    /// Consumes scraper events on GPUI's executor, so the UI thread never blocks.
    fn listen(&mut self, mut events: EventReceiver, cx: &mut Context<Self>) {
        self.listener = Some(cx.spawn(async move |this, cx| {
            while let Some(event) = events.recv().await {
                // Give each new step a moment on screen (not while cancelling).
                if starts_new_step(&event) {
                    let cancelling = this
                        .read_with(cx, |this, _| this.session.is_cancelling())
                        .unwrap_or(false);
                    if !cancelling {
                        cx.background_executor().timer(STEP_PACING).await;
                    }
                }
                // Err means the window was closed; nobody is left to update.
                if this
                    .update(cx, |this, cx| this.apply_event(&event, cx))
                    .is_err()
                {
                    return;
                }
            }
            // The scraper always sends a terminal event; reaching this point
            // with the run still active means the worker died.
            this.update(cx, |this, cx| {
                if this.session.is_cancelling() {
                    this.apply_event(&ScrapeEvent::ScrapeCancelled, cx);
                } else {
                    this.session
                        .fail("The scraper stopped unexpectedly.".to_owned());
                    this.control = None;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn start_scrape(&mut self, cx: &mut Context<Self>) {
        if self.session.is_running() {
            return;
        }
        let url = self.input.read(cx).value().trim().to_string();
        self.open_error = None;
        let game = match scraper::parse_game_url(&url) {
            Ok(game) => game,
            Err(err) => {
                self.session.fail_early(err.to_string());
                cx.notify();
                return;
            }
        };

        self.session.begin();
        match scraper::start(game) {
            Ok((events, control)) => {
                self.control = Some(control);
                self.listen(events, cx);
            }
            Err(err) => self.session.fail(err.to_string()),
        }
        cx.notify();
    }

    /// Asks the running scrape to stop. The run counts as cancelled only when
    /// the scraper confirms it, so a scrape that had just finished is not
    /// reported as cancelled.
    fn cancel_scrape(&mut self, cx: &mut Context<Self>) {
        if let Some(control) = &self.control {
            self.session.request_cancel();
            control.cancel();
            cx.notify();
        }
    }

    fn answer_existing(&mut self, choice: ExistingChoice, cx: &mut Context<Self>) {
        if let Some(control) = &self.control {
            self.session.answer_existing();
            control.choose(choice);
            cx.notify();
        }
    }

    fn open_folder(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        self.open_error = output::open_folder(path).err();
        cx.notify();
    }

    /// The window's own header: it replaces the system title bar, drags the
    /// window, and ends with a single close button in the top-right corner.
    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let version = self.version_label(cx);
        let close = div()
            .id("close-window")
            .window_control_area(WindowControlArea::Close)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .w(px(48.0))
            .h_full()
            .text_color(theme.muted_foreground)
            .hover(|style| style.bg(theme.danger_foreground))
            .child(Icon::new(IconName::WindowClose).size_5())
            .on_click(|_, window, _| window.remove_window());

        h_flex()
            .h(px(HEADER_HEIGHT))
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .id("drag-area")
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |_, window, _| {
                        if cfg!(not(windows)) {
                            window.start_window_move();
                        }
                    })
                    .flex_1()
                    .h_full()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(24.0))
                    .child(
                        div()
                            .text_size(px(24.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Scrape Game Info"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .mt(px(8.0))
                            .child(format!("by {APP_AUTHOR}")),
                    ),
            )
            .child(version)
            .child(close)
    }

    fn url_section(
        &self,
        has_input: bool,
        detected: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let running = self.session.is_running();
        v_flex()
            .gap(px(8.0))
            .child(
                h_flex()
                    .gap(px(12.0))
                    .items_stretch()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.input).large().disabled(running)),
                    )
                    .child(
                        Button::new("scrape")
                            .primary()
                            .large()
                            .h_full()
                            .label("Scrape")
                            .disabled(!has_input || running)
                            .on_click(cx.listener(|this, _, _, cx| this.start_scrape(cx))),
                    )
                    .when(running, |row| {
                        let cancelling = self.session.is_cancelling();
                        row.child(
                            Button::new("cancel")
                                .large()
                                .h_full()
                                .label(if cancelling {
                                    "Cancelling..."
                                } else {
                                    "Cancel"
                                })
                                .disabled(cancelling)
                                .on_click(cx.listener(|this, _, _, cx| this.cancel_scrape(cx))),
                        )
                    }),
            )
            .child(
                div()
                    .h(px(16.0))
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .children(detected.map(|name| format!("Store: {name}"))),
            )
    }

    /// Lists only the steps that have been reached, so nothing is shown
    /// before a scrape starts and the list grows as the work progresses.
    fn activity_section(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let reached: Vec<Step> = Step::ALL
            .into_iter()
            .filter(|step| *step != Step::Waiting)
            .filter(|step| self.session.step_state(*step) != StepState::Pending)
            .collect();
        if reached.is_empty() {
            return div().into_any_element();
        }
        // The title's space is reserved from the start (fixed height), so the
        // list below never jumps when the title arrives.
        let title = match self.session.game_title() {
            Some(title) => div().child(title.to_owned()),
            None if self.session.is_running() => div()
                .text_color(cx.theme().muted_foreground)
                .child("Fetching game information..."),
            None => div()
                .text_color(cx.theme().muted_foreground)
                .child("Not available"),
        };
        v_flex()
            .gap(px(8.0))
            .child(
                v_flex()
                    .gap(px(4.0))
                    .pb(px(8.0))
                    .child(section_title("Game", cx))
                    .child(
                        title
                            .h(px(26.0))
                            .overflow_hidden()
                            .text_size(px(18.0))
                            .font_weight(FontWeight::SEMIBOLD),
                    ),
            )
            .child(section_title("Activity", cx))
            .child(
                v_flex()
                    .px(px(16.0))
                    .py(px(8.0))
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background.opacity(0.6))
                    .children(reached.into_iter().map(|step| {
                        activity_row(
                            step,
                            self.session.step_state(step),
                            self.session.step_detail(step),
                            self.session.step_progress(step),
                            cx,
                        )
                    })),
            )
            .into_any_element()
    }

    fn completion_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let message_box = |title: &'static str, color, detail: Option<String>| {
            v_flex()
                .gap(px(4.0))
                .px(px(16.0))
                .py(px(12.0))
                .rounded(theme.radius)
                .border_1()
                .border_color(color)
                .bg(theme.background.opacity(0.6))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .child(title),
                )
                .children(
                    detail.map(|d| div().text_sm().text_color(theme.muted_foreground).child(d)),
                )
        };

        let open_error = self.open_error.clone();
        let danger = theme.danger;
        let with_open_error = move |body: gpui_kit::AnyElement| {
            v_flex()
                .gap(px(8.0))
                .child(body)
                .children(open_error.map(|e| div().text_sm().text_color(danger).child(e)))
                .into_any_element()
        };

        match self.session.phase() {
            Phase::Succeeded => {
                // The button only appears once the finished folder really exists.
                let folder = self.session.output_dir().filter(|dir| dir.is_dir()).cloned();
                let detail = folder.as_ref().map(|dir| dir.display().to_string());
                let body = h_flex()
                    .gap(px(12.0))
                    .items_stretch()
                    .child(
                        div()
                            .flex_1()
                            .child(message_box("Scraping completed successfully.", theme.success, detail)),
                    )
                    .when_some(folder, |row, dir| {
                        row.child(
                            Button::new("open-folder")
                                .large()
                                .icon(Icon::new(IconName::FolderOpen))
                                .h_full()
                                .label("Open Folder")
                                .on_click(cx.listener(move |this, _, _, cx| this.open_folder(&dir, cx))),
                        )
                    })
                    .into_any_element();
                with_open_error(body)
            }
            Phase::Failed => {
                let detail = self.session.error().map(str::to_owned);
                message_box("Scraping failed.", theme.danger, detail).into_any_element()
            }
            Phase::Cancelled => message_box(
                "Scraping cancelled.",
                theme.warning,
                Some("Incomplete files from this run are removed; existing folders are left untouched.".into()),
            )
            .into_any_element(),
            Phase::Running => match self.session.existing_folder() {
                Some(existing) => {
                    let path = existing.path.clone();
                    let detail = format!("{}\nRescrape replaces the old data once the new scrape is complete.", path.display());
                    let body = v_flex()
                        .gap(px(10.0))
                        .child(message_box(
                            "A folder for this game already exists.",
                            theme.warning,
                            Some(detail),
                        ))
                        .child(
                            h_flex()
                                .gap(px(8.0))
                                .child(
                                    Button::new("existing-open")
                                        .icon(Icon::new(IconName::FolderOpen))
                                        .label("Open Folder")
                                        .on_click(cx.listener(move |this, _, _, cx| this.open_folder(&path, cx))),
                                )
                                .child(
                                    Button::new("existing-replace")
                                        .primary()
                                        .label("Rescrape (replace old data)")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.answer_existing(ExistingChoice::Replace, cx)
                                        })),
                                )
                                .child(
                                    Button::new("existing-keep")
                                        .label("Keep both")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.answer_existing(ExistingChoice::KeepBoth, cx)
                                        })),
                                ),
                        )
                        .into_any_element();
                    with_open_error(body)
                }
                None => div().into_any_element(),
            },
            Phase::Idle => div().into_any_element(),
        }
    }
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = self.input.read(cx).value();
        let has_input = !text.trim().is_empty();
        let store = scraper::detect_url(&text).store();

        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .children(branding::watermark(
                store,
                &self.brands,
                window.viewport_size(),
            ))
            .child(
                v_flex().size_full().child(self.header(cx)).child(
                    v_flex()
                        .flex_1()
                        .gap(px(20.0))
                        .p(px(24.0))
                        .child(self.url_section(has_input, store.map(|s| s.name()), cx))
                        .child(self.activity_section(cx))
                        .child(self.completion_section(cx)),
                ),
            )
    }
}
