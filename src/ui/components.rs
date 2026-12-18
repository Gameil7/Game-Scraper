//! Reusable UI building blocks shared across views.

use gpui_kit::component::progress::Progress;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable, h_flex, label::Label, v_flex};
use gpui_kit::{App, Hsla, IntoElement, ParentElement, SharedString, Styled, div, px};

use crate::models::{Step, StepState};

pub fn section_title(text: &'static str, cx: &App) -> impl IntoElement {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.to_uppercase())
}

fn indicator(state: StepState, cx: &App) -> (gpui_kit::AnyElement, Hsla, Option<&'static str>) {
    let theme = cx.theme();
    // Every indicator sits in the same 16px box so rows stay aligned.
    let icon = |name: IconName, color: Hsla| {
        div()
            .size(px(16.0))
            .flex()
            .items_center()
            .justify_center()
            .child(Icon::new(name).small().text_color(color))
            .into_any_element()
    };
    match state {
        StepState::Pending => (
            div()
                .size(px(16.0))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(px(8.0))
                        .rounded_full()
                        .border_1()
                        .border_color(theme.muted_foreground),
                )
                .into_any_element(),
            theme.muted_foreground,
            None,
        ),
        StepState::Running => (
            div()
                .size(px(16.0))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Spinner::new()
                        .icon(IconName::LoaderCircle)
                        .small()
                        .color(theme.primary),
                )
                .into_any_element(),
            theme.foreground,
            Some("Running"),
        ),
        StepState::Completed => (
            icon(IconName::CircleCheck, theme.success),
            theme.foreground,
            None,
        ),
        StepState::Failed => (
            icon(IconName::CircleX, theme.danger),
            theme.danger,
            Some("Failed"),
        ),
        StepState::Cancelled => (
            icon(IconName::CircleX, theme.muted_foreground),
            theme.muted_foreground,
            Some("Cancelled"),
        ),
        StepState::Skipped => (
            icon(IconName::Minus, theme.muted_foreground),
            theme.muted_foreground,
            Some("Skipped"),
        ),
    }
}

pub fn activity_row(
    step: Step,
    state: StepState,
    detail: Option<String>,
    progress: Option<f32>,
    cx: &App,
) -> impl IntoElement {
    let (icon, text_color, note) = indicator(state, cx);
    // The bar only shows while the step runs; the row keeps its height otherwise.
    let bar = progress
        .filter(|_| state == StepState::Running)
        .map(|share| {
            div().pl(px(28.0)).pb(px(4.0)).child(
                Progress::new(SharedString::from(format!("progress-{}", step.label())))
                    .value(share * 100.0)
                    .color(cx.theme().primary),
            )
        });
    v_flex()
        .child(
            h_flex()
                .items_center()
                .gap(px(12.0))
                .py(px(6.0))
                .child(icon)
                .child(
                    div()
                        .flex_1()
                        .text_color(text_color)
                        .child(Label::new(step.label())),
                )
                .children(detail.or(note.map(str::to_owned)).map(|text| {
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(SharedString::from(text))
                })),
        )
        .children(bar)
}
