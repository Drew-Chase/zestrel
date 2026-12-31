use std::collections::HashMap;

use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext, Context, Entity, FontWeight, Global, InteractiveElement, IntoElement,
    ObjectFit, ParentElement, QuitMode, Render, Role, StatefulInteractiveElement, Styled, StyledImage, TestSupportExt,
    Window, div, img, prelude::FluentBuilder, px, rgba, svg, transparent_black,
};

use tokio::sync::watch;
use uuid::Uuid;
use zestrel_brand::NAME;

use crate::account::Account;
#[cfg(not(target_os = "macos"))]
use crate::background;
use crate::identity::Identity;
use crate::settings::Settings;
use crate::shortcut_settings::Recording;
use crate::shortcuts::Shortcuts;
use crate::{MIN_SIZE, START_SIZE, assets, theme, window_options};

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
    /// Known once it was read, which may wait for the keychain.
    pub(crate) identity: Option<Identity>,
    /// Windows that show other computers.
    pub(crate) sessions: HashMap<Uuid, AnyWindowHandle>,
    /// For the windows of sessions.
    pub(crate) shortcuts: watch::Sender<Shortcuts>,
    pub(crate) recording: Option<Recording>,
    pub(crate) has_indicator: bool,
    /// How the user wants to see the current guest. The next one starts over.
    pub(crate) banner: crate::indicator::Banner,
    /// Who was connected when the banner was last looked at.
    pub(crate) seen_guest: Option<zestrel_session::Guest>,
    /// Shown for a moment after a guest has left.
    pub(crate) goodbye: Option<crate::indicator::Goodbye>,
    /// The computer whose modes are open, and the friend if they are about one.
    pub(crate) choosing: Option<(Uuid, Option<Uuid>)>,
    #[cfg(windows)]
    pub(crate) system_host: crate::system_host::SystemHost,
    #[cfg(not(target_os = "macos"))]
    pub(crate) update: crate::updates::Update,
    #[cfg(not(target_os = "macos"))]
    pub(crate) updater: Option<(zestrel_update::Source, zestrel_update::Installation)>,
    #[cfg(not(target_os = "macos"))]
    pub(crate) presence: background::Presence,
    /// The app goes on without it while others may connect.
    window: MainWindow,
    pub(crate) may_drag_window: bool,
    /// The frame this window opened with. A change applies to the next one.
    has_system_frame: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MainWindow {
    Closed,
    Opening,
    Open(AnyWindowHandle),
}

/// Keeps the shell while it has no window.
struct Main(Entity<Shell>);

impl Global for Main {}

/// Prepares everything that goes on without a window.
pub fn start(#[cfg(not(target_os = "macos"))] claim: background::Claim, cx: &mut App) {
    cx.set_quit_mode(QuitMode::Explicit);
    assets::WING.prepare(cx);
    let shell = cx.new(|cx| {
        Shell::new(
            #[cfg(not(target_os = "macos"))]
            claim,
            cx,
        )
    });
    cx.set_global(Main(shell.clone()));
    cx.on_window_closed(move |cx, closed| {
        shell.update(cx, |shell, _| {
            if matches!(shell.window, MainWindow::Open(window) if window.window_id() == closed) {
                shell.window = MainWindow::Closed;
                shell.recording = None;
                shell.empty_window();
            }
        });
        quit_if_unneeded(&shell, cx);
    })
    .detach();
}

/// A guest keeps the app going, also when its banner is closed.
fn quit_if_unneeded(shell: &Entity<Shell>, cx: &mut App) {
    let shell = shell.read(cx);
    let is_needed = shell.stays_in_background() || shell.needs_banner();
    if cx.windows().is_empty() && !is_needed {
        cx.quit();
    }
}

/// Opens the main window, or brings it to the front. Not while the shell is being updated.
pub fn show_main_window(cx: &mut App) {
    let shell = cx.global::<Main>().0.clone();
    let current = shell.read(cx).window;
    match current {
        MainWindow::Opening => return,
        MainWindow::Open(window) if window.update(cx, |_, window, _| window.activate_window()).is_ok() => return,
        _ => {}
    }
    let has_system_frame = shell.update(cx, |shell, _| {
        shell.window = MainWindow::Opening;
        shell.has_system_frame = shell.settings.system_window_frame;
        shell.has_system_frame
    });
    let options = window_options(NAME, START_SIZE, MIN_SIZE, has_system_frame, cx);
    let root = shell.clone();
    let opening = gpui_kit::open_window(options, cx, move |_, _| root);
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| {
            let window = match opened {
                Ok((window, _)) => {
                    window.update(cx, |_, window, _| window.activate_window()).ok();
                    MainWindow::Open(window)
                }
                Err(error) => {
                    tracing::error!("no window opened: {error:#}");
                    MainWindow::Closed
                }
            };
            shell.update(cx, |shell, _| shell.window = window);
        });
    })
    .detach();
}

impl Shell {
    fn new(#[cfg(not(target_os = "macos"))] claim: background::Claim, cx: &mut Context<Self>) -> Self {
        let settings = Settings::load();
        Self::open_account(cx);
        #[cfg(not(target_os = "macos"))]
        Self::follow_updates(cx);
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
        Self {
            page: Page::Computers,
            has_system_frame: settings.system_window_frame,
            shortcuts: watch::Sender::new(settings.shortcuts),
            recording: None,
            settings,
            account: Account::Opening,
            identity: None,
            sessions: HashMap::new(),
            has_indicator: false,
            banner: Default::default(),
            seen_guest: None,
            goodbye: None,
            choosing: None,
            #[cfg(windows)]
            system_host: crate::system_host::SystemHost::follow(cx),
            #[cfg(not(target_os = "macos"))]
            update: crate::updates::Update::Impossible,
            #[cfg(not(target_os = "macos"))]
            updater: None,
            #[cfg(not(target_os = "macos"))]
            presence: Self::stay_present(claim, cx),
            window: MainWindow::Closed,
            may_drag_window: false,
        }
    }

    /// Follows the icon beside the clock.
    #[cfg(not(target_os = "macos"))]
    fn stay_present(claim: background::Claim, cx: &mut Context<Self>) -> background::Presence {
        let (presence, mut requests) = background::Presence::new(claim);
        cx.spawn(async move |_, cx| {
            while let Some(request) = requests.recv().await {
                cx.update(|cx| match request {
                    background::Request::Open => show_main_window(cx),
                    background::Request::Dismiss => cx.global::<Main>().0.read(cx).dismiss_guests(),
                    background::Request::Quit => cx.quit(),
                });
            }
        })
        .detach();
        presence
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn has_window(&self) -> bool {
        self.window != MainWindow::Closed
    }

    /// Whether the app goes on without windows. Whoever is signed out has nothing to wait for.
    fn stays_in_background(&self) -> bool {
        // Macs have no icon yet to come back from.
        cfg!(not(target_os = "macos")) && self.settings.stays_in_background && self.online().is_some()
    }

    /// Nothing is left to say about the last guest.
    pub(crate) fn may_quit(&self, cx: &mut Context<Self>) {
        let shell = cx.entity();
        cx.defer(move |cx| quit_if_unneeded(&shell, cx));
    }

    pub(crate) fn open(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        self.choosing = None;
        self.recording = None;
        self.forget_problem();
        #[cfg(windows)]
        self.look_for_system_host();
        if let Some(fields) = self.online().and_then(|online| online.fields.as_ref())
            && page == Page::Settings
        {
            fields.security.update(cx, |security, cx| security.refresh(cx));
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
        #[cfg(not(target_os = "macos"))]
        let has_update = page == Page::Settings && self.offers_update();
        #[cfg(target_os = "macos")]
        let has_update = false;
        let label = match (has_news, has_update) {
            (true, _) => "Friends, new invitation",
            (_, true) => "Settings, new version",
            _ => page.label(),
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
            .gap(px(3.))
            .w(px(68.))
            .h(px(52.))
            .rounded(px(12.))
            .border_1()
            .border_color(transparent_black())
            .focus_visible(|button| button.border_color(theme::chalk()))
            .text_size(px(11.))
            .line_height(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme::haze())
            .map(|button| match is_open {
                true => button.bg(theme::sunrise()).text_color(theme::chalk()),
                false => button.hover(|button| button.bg(rgba(0xffffff1a)).text_color(theme::chalk())),
            })
            .on_click(cx.listener(move |shell, _, _, cx| shell.open(page, cx)))
            .child(svg().path(page.icon()).size(px(20.)).text_color(theme::chalk()))
            .child(page.label())
            .when((has_news || has_update) && !is_open, |button| {
                button.child(
                    div()
                        .absolute()
                        .top(px(6.))
                        .right(px(16.))
                        .size(px(8.))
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
            .gap(px(4.))
            .p(px(5.))
            .rounded(px(17.))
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
            Page::Files => self.files(is_roomy, window).into_any_element(),
            Page::Settings => self.settings_page(is_roomy, cx).into_any_element(),
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.is_window_empty() {
            cx.defer_in(window, |shell, window, cx| shell.fill_window(window, cx));
        }
        let width = f32::from(window.viewport_size().width);
        let wing = (width * 0.56).clamp(440., 900.);
        let is_roomy = width >= ROOMY;
        // The wing starts beside the heading and may run off the window.
        let wing_left = (width - 0.88 * wing).max(if is_roomy { 690. } else { 500. });
        let picture = match self.page {
            Page::Files => None,
            Page::Computers | Page::Friends | Page::Settings => Some(
                assets::WING
                    .show(wing, window)
                    .absolute()
                    .top(px(if self.page == Page::Settings { 90. } else { -20. }))
                    .left(px(wing_left)),
            ),
        };
        let title_bar = (!self.has_system_frame).then(|| self.title_bar(window, cx).into_any_element());
        let form = match &self.account {
            Account::SignedOut { form: Some(form), .. } => Some(form.view.clone()),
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
                .gap(px(22.))
                .p(px(10.))
                .when(!self.has_system_frame, |content| content.pt(px(2.)))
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
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .bg(theme::night())
            .font_family(theme::TEXT)
            .text_size(px(14.))
            .line_height(px(20.))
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
            .children(content)
    }
}
