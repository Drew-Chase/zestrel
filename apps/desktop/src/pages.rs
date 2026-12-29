use gpui_kit::{
    AppContext, Context, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled,
    TestSupportExt, Toggled, div, img, prelude::FluentBuilder, px, rgba,
};
use zestrel_brand::{MAKER, NAME};

use crate::controls::{card, card_title, heading, lead, note, page, small_button};
use crate::shell::Shell;
use crate::{assets, theme};

impl Shell {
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
        let account = self.online().map(|online| {
            let action = if online.is_leaving {
                "Signing out…"
            } else {
                "Sign out"
            };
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
                        .child(card_title("Your account"))
                        .child(note(online.session.account.email.clone()).truncate()),
                )
                .child(
                    small_button("sign out", action)
                        .on_click(cx.listener(|shell, _, window, cx| shell.sign_out(window, cx)))
                        .test_support(),
                )
        });
        page()
            .gap(px(24.))
            .pt(px(if is_roomy { 36. } else { 12. }))
            .child(heading("Settings", is_roomy))
            .children(account)
            .children(self.online().map(|online| online.security.clone()))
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
                    .child(note(format!("{MAKER}, in early development"))),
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
