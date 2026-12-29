//! The page with the account's computers.

use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::{
    Context, ElementId, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled,
    TestSupportExt, Window, div, prelude::FluentBuilder, px, rgb, rgba, svg,
};
use zestrel_protocol::Device;

use crate::account::{Online, last_seen};
use crate::controls::{
    card, card_title, field, heading, lead, main_button, note, page, picture, problem, small_button,
};
use crate::shell::{Page, Shell};
use crate::{assets, theme};

const CARD_WIDTH: f32 = 330.;

impl Shell {
    pub(crate) fn computers(
        &self,
        is_roomy: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let online = self.online();
        let devices = online.and_then(|online| online.devices.as_deref());
        let (title, text) = match devices {
            None => ("Your computers", "Looking for them…"),
            Some([]) | Some([_]) => (
                "One down, more to come",
                "Install Zestrel on another computer and sign in with the same account. It shows up here right away.",
            ),
            Some(_) => (
                "Your computers",
                "See at a glance which ones are on. Connecting to them is the next part we're building.",
            ),
        };
        let is_out_of_date = online.is_some_and(|online| devices.is_some() && !online.is_connected);
        let cards: Vec<_> = online
            .zip(devices)
            .into_iter()
            .flat_map(|(online, devices)| devices.iter().map(move |device| (online, device)))
            .map(|(online, device)| self.computer(online, device, window, cx).into_any_element())
            .collect();
        page()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(18.))
                    .pt(px(if is_roomy { 36. } else { 12. }))
                    .child(heading(title, is_roomy))
                    .child(lead(text, is_roomy))
                    .when(is_out_of_date, |top| {
                        top.child(problem("No connection to Zestrel. This list may be out of date."))
                    })
                    .children(online.and_then(|online| online.problem.clone()).map(problem)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(16.))
                    .max_w(px(2. * CARD_WIDTH + 16.))
                    .children(cards)
                    .when(devices.is_none_or(|devices| devices.len() < 3), |cards| {
                        cards.child(files_card(cx))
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
        let presence = match (online.is_connected, device.online) {
            (true, true) => "Online".to_owned(),
            (false, true) => "Was online".to_owned(),
            (_, false) => last_seen(now() - device.last_seen),
        };
        let tile = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(52.))
            .rounded(px(18.))
            .map(|tile| match is_reachable {
                true => tile.bg(theme::sunrise()),
                false => tile.bg(rgba(0xffffff1f)),
            })
            .child(
                svg()
                    .path(assets::COMPUTER_ICON)
                    .size(px(26.))
                    .text_color(if is_reachable { theme::night() } else { theme::haze() }),
            );
        let system = match is_this {
            true => format!("{}, this computer", device.system),
            false => device.system.to_string(),
        };
        let presence = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_color(theme::haze())
            .child(div().size(px(9.)).rounded_full().bg(match is_reachable {
                true => rgb(0x5cf2a5),
                false => rgb(0x77759a),
            }))
            .child(presence);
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
        let actions = div().flex().flex_wrap().gap(px(8.));
        let actions = if renaming.is_some() {
            actions
                .child(
                    small_button(id("save"), "Save")
                        .on_click(cx.listener(|shell, _, window, cx| shell.rename(window, cx)))
                        .test_support(),
                )
                .child(cancel(cx))
        } else if online.removing == Some(device.id) {
            let removed = device.id;
            actions
                .child(
                    main_button(id("remove for good"), "Remove and sign out", false)
                        .px(px(14.))
                        .py(px(5.))
                        .on_click(cx.listener(move |shell, _, window, cx| shell.remove(removed, window, cx)))
                        .test_support(),
                )
                .child(cancel(cx))
        } else {
            let (renamed, removed) = (device.clone(), device.id);
            actions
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
        card()
            .flex_none()
            .w(px(CARD_WIDTH))
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(tile)
                    .child(div().flex_1().min_w_0().child(name)),
            )
            .child(presence)
            .child(actions)
    }
}

fn files_card(cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    card()
        .id("open files")
        .role(Role::Button)
        .aria_label("Copy files")
        .tab_index(0)
        .flex_none()
        .w(px(CARD_WIDTH))
        .cursor_pointer()
        .hover(|card| card.border_color(rgba(0xffffff66)))
        .focus_visible(|card| card.border_color(theme::chalk()))
        .on_click(cx.listener(|shell, _, _, cx| shell.open(Page::Files, cx)))
        .child(picture(assets::EXCHANGE, false).mb(px(8.)))
        .child(card_title("Copy files"))
        .child(note("Send them over, or fetch them back"))
        .test_support()
}

fn now() -> i64 {
    let since_1970 = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    i64::try_from(since_1970.as_secs()).unwrap_or(i64::MAX)
}
