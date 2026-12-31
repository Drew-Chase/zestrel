//! Tells whoever sits at this computer that someone is connected to it, above all other windows, and when they have left.
//! It can be pushed to the edge of the screen, or closed until the next guest. The icon beside the clock says it all the
//! time.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::{
    App, AppContext, Bounds, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, Render,
    Rgba, Role, SharedString, Size, Stateful, StatefulInteractiveElement, Styled, Subscription, Svg, Task,
    TestSupportExt, WeakEntity, Window, WindowBounds, WindowControlArea, WindowKind, WindowOptions, div, point,
    prelude::FluentBuilder, px, rgb, rgba, size, svg,
};
use zestrel_brand::APP_ID;
use zestrel_session::Guest;

use crate::assets::FRIENDS_ICON;
use crate::controls::small_button;
use crate::shell::Shell;
use crate::theme;

const SIZE: Size<Pixels> = size(px(430.), px(58.));
const SMALL_SIZE: Size<Pixels> = size(px(78.), px(34.));
/// To the corner of the screen.
const DISTANCE: Pixels = px(16.);
/// How long a goodbye stays.
const GOODBYE: Duration = Duration::from_secs(6);

/// How the banner of the current guest looks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Banner {
    #[default]
    Full,
    /// A tab at the edge of the screen.
    Small,
    Closed,
}

/// Says that a guest has left.
pub struct Goodbye {
    guest: Guest,
    _end: Task<()>,
}

pub struct Indicator {
    is_small: bool,
    shell: WeakEntity<Shell>,
    _changes: Subscription,
}

impl Shell {
    /// Shows the indicator while somebody is connected, and for a moment after that.
    pub(crate) fn indicate(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_os = "macos"))]
        self.presence.describe(self.guest().map(said_of).as_deref());
        let guest = self.guest().cloned();
        let last = std::mem::replace(&mut self.seen_guest, guest);
        if self.seen_guest.is_some() {
            self.goodbye = None;
        } else if let Some(last) = last {
            // Also for those who had hidden the banner.
            self.banner = Banner::Full;
            self.say_goodbye(last, cx);
        }
        if self.has_indicator {
            #[cfg(windows)]
            self.system_host.shows(self.is_guest_known());
            return;
        }
        if !self.needs_banner() || self.banner == Banner::Closed {
            return;
        }
        let is_small = self.banner == Banner::Small;
        self.has_indicator = true;
        let shell = cx.entity();
        let options = options(is_small, cx);
        // Not through the kit, which puts a frame with a shadow around every window.
        let opening = cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                let changes = cx.observe_in(&shell, window, |this: &mut Indicator, shell, window, cx| {
                    let (is_needed, banner) = (shell.read(cx).needs_banner(), shell.read(cx).banner);
                    if !is_needed {
                        close(&shell.downgrade(), window, cx);
                    } else if this.is_small && banner == Banner::Full {
                        // A goodbye needs more room.
                        this.change(banner, window, cx);
                    }
                    cx.notify();
                });
                if !shell.read(cx).needs_banner() {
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
                    #[cfg(windows)]
                    shell.system_host.shows(false);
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
        self.guest().is_some() && (self.has_indicator || self.banner == Banner::Closed)
    }

    /// Whether there is something to tell about guests.
    pub(crate) fn needs_banner(&self) -> bool {
        self.guest().is_some() || self.goodbye.is_some()
    }

    fn say_goodbye(&mut self, guest: Guest, cx: &mut Context<Self>) {
        let _end = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(GOODBYE).await;
            this.update(cx, Self::end_goodbye).ok();
        });
        self.goodbye = Some(Goodbye { guest, _end });
        cx.notify();
    }

    fn end_goodbye(&mut self, cx: &mut Context<Self>) {
        self.goodbye = None;
        cx.notify();
        self.may_quit(cx);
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
    let right = if is_small { px(0.) } else { DISTANCE };
    let corner = screen.map_or(point(px(0.), px(0.)), |screen| {
        screen.bottom_right() - point(size.width + right, size.height + DISTANCE)
    });
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(corner, size))),
        kind: kind(right),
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
fn kind(right: Pixels) -> WindowKind {
    use gpui_kit::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};

    if std::env::var_os("WAYLAND_DISPLAY").is_none_or(|name| name.is_empty()) {
        return WindowKind::PopUp;
    }
    WindowKind::LayerShell(LayerShellOptions {
        namespace: "zestrel-indicator".to_owned(),
        layer: Layer::Overlay,
        anchor: Anchor::BOTTOM | Anchor::RIGHT,
        margin: Some((px(0.), right, DISTANCE, px(0.))),
        keyboard_interactivity: KeyboardInteractivity::None,
        ..Default::default()
    })
}

#[cfg(not(target_os = "linux"))]
fn kind(_: Pixels) -> WindowKind {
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

fn icon(name: IconName, size: Pixels, color: Rgba) -> Svg {
    svg().path(name.path()).flex_none().size(size).text_color(color)
}

/// Where the banner goes, or comes from.
fn arrow(name: IconName) -> Svg {
    icon(name, px(18.), theme::chalk())
}

fn button(label: &'static str, icon: Svg) -> Stateful<Div> {
    div()
        .id(label)
        .role(Role::Button)
        .aria_label(label)
        .flex()
        .items_center()
        .justify_center()
        .flex_none()
        .size(px(26.))
        .rounded_full()
        .cursor_pointer()
        .hover(|button| button.bg(rgba(0xffffff1f)))
        .child(icon)
}

impl Render for Indicator {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = self.shell.upgrade();
        let shell = shell.as_ref().map(|shell| shell.read(cx));
        let guest = shell.and_then(Shell::guest);
        let last = shell
            .and_then(|shell| shell.goodbye.as_ref())
            .filter(|_| guest.is_none());
        let is_over = last.is_some();
        let is_own = shell
            .and_then(Shell::online)
            .is_some_and(|online| guest.is_some_and(|guest| guest.owner == online.session.account.email));
        let title: SharedString = match last {
            Some(last) => format!("{} has disconnected", last.guest.name).into(),
            None => guest.map(said_of).unwrap_or_default().into(),
        };
        let owner: SharedString = match guest {
            _ if is_over => "Nobody is connected any more".into(),
            Some(guest) if !is_own => guest.owner.clone().into(),
            _ => "One of your computers".into(),
        };
        let light = if is_over { theme::haze() } else { rgb(0x5cf2a5) };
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
                .gap(px(7.))
                .bg(theme::night())
                .cursor_pointer()
                .child(div().flex_none().w(px(4.)).h_full().bg(theme::sunrise()))
                .child(arrow(IconName::ChevronLeft))
                .child(div().flex_none().size(px(8.)).rounded_full().bg(light))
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
            // It may lie on something that matters.
            .window_control_area(WindowControlArea::Drag)
            .child(div().flex_none().size(px(8.)).rounded_full().bg(light))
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
            .when(!is_over, |banner| {
                banner.child(
                    button("Push to the edge", arrow(IconName::ChevronRight))
                        .on_click(cx.listener(|this, _, window, cx| this.change(Banner::Small, window, cx))),
                )
            })
            .child(words)
            .when(!is_over, |banner| banner.child(disconnect))
            .child(
                button("Hide", icon(IconName::WindowClose, px(12.), theme::haze())).on_click(cx.listener(
                    move |this, _, window, cx| match is_over {
                        true => drop(this.shell.update(cx, Shell::end_goodbye)),
                        false => this.change(Banner::Closed, window, cx),
                    },
                )),
            )
            .test_support()
    }
}
