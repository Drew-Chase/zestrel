//! The page with the account's computers.

use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::{
    Context, Div, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, TestSupportExt, Window, div, prelude::FluentBuilder, px, rgb, rgba, svg,
};
use uuid::Uuid;
use zestrel_protocol::{Control, Device, SharedDevice};

use crate::account::{Online, last_seen};
use crate::controls::{card, card_title, field, heading, lead, note, page, problem, small_button, small_main_button};
use crate::indicator::said_of;
use crate::shell::{Page, Shell};
use crate::{assets, modes, theme};

const CARD_WIDTH: f32 = 304.;
const GAP: f32 = 12.;

impl Shell {
    pub(crate) fn computers(
        &self,
        is_roomy: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let online = self.online();
        let overview = online.and_then(|online| online.overview.as_ref());
        let devices = overview.map(|overview| overview.devices.as_slice());
        let shared = overview.map_or(&[][..], |overview| &overview.shared);
        let (title, text) = match devices {
            None => ("Your computers", "Looking for them…"),
            Some([] | [_]) if shared.is_empty() => (
                "One down, more to come",
                "Install Zestrel on another computer and sign in with the same account. It shows up here right away.",
            ),
            Some(_) => (
                "Your computers",
                "See at a glance which ones are on, and connect to those that let you in.",
            ),
        };
        let is_out_of_date = online.is_some_and(|online| devices.is_some() && !online.is_connected);
        let cards: Vec<_> = online
            .zip(devices)
            .into_iter()
            .flat_map(|(online, devices)| devices.iter().map(move |device| (online, device)))
            .map(|(online, device)| self.computer(online, device, window, cx).into_any_element())
            .collect();
        let shared_cards: Vec<_> = online
            .into_iter()
            .flat_map(|online| shared.iter().map(move |device| (online, device)))
            .map(|(online, device)| self.shared_computer(online, device, cx).into_any_element())
            .collect();
        let is_short = devices.is_none_or(|devices| devices.len() < 3) && shared.is_empty();
        let page = page().child(
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(8.))
                .pt(px(if is_roomy { 20. } else { 10. }))
                .child(heading(title, is_roomy))
                .child(lead(text, is_roomy))
                .when(is_out_of_date, |top| {
                    top.child(problem("No connection to Zestrel. This list may be out of date."))
                })
                .children(online.and_then(|online| online.problem.clone()).map(problem)),
        );
        #[cfg(target_os = "linux")]
        let page = page.children(self.permission_card(cx));
        page.child(
            div()
                .flex()
                .flex_col()
                .gap(px(GAP))
                .child(cards_of(cards).when(is_short, |cards| cards.child(files_card(window, cx))))
                .when(!shared_cards.is_empty(), |list| {
                    list.child(card_title("Shared with you").mt(px(8.)))
                        .child(cards_of(shared_cards))
                }),
        )
    }

    fn computer(
        &self,
        online: &Online,
        device: &Device,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_this = device.id == online.session.device;
        let is_reachable = device.online && online.is_connected;
        let may_connect = !is_this && is_reachable && device.accepts_sessions;
        let system = match is_this {
            true => format!("{}, this computer", device.system),
            false => device.system.to_string(),
        };
        let renaming = online.renaming.as_ref().filter(|renaming| renaming.device == device.id);
        let id = |action: &'static str| ElementId::NamedInteger(action.into(), device.id.as_u128() as u64);
        let cancel = |cx: &mut Context<Self>| {
            small_button(id("cancel"), "Cancel")
                .on_click(cx.listener(|shell, _, _, cx| shell.keep_as_is(cx)))
                .test_support()
        };
        let name = match renaming {
            Some(renaming) => field("Name", &renaming.name, |input| input, window, cx).into_any_element(),
            None => div()
                .child(card_title(device.name.clone()))
                .child(note(system))
                .into_any_element(),
        };
        let actions = div().flex().flex_wrap().gap(px(6.));
        let actions = if renaming.is_some() {
            actions
                .child(
                    small_button(id("save"), "Save")
                        .on_click(cx.listener(|shell, _, _, cx| shell.rename(cx)))
                        .test_support(),
                )
                .child(cancel(cx))
        } else if online.removing == Some(device.id) {
            let removed = device.id;
            actions
                .child(
                    small_main_button(id("remove for good"), "Remove and sign out")
                        .on_click(cx.listener(move |shell, _, _, cx| shell.remove(removed, cx)))
                        .test_support(),
                )
                .child(cancel(cx))
        } else {
            let (renamed, removed) = (device.clone(), device.id);
            actions
                .children(may_connect.then(|| self.connect_buttons(device.id, &device.name, Control::ALL, cx)))
                .child(
                    small_button(id("rename"), "Rename")
                        .aria_label(format!("Rename {}", device.name))
                        .on_click(cx.listener(move |shell, _, window, cx| shell.start_renaming(&renamed, window, cx)))
                        .test_support(),
                )
                // Signing out in the settings does the same for this computer.
                .when(!is_this, |actions| {
                    actions.child(
                        small_button(id("remove"), "Remove")
                            .aria_label(format!("Remove {}", device.name))
                            .on_click(cx.listener(move |shell, _, _, cx| shell.ask_to_remove(removed, cx)))
                            .test_support(),
                    )
                })
        };
        let friends = match device.shared_with.len() {
            0 => None,
            1 => Some("Shared with 1 friend".to_owned()),
            count => Some(format!("Shared with {count} friends")),
        };
        let guest = self.guest().filter(|_| is_this).map(|guest| {
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(said_of(guest)),
                )
                .child(
                    small_button("dismiss guests", "Disconnect")
                        .on_click(cx.listener(|shell, _, _, _| shell.dismiss_guests()))
                        .test_support(),
                )
        });
        card()
            .flex_none()
            .w(px(CARD_WIDTH))
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(tile(is_reachable))
                    .child(div().flex_1().min_w_0().child(name)),
            )
            .child(presence(online.is_connected, device.online, device.last_seen))
            .children(friends)
            .children(guest)
            .child(actions)
            .children(
                may_connect
                    .then(|| self.mode_choices(device.id, Control::ALL, cx))
                    .flatten(),
            )
    }

    /// A friend's computer. Only its owner can rename or remove it.
    fn shared_computer(
        &self,
        online: &Online,
        device: &SharedDevice,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_reachable = device.online && online.is_connected;
        let may_connect = is_reachable && device.accepts_sessions;
        let buttons = may_connect.then(|| {
            let buttons = self.connect_buttons(device.id, &device.name, device.control, cx);
            div().flex().child(buttons)
        });
        card()
            .flex_none()
            .w(px(CARD_WIDTH))
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(tile(is_reachable))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(card_title(device.name.clone()))
                            .child(note(device.owner.clone()).truncate()),
                    ),
            )
            .child(presence(online.is_connected, device.online, device.last_seen))
            .children(buttons)
            .children(
                may_connect
                    .then(|| self.mode_choices(device.id, device.control, cx))
                    .flatten(),
            )
    }

    /// Connects, and next to it opens what to use there.
    fn connect_buttons(&self, device: Uuid, name: &str, limit: Control, cx: &mut Context<Self>) -> Div {
        let id = |action: &'static str| ElementId::NamedInteger(action.into(), device.as_u128() as u64);
        let mode = self.settings.mode(device).and(limit);
        let label = match (mode.mouse, mode.keyboard) {
            (true, true) => "Connect",
            (true, false) => "Connect, mouse only",
            (false, true) => "Connect, keyboard only",
            (false, false) => "Connect, view only",
        };
        let (opened, name) = (Some((device, None)), name.to_owned());
        let is_open = self.choosing == opened;
        let connect = small_main_button(id("connect"), label)
            .aria_label(format!("{label} to {name}"))
            .on_click(cx.listener(move |shell, _, _, cx| shell.connect(device, name.clone(), cx)))
            .test_support();
        // Who may only watch has nothing to choose.
        let opener = (limit != Control::NOTHING).then(|| {
            modes::opener(id("mode"), "", is_open)
                .aria_label("What to use there")
                .px(px(6.))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.choosing = opened.filter(|_| !is_open);
                    cx.notify();
                }))
                .test_support()
        });
        div().flex().gap(px(4.)).child(connect).children(opener)
    }

    fn mode_choices(&self, device: Uuid, limit: Control, cx: &mut Context<Self>) -> Option<Div> {
        if self.choosing != Some((device, None)) {
            return None;
        }
        let shell = cx.weak_entity();
        let choose = move |mode, _: &mut Window, cx: &mut gpui_kit::App| {
            shell
                .update(cx, |shell, cx| {
                    shell.settings.set_mode(device, mode);
                    shell.choosing = None;
                    shell.save_settings(cx);
                    cx.notify();
                })
                .ok();
        };
        let choices = modes::choices(device, self.settings.mode(device).and(limit), limit, choose);
        Some(div().flex().flex_wrap().gap(px(6.)).children(choices))
    }
}

fn cards_of<T: IntoElement>(cards: Vec<T>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap(px(GAP))
        .max_w(px(2. * CARD_WIDTH + GAP))
        .children(cards)
}

fn tile(is_reachable: bool) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(40.))
        .rounded(px(12.))
        .map(|tile| match is_reachable {
            true => tile.bg(theme::sunrise()),
            false => tile.bg(rgba(0xffffff1f)),
        })
        .child(
            svg()
                .path(assets::COMPUTER_ICON)
                .size(px(20.))
                .text_color(if is_reachable { theme::chalk() } else { theme::haze() }),
        )
}

fn presence(is_connected: bool, is_online: bool, last_seen_at: i64) -> Div {
    let text = match (is_connected, is_online) {
        (true, true) => "Online".to_owned(),
        (false, true) => "Was online".to_owned(),
        (_, false) => last_seen(now() - last_seen_at),
    };
    div()
        .flex()
        .items_center()
        .gap(px(7.))
        .text_size(px(13.))
        .line_height(px(18.))
        .text_color(theme::haze())
        .child(div().size(px(7.)).rounded_full().bg(match is_connected && is_online {
            true => rgb(0x5cf2a5),
            false => rgb(0x77759a),
        }))
        .child(text)
}

fn files_card(window: &Window, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    card()
        .id("open files")
        .role(Role::Button)
        .aria_label("Copy files")
        .tab_index(0)
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(14.))
        .w(px(CARD_WIDTH))
        .cursor_pointer()
        .hover(|card| card.border_color(rgba(0xffffff66)))
        .focus_visible(|card| card.border_color(theme::chalk()))
        .on_click(cx.listener(|shell, _, _, cx| shell.open(Page::Files, cx)))
        .child(assets::EXCHANGE.show(112., window).flex_none())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(card_title("Copy files"))
                .child(note("Send them over, or fetch them back")),
        )
        .test_support()
}

fn now() -> i64 {
    let since_1970 = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    i64::try_from(since_1970.as_secs()).unwrap_or(i64::MAX)
}
