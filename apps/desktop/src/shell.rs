use std::collections::HashMap;

use gpui_kit::component::window_border;
use gpui_kit::{
    AnyElement, AnyWindowHandle, Context, FontWeight, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    Render, Role, StatefulInteractiveElement, Styled, StyledImage, TestSupportExt, Window, div, img,
    prelude::FluentBuilder, px, rgba, svg, transparent_black,
};

use uuid::Uuid;

use crate::account::Account;
#[cfg(windows)]
use crate::background;
use crate::identity::Identity;
use crate::settings::Settings;
use crate::{assets, theme};

/// Above this width everything has room to breathe.
const ROOMY: f32 = 1100.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Computers,
    Friends,
    Files,
    Settings,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Self::Computers => "Computers",
            Self::Friends => "Friends",
            Self::Files => "Files",
            Self::Settings => "Settings",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Computers => assets::COMPUTER_ICON,
            Self::Friends => assets::FRIENDS_ICON,
            Self::Files => assets::FILES_ICON,
            Self::Settings => assets::SETTINGS_ICON,
        }
    }
}

/// The main window: a bar of pages on the left, and the open page.
pub struct Shell {
    pub(crate) page: Page,
    pub(crate) settings: Settings,
    pub(crate) account: Account,
    /// Known once the keychain has answered.
    pub(crate) identity: Option<Identity>,
    /// Windows that show other computers.
    pub(crate) sessions: HashMap<Uuid, AnyWindowHandle>,
    pub(crate) has_indicator: bool,
    #[cfg(windows)]
    pub(crate) presence: background::Presence,
    pub(crate) may_drag_window: bool,
    /// The frame this window opened with. A change applies to the next one.
    has_system_frame: bool,
}

impl Shell {
    pub fn new(
        settings: Settings,
        #[cfg(windows)] claim: background::Claim,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::open_account(window, cx);
        // Others should learn right away that this computer is gone.
        cx.on_app_quit(|shell, _| {
            let closing = shell.online().map(|online| online.line.close());
            async {
                if let Some(closing) = closing {
                    closing.await;
                }
            }
        })
        .detach();
        #[cfg(windows)]
        let presence = Self::stay_present(claim, window, cx);
        Self {
            page: Page::Computers,
            has_system_frame: settings.system_window_frame,
            settings,
            account: Account::Opening,
            identity: None,
            sessions: HashMap::new(),
            has_indicator: false,
            #[cfg(windows)]
            presence,
            may_drag_window: false,
        }
    }

    /// Follows the icon beside the clock, and lets the window only hide while others may connect.
    #[cfg(windows)]
    fn stay_present(claim: background::Claim, window: &mut Window, cx: &mut Context<Self>) -> background::Presence {
        let (presence, mut requests) = background::Presence::new(claim);
        cx.spawn_in(window, async move |this, cx| {
            while let Some(request) = requests.recv().await {
                let followed = this.update_in(cx, |_, window, cx| match request {
                    background::Request::Open => background::show(window),
                    background::Request::Quit => cx.quit(),
                });
                if followed.is_err() {
                    return;
                }
            }
        })
        .detach();
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let stays = this.read_with(cx, |shell, _| shell.stays_in_background());
            let stays = stays.unwrap_or(false);
            if stays {
                background::hide(window);
            }
            !stays
        });
        presence
    }

    #[cfg(windows)]
    pub(crate) fn stays_in_background(&self) -> bool {
        self.online().is_some() && self.settings.may_be_controlled
    }

    pub(crate) fn open(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        self.forget_problem();
        if let Some(online) = self.online().filter(|_| page == Page::Settings) {
            online.security.update(cx, |security, cx| security.refresh(cx));
        }
        cx.notify();
    }

    fn page_button(&self, page: Page, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_open = self.page == page;
        let has_news = page == Page::Friends
            && self
                .online()
                .and_then(|online| online.overview.as_ref())
                .is_some_and(|overview| !overview.received.is_empty());
        let label = match has_news {
            true => "Friends, new invitation",
            false => page.label(),
        };
        div()
            .id(page.label())
            .role(Role::Tab)
            .aria_label(label)
            .relative()
            .aria_selected(is_open)
            .tab_index(0)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(5.))
            .size(px(72.))
            .rounded(px(22.))
            .border_2()
            .border_color(transparent_black())
            .focus_visible(|button| button.border_color(theme::chalk()))
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme::haze())
            .map(|button| match is_open {
                true => button.bg(theme::sunrise()).text_color(theme::night()),
                false => button.hover(|button| button.bg(rgba(0xffffff1a)).text_color(theme::chalk())),
            })
            .on_click(cx.listener(move |shell, _, _, cx| shell.open(page, cx)))
            .child(svg().path(page.icon()).size(px(24.)).text_color(if is_open {
                theme::night()
            } else {
                theme::chalk()
            }))
            .child(page.label())
            .when(has_news && !is_open, |button| {
                button.child(
                    div()
                        .absolute()
                        .top(px(8.))
                        .right(px(16.))
                        .size(px(11.))
                        .rounded_full()
                        .bg(theme::ember()),
                )
            })
            .test_support()
    }

    fn page_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("pages")
            .role(Role::TabList)
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(6.))
            .p(px(8.))
            .rounded(px(30.))
            .border_1()
            .border_color(theme::outline())
            .bg(theme::card())
            .child(self.page_button(Page::Computers, cx))
            .child(self.page_button(Page::Friends, cx))
            .child(self.page_button(Page::Files, cx))
            .child(div().flex_1())
            .child(self.page_button(Page::Settings, cx))
    }

    fn open_page(&mut self, is_roomy: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        match self.page {
            Page::Computers => self.computers(is_roomy, window, cx).into_any_element(),
            Page::Friends => self.friends(is_roomy, window, cx).into_any_element(),
            Page::Files => self.files(is_roomy).into_any_element(),
            Page::Settings => self.settings_page(is_roomy, cx).into_any_element(),
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(window.viewport_size().width);
        let wing = (width * 0.56).clamp(440., 900.);
        let is_roomy = width >= ROOMY;
        // The wing starts beside the heading and may run off the window.
        let wing_left = (width - 0.88 * wing).max(if is_roomy { 690. } else { 500. });
        let picture = match self.page {
            Page::Files => None,
            Page::Computers | Page::Friends | Page::Settings => Some(
                img(assets::WING)
                    .absolute()
                    .top(px(if self.page == Page::Settings { 90. } else { -20. }))
                    .left(px(wing_left))
                    .size(px(wing)),
            ),
        };
        let title_bar = (!self.has_system_frame).then(|| self.title_bar(window, cx).into_any_element());
        let form = match &self.account {
            Account::SignedOut { form, .. } => Some(form.clone()),
            _ => None,
        };
        // Centers the form when the window is tall, and lets it scroll when it isn't.
        let sign_in = form.map(|form| {
            div().id("sign in").flex_1().min_h_0().overflow_y_scroll().child(
                div()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .min_h_full()
                    .pl(px(if is_roomy { 90. } else { 30. }))
                    .py(px(20.))
                    .child(form),
            )
        });
        let content = self.online().is_some().then(|| {
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .gap(px(28.))
                .p(px(14.))
                .when(!self.has_system_frame, |content| content.pt(px(4.)))
                .child(self.page_bar(cx))
                .child(
                    div()
                        .id(self.page.label())
                        .role(Role::TabPanel)
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_y_scroll()
                        .child(self.open_page(is_roomy, window, cx)),
                )
        });
        let app = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .bg(theme::night())
            .font_family(theme::TEXT)
            .text_size(px(15.))
            .line_height(px(22.))
            .text_color(theme::chalk())
            .child(
                img(assets::GLOW)
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            )
            .children(picture)
            .children(title_bar)
            .children(sign_in)
            .children(content);
        match cfg!(target_os = "linux") && !self.has_system_frame {
            true => window_border().child(app).into_any_element(),
            false => app.into_any_element(),
        }
    }
}
