use gpui_kit::{
    AppContext, Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, TestSupportExt, Toggled, Window, div, prelude::FluentBuilder, px, rgba,
};
use zestrel_brand::NAME;

use crate::controls::{card, card_title, heading, lead, note, page, problem, small_button};
use crate::shell::Shell;
use crate::{assets, theme};

#[cfg(windows)]
const START_WITH_SYSTEM: &str = "Start with Windows";
#[cfg(not(windows))]
const START_WITH_SYSTEM: &str = "Start when you sign in";

#[cfg(target_os = "macos")]
const CANT_HOST: &str = "Macs can only connect to other computers so far";
#[cfg(target_os = "linux")]
const CANT_HOST: &str = "So far this works on Hyprland and KDE Plasma, with a graphics card that encodes video";
#[cfg(windows)]
const CANT_HOST: &str = "It has no graphics card that encodes video";

impl Shell {
    pub(crate) fn files(&self, is_roomy: bool, window: &Window) -> impl IntoElement + use<> {
        let width = if is_roomy { 400. } else { 300. };
        page()
            .items_center()
            .justify_center()
            .gap(px(14.))
            .text_center()
            .child(assets::EXCHANGE.show(width, window))
            .child(heading("Drop it here,\nopen it there", is_roomy))
            .child(lead(
                "Soon you'll copy files and folders in both directions, even while you're connected.",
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
                .gap(px(16.))
                .max_w(px(540.))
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
        let problem_here = self.online().and_then(|online| online.problem.clone()).map(problem);
        // Nobody looks for news at the end of the page.
        #[cfg(not(target_os = "macos"))]
        let update_first = !matches!(
            self.update,
            crate::updates::Update::Impossible | crate::updates::Update::Newest
        );
        #[cfg(target_os = "macos")]
        let update_first = false;
        page()
            .gap(px(8.))
            .pt(px(if is_roomy { 20. } else { 10. }))
            .child(heading("Settings", is_roomy).mb(px(6.)))
            .when(update_first, |page| page.child(self.about(cx)))
            .children(account)
            .children(fields.map(|fields| fields.security.clone()))
            .when(!can_host, |page| {
                page.child(
                    card()
                        .flex_none()
                        .max_w(px(540.))
                        .child(card_title("Others can't connect to this computer"))
                        .child(note(CANT_HOST)),
                )
            })
            .when(can_host, |page| {
                #[cfg(target_os = "linux")]
                let page = page.children(self.permission_card(cx));
                page.child(switch(
                    "Let others connect to this computer",
                    "Your own computers, and friends you share it with, as long as Zestrel runs".into(),
                    self.settings.may_be_controlled,
                    |shell, _cx| {
                        shell.settings.may_be_controlled ^= true;
                        if let Some(online) = shell.online() {
                            online.line.allow(shell.settings.may_be_controlled);
                        }
                        #[cfg(windows)]
                        if !shell.settings.may_be_controlled {
                            shell.turn_system_host_off(_cx);
                        }
                    },
                    cx,
                ))
                .children(self.system_access(cx))
                .children(problem_here)
                .child(switch(
                    "My mouse goes first",
                    "While you move it, visitors can't use theirs".into(),
                    self.settings.is_host_first,
                    |shell, _| {
                        shell.settings.is_host_first ^= true;
                        shell.rule();
                    },
                    cx,
                ))
                .when(self.settings.is_host_first, |page| {
                    page.child(switch(
                        "Pause their keyboard too",
                        "While your mouse goes first".into(),
                        self.settings.pauses_keyboard,
                        |shell, _| {
                            shell.settings.pauses_keyboard ^= true;
                            shell.rule();
                        },
                        cx,
                    ))
                })
                .child(switch(
                    "Share this computer's sound",
                    "Visitors hear what it plays. Your speakers go on".into(),
                    self.settings.shares_sound,
                    |shell, _| {
                        shell.settings.shares_sound ^= true;
                        shell.rule();
                    },
                    cx,
                ))
                .child(switch(
                    START_WITH_SYSTEM,
                    "In the background, so this computer can be reached".into(),
                    self.settings.starts_with_system,
                    |shell, _| {
                        shell.settings.starts_with_system ^= true;
                        #[cfg(not(target_os = "macos"))]
                        crate::background::start_with_system(shell.settings.starts_with_system);
                    },
                    cx,
                ))
            })
            .when(cfg!(not(target_os = "macos")), |page| {
                page.child(switch(
                    "Keep running when I close the window",
                    "It stays beside the clock. Quit it with a right click there".into(),
                    self.settings.stays_in_background,
                    |shell, _| shell.settings.stays_in_background ^= true,
                    cx,
                ))
            })
            .child(self.shortcut_card(cx))
            .child(switch(
                "Use the system's window frame",
                format!("Applies the next time you open {NAME}").into(),
                self.settings.system_window_frame,
                |shell, _| shell.settings.system_window_frame ^= true,
                cx,
            ))
            .when(!update_first, |page| page.child(self.about(cx)))
    }

    #[cfg(windows)]
    fn system_access(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        use crate::system_host::Access;

        let access = self.system_host.access;
        let is_offered = self.settings.may_be_controlled && self.may_have_system_host();
        (is_offered || access != Access::Off).then(|| {
            switch(
                "Login screen and admin prompts",
                match access {
                    Access::Changing => "One moment…",
                    _ => {
                        "Lets your own computers see and control them, even before anyone signs in. Friends can't. \
                         Windows asks an admin once"
                    }
                }
                .into(),
                access == Access::On,
                Shell::switch_system_host,
                cx,
            )
        })
    }

    #[cfg(not(windows))]
    fn system_access(&self, _: &mut Context<Self>) -> Option<gpui_kit::Div> {
        None
    }

    #[cfg(target_os = "macos")]
    fn about(&self, _: &mut Context<Self>) -> impl IntoElement + use<> {
        card()
            .flex_none()
            .max_w(px(540.))
            .child(card_title(format!("{NAME} {}", env!("CARGO_PKG_VERSION"))))
            .child(note(format!("{}, in early development", zestrel_brand::MAKER)))
    }

    fn rule(&self) {
        if let Some(online) = self.online() {
            online.line.rule(self.settings.rules());
        }
    }

    fn change_settings(&mut self, change: fn(&mut Self, &mut Context<Self>), cx: &mut Context<Self>) {
        change(self, cx);
        self.save_settings(cx);
    }

    pub(crate) fn save_settings(&self, cx: &mut Context<Self>) {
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
    change: fn(&mut Shell, &mut Context<Shell>),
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
        .w(px(40.))
        .h(px(22.))
        .p(px(2.))
        .rounded_full()
        .border_1()
        .border_color(theme::outline())
        .bg(rgba(0xffffff1f))
        .cursor_pointer()
        .when(is_on, |toggle| toggle.justify_end().bg(theme::volt()))
        .focus_visible(|toggle| toggle.border_color(theme::chalk()))
        .on_click(cx.listener(move |shell, _, _, cx| shell.change_settings(change, cx)))
        .child(div().size(px(16.)).rounded_full().bg(theme::chalk()))
        .test_support();
    card()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(16.))
        .max_w(px(540.))
        .child(div().flex_1().min_w_0().child(card_title(title)).child(note(text)))
        .child(toggle)
}
