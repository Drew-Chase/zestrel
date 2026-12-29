use gpui_kit::{
    AppContext, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, TestSupportExt, Toggled, div, img, prelude::FluentBuilder, px, rgba,
};
use zestrel_brand::NAME;

use crate::shell::{Page, Shell};
use crate::{assets, theme};

const SOURCE: &str = "https://github.com/Drew-Chase/zestrel";

impl Shell {
    pub(crate) fn computers(&self, is_roomy: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let name = gethostname::gethostname().to_string_lossy().into_owned();
        let this_computer = card()
            .child(picture(assets::COMPUTER, is_roomy))
            .child(card_title(name))
            .child(note(format!("This computer, running {}", system())));
        let files = card()
            .id("open files")
            .role(Role::Button)
            .aria_label("Copy files")
            .tab_index(0)
            .cursor_pointer()
            .hover(|card| card.border_color(rgba(0xffffff66)))
            .focus_visible(|card| card.border_color(theme::chalk()))
            .on_click(cx.listener(|shell, _, _, cx| shell.open(Page::Files, cx)))
            .child(picture(assets::EXCHANGE, is_roomy))
            .child(card_title("Copy files"))
            .child(note("Send them over, or fetch them back"))
            .test_support();
        page()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(18.))
                    .pt(px(if is_roomy { 36. } else { 12. }))
                    .child(heading("All your computers, one click away", is_roomy))
                    .child(lead(
                        "Signing in isn't ready yet. When it is, every computer on your account shows up here.",
                        is_roomy,
                    ))
                    .child(
                        div()
                            .id("follow")
                            .role(Role::Link)
                            .aria_label("Follow the progress")
                            .tab_index(0)
                            .px(px(22.))
                            .py(px(11.))
                            .rounded_full()
                            .border_2()
                            .border_color(theme::ember())
                            .bg(theme::ember())
                            .text_color(theme::night())
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|button| button.bg(theme::chalk()).border_color(theme::chalk()))
                            .focus_visible(|button| button.border_color(theme::chalk()))
                            .on_click(|_, _, cx| cx.open_url(SOURCE))
                            .child("Follow the progress")
                            .test_support(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(16.))
                    .max_w(px(620.))
                    .child(this_computer)
                    .child(files),
            )
    }

    pub(crate) fn files(&self, is_roomy: bool) -> impl IntoElement + use<> {
        let height = if is_roomy { 330. } else { 230. };
        page()
            .items_center()
            .justify_center()
            .gap(px(22.))
            .text_center()
            .child(img(assets::EXCHANGE).h(px(height)).w(px(height * 900. / 560.)))
            .child(heading("Drop it here,\nopen it there", is_roomy))
            .child(lead(
                "You'll copy files and folders in both directions, even while you're connected. This part comes after \
                 remote sessions.",
                is_roomy,
            ))
    }

    pub(crate) fn settings_page(&self, is_roomy: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_on = self.settings.system_window_frame;
        let toggle = div()
            .id("system frame")
            .role(Role::Switch)
            .aria_label("Use the system's window frame")
            .aria_toggled(if is_on { Toggled::True } else { Toggled::False })
            .tab_index(0)
            .flex()
            .flex_none()
            .items_center()
            .w(px(56.))
            .h(px(32.))
            .p(px(3.))
            .rounded_full()
            .border_2()
            .border_color(theme::outline())
            .bg(rgba(0xffffff1f))
            .cursor_pointer()
            .when(is_on, |toggle| toggle.justify_end().bg(theme::volt()))
            .focus_visible(|toggle| toggle.border_color(theme::chalk()))
            .on_click(cx.listener(|shell, _, _, cx| shell.toggle_system_frame(cx)))
            .child(div().size(px(22.)).rounded_full().bg(theme::chalk()))
            .test_support();
        page()
            .gap(px(24.))
            .pt(px(if is_roomy { 36. } else { 12. }))
            .child(heading("Settings", is_roomy))
            .child(
                card()
                    .flex_none()
                    .flex_row()
                    .items_center()
                    .gap(px(20.))
                    .max_w(px(580.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(card_title("Use the system's window frame"))
                            .child(note(format!("Applies the next time you open {NAME}"))),
                    )
                    .child(toggle),
            )
            .child(
                card()
                    .flex_none()
                    .max_w(px(580.))
                    .child(card_title(format!("{NAME} {}", env!("CARGO_PKG_VERSION"))))
                    .child(note("In early development")),
            )
    }

    fn toggle_system_frame(&mut self, cx: &mut Context<Self>) {
        self.settings.system_window_frame ^= true;
        let settings = self.settings.clone();
        cx.background_spawn(async move {
            if let Err(error) = settings.save() {
                tracing::error!("the settings were not saved: {error:#}");
            }
        })
        .detach();
        cx.notify();
    }
}

fn page() -> Div {
    div().flex().flex_col().min_h_full().gap(px(28.)).pr(px(14.))
}

fn heading(text: &'static str, is_roomy: bool) -> Div {
    let size = if is_roomy { 44. } else { 30. };
    div()
        .max_w(px(size * 12.8))
        .font_family(theme::DISPLAY)
        .font_weight(FontWeight::EXTRA_BOLD)
        .text_size(px(size))
        .line_height(px(size * 1.14))
        .child(text)
}

fn lead(text: &'static str, is_roomy: bool) -> Div {
    let size = if is_roomy { 18. } else { 16. };
    div()
        .max_w(px(if is_roomy { 480. } else { 350. }))
        .text_size(px(size))
        .line_height(px(size * 1.5))
        .text_color(theme::haze())
        .child(text)
}

fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .p(px(20.))
        .rounded(px(26.))
        .border_2()
        .border_color(theme::outline())
        .bg(theme::card())
}

fn card_title(text: impl Into<SharedString>) -> Div {
    div()
        .font_family(theme::DISPLAY)
        .font_weight(FontWeight::BOLD)
        .text_size(px(16.))
        .line_height(px(24.))
        .truncate()
        .child(text.into())
}

fn note(text: impl Into<SharedString>) -> Div {
    div().mt(px(4.)).text_color(theme::haze()).child(text.into())
}

fn picture(path: &'static str, is_roomy: bool) -> Div {
    let height = if is_roomy { 132. } else { 96. };
    div()
        .mb(px(14.))
        .child(img(path).h(px(height)).w(px(height * 900. / 560.)))
}

fn system() -> &'static str {
    match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "macOS",
        "linux" => "Linux",
        other => other,
    }
}
