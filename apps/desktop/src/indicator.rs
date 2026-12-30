//! Tells whoever sits at this computer that someone is connected to it, above all other windows.

use gpui_kit::{
    App, AppContext, Bounds, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, Render,
    SharedString, Size, StatefulInteractiveElement, Styled, Subscription, TestSupportExt, WeakEntity, Window,
    WindowBounds, WindowControlArea, WindowKind, WindowOptions, div, point, px, rgb, size,
};
use zestrel_brand::APP_ID;
use zestrel_session::Guest;

use crate::controls::small_button;
use crate::shell::Shell;
use crate::theme;

const SIZE: Size<Pixels> = size(px(400.), px(76.));
/// To the corner of the screen.
const DISTANCE: Pixels = px(16.);

pub struct Indicator {
    shell: WeakEntity<Shell>,
    _changes: Subscription,
}

impl Shell {
    /// Shows the indicator while somebody is connected.
    pub(crate) fn indicate(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_os = "macos"))]
        self.presence.describe(self.guest().map(said_of).as_deref());
        if self.guest().is_none() || self.has_indicator {
            return;
        }
        self.has_indicator = true;
        let shell = cx.entity();
        let options = options(cx);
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
                this.update(cx, |shell, _| shell.system_host.shows(shell.has_indicator))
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

fn options(cx: &App) -> WindowOptions {
    let screen = cx.primary_display().map(|display| display.visible_bounds());
    let corner = screen.map_or(point(px(0.), px(0.)), |screen| {
        screen.bottom_right() - point(SIZE.width + DISTANCE, SIZE.height + DISTANCE)
    });
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(corner, SIZE))),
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
        let words = div()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_center()
            .gap(px(14.))
            .pl(px(18.))
            // It may lie on something that matters.
            .window_control_area(WindowControlArea::Drag)
            .child(div().flex_none().size(px(10.)).rounded_full().bg(rgb(0x5cf2a5)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(title))
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(18.))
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
            .gap(px(12.))
            .pr(px(16.))
            .bg(theme::night())
            .font_family(theme::TEXT)
            .text_size(px(15.))
            .line_height(px(21.))
            .text_color(theme::chalk())
            .child(div().flex_none().w(px(6.)).h_full().bg(theme::sunrise()))
            .child(words)
            .child(disconnect)
    }
}
