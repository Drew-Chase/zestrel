use gpui_kit::{
    AppContext, Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, TestSupportExt, Toggled, div, img, prelude::FluentBuilder, px, rgba,
};
use zestrel_brand::NAME;

use crate::controls::{card, card_title, heading, lead, note, page, small_button};
use crate::shell::Shell;
use crate::{assets, theme};

#[cfg(windows)]
const START_WITH_SYSTEM: &str = "Start with Windows";
#[cfg(not(windows))]
const START_WITH_SYSTEM: &str = "Start when you sign in";

#[cfg(target_os = "macos")]
const CANT_HOST: &str = "Macs can only connect to other computers so far";
#[cfg(target_os = "linux")]
const CANT_HOST: &str = "So far this works on Hyprland, with a graphics card that encodes video";
#[cfg(windows)]
const CANT_HOST: &str = "It has no graphics card that encodes video";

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
                        .on_click(cx.listener(|shell, _, _, cx| shell.sign_out(cx)))
                        .test_support(),
                )
        });
        let fields = self.online().and_then(|online| online.fields.as_ref());
        let can_host = self.online().is_some_and(|online| online.can_host);
        // Nobody looks for news at the end of the page.
        #[cfg(not(target_os = "macos"))]
        let update_first = !matches!(
            self.update,
            crate::updates::Update::Impossible | crate::updates::Update::Newest
        );
        #[cfg(target_os = "macos")]
        let update_first = false;
        page()
            .gap(px(24.))
            .pt(px(if is_roomy { 36. } else { 12. }))
            .child(heading("Settings", is_roomy))
            .when(update_first, |page| page.child(self.about(cx)))
            .children(account)
            .children(fields.map(|fields| fields.security.clone()))
            .when(!can_host, |page| {
                page.child(
                    card()
                        .flex_none()
                        .max_w(px(580.))
                        .child(card_title("Others can't connect to this computer"))
                        .child(note(CANT_HOST)),
                )
            })
            .when(can_host, |page| {
                page.child(switch(
                    "Let others connect to this computer",
                    "Your own computers, and friends you share it with. Closing the window doesn't stop this".into(),
                    self.settings.may_be_controlled,
                    |shell| {
                        shell.settings.may_be_controlled ^= true;
                        if let Some(online) = shell.online() {
                            online.line.allow(shell.settings.may_be_controlled);
                        }
                    },
                    cx,
                ))
                .child(switch(
                    START_WITH_SYSTEM,
                    "In the background, so this computer can be reached".into(),
                    self.settings.starts_with_system,
                    |shell| {
                        shell.settings.starts_with_system ^= true;
                        #[cfg(not(target_os = "macos"))]
                        crate::background::start_with_system(shell.settings.starts_with_system);
                    },
                    cx,
                ))
            })
            .child(switch(
                "Use the system's window frame",
                format!("Applies the next time you open {NAME}").into(),
                self.settings.system_window_frame,
                |shell| shell.settings.system_window_frame ^= true,
                cx,
            ))
            .when(!update_first, |page| page.child(self.about(cx)))
    }

    #[cfg(target_os = "macos")]
    fn about(&self, _: &mut Context<Self>) -> impl IntoElement + use<> {
        card()
            .flex_none()
            .max_w(px(580.))
            .child(card_title(format!("{NAME} {}", env!("CARGO_PKG_VERSION"))))
            .child(note(format!("{}, in early development", zestrel_brand::MAKER)))
    }

    fn change_settings(&mut self, change: fn(&mut Self), cx: &mut Context<Self>) {
        change(self);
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

/// A setting that is on or off. `change` switches it.
fn switch(
    title: &'static str,
    text: SharedString,
    is_on: bool,
    change: fn(&mut Shell),
    cx: &mut Context<Shell>,
) -> impl IntoElement + use<> {
    let toggle = div()
        .id(title)
        .role(Role::Switch)
        .aria_label(title)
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
        .on_click(cx.listener(move |shell, _, _, cx| shell.change_settings(change, cx)))
        .child(div().size(px(22.)).rounded_full().bg(theme::chalk()))
        .test_support();
    card()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(20.))
        .max_w(px(580.))
        .child(div().flex_1().min_w_0().child(card_title(title)).child(note(text)))
        .child(toggle)
}
