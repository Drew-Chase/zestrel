//! Buttons, fields and text that several pages use.

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{
    App, Div, ElementId, Entity, Focusable, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, Stateful, StatefulInteractiveElement, Styled, TestSupportExt, Window, div,
    prelude::FluentBuilder, px, rgba, transparent_black,
};

use crate::theme;

pub fn page() -> Div {
    div().flex().flex_col().min_h_full().gap(px(20.)).pr(px(12.))
}

pub fn heading(text: impl Into<SharedString>, is_roomy: bool) -> Div {
    let size = if is_roomy { 32. } else { 24. };
    div()
        .max_w(px(size * 12.8))
        .font_family(theme::DISPLAY)
        .font_weight(FontWeight::EXTRA_BOLD)
        .text_size(px(size))
        .line_height(px(size * 1.2))
        .child(text.into())
}

pub fn lead(text: impl Into<SharedString>, is_roomy: bool) -> Div {
    let size = if is_roomy { 15. } else { 14. };
    div()
        .max_w(px(if is_roomy { 430. } else { 350. }))
        .text_size(px(size))
        .line_height(px(size * 1.5))
        .text_color(theme::haze())
        .child(text.into())
}

pub fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .p(px(14.))
        .rounded(px(16.))
        .border_1()
        .border_color(theme::outline())
        .bg(theme::card())
}

pub fn card_title(text: impl Into<SharedString>) -> Div {
    div()
        .font_family(theme::DISPLAY)
        .font_weight(FontWeight::BOLD)
        .text_size(px(14.))
        .line_height(px(20.))
        .truncate()
        .child(text.into())
}

pub fn note(text: impl Into<SharedString>) -> Div {
    div()
        .mt(px(2.))
        .text_size(px(13.))
        .line_height(px(18.))
        .text_color(theme::haze())
        .child(text.into())
}

/// Something went wrong, in words for the user.
pub fn problem(text: impl Into<SharedString>) -> Div {
    div()
        .text_color(theme::ember())
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

fn button(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(text.clone())
        .tab_index(0)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(13.))
        .line_height(px(18.))
        .cursor_pointer()
        .focus_visible(|button| button.border_color(theme::chalk()))
        .child(text)
}

/// The one thing to do next. Dimmed while it is being done.
pub fn main_button(id: impl Into<ElementId>, text: impl Into<SharedString>, is_busy: bool) -> Stateful<Div> {
    button(id, text)
        .px(px(16.))
        .py(px(8.))
        .border_color(theme::ember())
        .bg(theme::ember())
        .text_color(theme::night())
        .map(|button| match is_busy {
            true => button.opacity(0.6),
            false => button.hover(|button| button.bg(theme::chalk()).border_color(theme::chalk())),
        })
}

/// The main button in a row of small ones.
pub fn small_main_button(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    main_button(id, text, false).px(px(12.)).py(px(4.))
}

pub fn small_button(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    button(id, text)
        .px(px(12.))
        .py(px(4.))
        .border_color(theme::outline())
        .bg(rgba(0xffffff14))
        .hover(|button| button.bg(rgba(0xffffff33)))
}

/// Looks like text, for the way to another form.
pub fn text_button(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    button(id, text)
        .px(px(8.))
        .py(px(2.))
        .border_color(transparent_black())
        .text_color(theme::haze())
        .hover(|button| button.text_color(theme::chalk()).bg(rgba(0xffffff1a)))
}

/// A text field. `change` adjusts the input itself.
pub fn field<F: FnOnce(Input) -> Input>(
    label: &'static str,
    state: &Entity<InputState>,
    change: F,
    window: &Window,
    cx: &App,
) -> impl IntoElement + use<F> {
    let is_focused = state.focus_handle(cx).is_focused(window);
    let input = Input::new(state)
        .appearance(false)
        .bordered(false)
        .focus_bordered(false)
        .aria_label(label)
        .text_size(px(14.))
        .text_color(theme::chalk())
        .p_0()
        .h(px(20.));
    div()
        .id(label)
        .flex()
        .items_center()
        .w_full()
        .min_w_0()
        .h(px(36.))
        .px(px(12.))
        .rounded(px(10.))
        .border_1()
        .border_color(if is_focused { theme::chalk() } else { theme::outline() })
        .bg(rgba(0x0e0b24cc))
        .child(div().flex_1().min_w_0().child(change(input)))
        .test_support()
}

pub fn labeled(label: &'static str, field: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
        .child(field)
}
