//! Tells whoever sits at this computer that someone is connected to it, above all other windows. It can be made small, or
//! closed until the next guest. The icon beside the clock says it all the time.

use gpui_kit::assets::IconName;
use gpui_kit::{
    App, AppContext, Bounds, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, Render,
    Role, SharedString, Size, Stateful, StatefulInteractiveElement, Styled, Subscription, TestSupportExt, WeakEntity,
    Window, WindowBounds, WindowControlArea, WindowKind, WindowOptions, div, point, px, rgb, rgba, size, svg,
};
use zestrel_brand::APP_ID;
use zestrel_session::Guest;

use crate::assets::FRIENDS_ICON;
use crate::controls::small_button;
use crate::shell::Shell;
use crate::theme;

const SIZE: Size<Pixels> = size(px(430.), px(58.));
const SMALL_SIZE: Size<Pixels> = size(px(64.), px(30.));
/// To the corner of the screen.
const DISTANCE: Pixels = px(16.);

/// How the banner of the current guest looks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Banner {
    #[default]
    Full,
    Small,
    Closed,
}

pub struct Indicator {
    is_small: bool,
    shell: WeakEntity<Shell>,
    _changes: Subscription,
}

impl Shell {
    /// Shows the indicator while somebody is connected.
    pub(crate) fn indicate(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_os = "macos"))]
        self.presence.describe(self.guest().map(said_of).as_deref());
        if self.guest().is_none() {
            if std::mem::take(&mut self.banner) == Banner::Closed {
                #[cfg(windows)]
                self.system_host.shows(false);
                self.may_quit(cx);
            }
            return;
        }
        if self.has_indicator || self.banner == Banner::Closed {
            return;
        }
        let is_small = self.banner == Banner::Small;
        self.has_indicator = true;
        let shell = cx.entity();
        let options = options(is_small, cx);
        // Not through the kit, which puts a frame with a shadow around every window.
        let opening = cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                let changes = cx.observe_in(&shell, window, |_, shell, window, cx| {
                    if shell.read(cx).guest().is_none() {
                        close(&shell.downgrade(), window, cx);
                    }
                    cx.notify();
                });
                if shell.read(cx).guest().is_none() {
                    // They left before this window was there.
                    let shell = shell.downgrade();
                    window.defer(cx, move |window, cx| close(&shell, window, cx));
                }
                Indicator {
                    is_small,
                    shell: shell.downgrade(),
                    _changes: changes,
                }
            })
        });
        cx.spawn(async move |this, cx| {
            let opened = opening.await;
            #[cfg(windows)]
            if opened.is_ok() {
                // It may have closed again already.
                this.update(cx, |shell, _| shell.system_host.shows(shell.is_guest_known()))
                    .ok();
            }
            if let Err(error) = opened {
                tracing::error!("nobody sees that someone is connected: {error:#}");
                this.update(cx, |shell, _| {
                    shell.has_indicator = false;
                    // Watching in secret is not an option.
                    shell.dismiss_guests();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Whether the user sees the banner, or chose not to.
    #[cfg(windows)]
    fn is_guest_known(&self) -> bool {
        self.has_indicator || (self.guest().is_some() && self.banner == Banner::Closed)
    }

    /// Shows the banner of the current guest in another way.
    fn change_banner(&mut self, banner: Banner, window: &mut Window, cx: &mut Context<Self>) {
        self.banner = banner;
        self.has_indicator = false;
        window.remove_window();
        self.indicate(cx);
    }

    /// Who is connected to this computer. There is only ever one.
    pub(crate) fn guest(&self) -> Option<&Guest> {
        let guest = self.online().and_then(|online| online.guests.first());
        #[cfg(windows)]
        let guest = guest.or(self.system_host.guests.first());
        guest
    }

    pub(crate) fn dismiss_guests(&self) {
        if let Some(online) = self.online() {
            online.line.dismiss_everyone();
        }
        #[cfg(windows)]
        self.system_host.dismiss_everyone();
    }
}

fn close(shell: &WeakEntity<Shell>, window: &mut Window, cx: &mut App) {
    shell
        .update(cx, |shell, _| {
            shell.has_indicator = false;
            #[cfg(windows)]
            shell.system_host.shows(false);
        })
        .ok();
    window.remove_window();
}

fn options(is_small: bool, cx: &App) -> WindowOptions {
    let size = if is_small { SMALL_SIZE } else { SIZE };
    let screen = cx.primary_display().map(|display| display.visible_bounds());
    let corner = screen.map_or(point(px(0.), px(0.)), |screen| {
        screen.bottom_right() - point(size.width + DISTANCE, size.height + DISTANCE)
    });
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(corner, size))),
        kind: kind(),
        titlebar: None,
        focus: false,
        is_resizable: false,
        is_minimizable: false,
        app_id: Some(APP_ID.to_owned()),
        ..WindowOptions::default()
    }
}

/// Wayland doesn't let windows choose their place, or stay above others. Panels and the like can.
#[cfg(target_os = "linux")]
fn kind() -> WindowKind {
    use gpui_kit::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};

    if std::env::var_os("WAYLAND_DISPLAY").is_none_or(|name| name.is_empty()) {
        return WindowKind::PopUp;
    }
    WindowKind::LayerShell(LayerShellOptions {
        namespace: "zestrel-indicator".to_owned(),
        layer: Layer::Overlay,
        anchor: Anchor::BOTTOM | Anchor::RIGHT,
        margin: Some((px(0.), DISTANCE, DISTANCE, px(0.))),
        keyboard_interactivity: KeyboardInteractivity::None,
        ..Default::default()
    })
}

#[cfg(not(target_os = "linux"))]
fn kind() -> WindowKind {
    WindowKind::PopUp
}

pub fn said_of(guest: &Guest) -> String {
    format!("{} is connected", guest.name)
}

impl Indicator {
    fn change(&mut self, banner: Banner, window: &mut Window, cx: &mut Context<Self>) {
        self.shell
            .update(cx, |shell, cx| shell.change_banner(banner, window, cx))
            .ok();
    }
}

fn icon_button(label: &'static str, icon: IconName) -> Stateful<Div> {
    div()
        .id(label)
        .role(Role::Button)
        .aria_label(label)
        .flex()
        .items_center()
        .justify_center()
        .size(px(26.))
        .rounded_full()
        .cursor_pointer()
        .hover(|button| button.bg(rgba(0xffffff1f)))
        .child(svg().path(icon.path()).size(px(12.)).text_color(theme::haze()))
}

impl Render for Indicator {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = self.shell.upgrade();
        let shell = shell.as_ref().map(|shell| shell.read(cx));
        let guest = shell.and_then(Shell::guest);
        let is_own = shell
            .and_then(Shell::online)
            .is_some_and(|online| guest.is_some_and(|guest| guest.owner == online.session.account.email));
        let title: SharedString = guest.map(said_of).unwrap_or_default().into();
        let owner: SharedString = match guest {
            Some(guest) if !is_own => guest.owner.clone().into(),
            _ => "One of your computers".into(),
        };
        let disconnect = small_button("disconnect", "Disconnect")
            .on_click(cx.listener(|this, _, _, cx| {
                this.shell.update(cx, |shell, _| shell.dismiss_guests()).ok();
            }))
            .test_support();
        if self.is_small {
            return div()
                .id("indicator")
                .role(Role::Button)
                .aria_label(title)
                .flex()
                .size_full()
                .items_center()
                .gap(px(8.))
                .bg(theme::night())
                .cursor_pointer()
                .child(div().flex_none().w(px(4.)).h_full().bg(theme::sunrise()))
                .child(div().flex_none().size(px(8.)).rounded_full().bg(rgb(0x5cf2a5)))
                .child(svg().path(FRIENDS_ICON).size(px(18.)).text_color(theme::chalk()))
                .on_click(cx.listener(|this, _, window, cx| this.change(Banner::Full, window, cx)))
                .test_support();
        }
        let words = div()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_center()
            .gap(px(10.))
            .pl(px(14.))
            // It may lie on something that matters.
            .window_control_area(WindowControlArea::Drag)
            .child(div().flex_none().size(px(8.)).rounded_full().bg(rgb(0x5cf2a5)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(title))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(theme::haze())
                            .truncate()
                            .child(owner),
                    ),
            );
        div()
            .id("indicator")
            .flex()
            .size_full()
            .items_center()
            .gap(px(10.))
            .pr(px(12.))
            .bg(theme::night())
            .font_family(theme::TEXT)
            .text_size(px(14.))
            .line_height(px(19.))
            .text_color(theme::chalk())
            .child(div().flex_none().w(px(4.)).h_full().bg(theme::sunrise()))
            .child(words)
            .child(disconnect)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .child(
                        icon_button("Make small", IconName::WindowMinimize)
                            .on_click(cx.listener(|this, _, window, cx| this.change(Banner::Small, window, cx))),
                    )
                    .child(
                        icon_button("Hide", IconName::WindowClose)
                            .on_click(cx.listener(|this, _, window, cx| this.change(Banner::Closed, window, cx))),
                    ),
            )
            .test_support()
    }
}
