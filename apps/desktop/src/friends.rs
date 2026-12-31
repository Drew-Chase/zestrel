//! The page with friends, invitations, and which computers each friend may use.

use gpui_kit::component::input::InputContentType;
use gpui_kit::{
    App, Context, Div, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, TestSupportExt, Toggled, Window, div, prelude::FluentBuilder, px, rgba,
};
use uuid::Uuid;
use zestrel_protocol::{Control, Device, Friend, FriendRequest};

use crate::account::Online;
use crate::controls::{card, field, heading, lead, main_button, note, page, problem, small_button, small_main_button};
use crate::shell::Shell;
use crate::{modes, theme};

const WIDTH: f32 = 540.;

impl Shell {
    pub(crate) fn friends(&self, is_roomy: bool, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let online = self.online();
        let overview = online.and_then(|online| online.overview.as_ref());
        let invite = online.and_then(|online| online.fields.as_ref()).map(|fields| {
            let email = field(
                "Friend's email",
                &fields.invited,
                |input| input.content_type(InputContentType::EmailAddress),
                window,
                cx,
            );
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .w_full()
                .max_w(px(WIDTH))
                .child(div().flex_1().min_w_0().child(email))
                .child(
                    main_button("invite", "Invite", false)
                        .on_click(cx.listener(|shell, _, window, cx| shell.invite(window, cx)))
                        .test_support(),
                )
        });
        let received = overview.into_iter().flat_map(|overview| &overview.received);
        let received: Vec<_> = received.map(|request| received_card(request, cx)).collect();
        let friends = overview.into_iter().flat_map(|overview| &overview.friends);
        let friends: Vec<_> = online
            .into_iter()
            .flat_map(|online| friends.clone().map(move |friend| (online, friend)))
            .map(|(online, friend)| self.friend_card(online, friend, cx).into_any_element())
            .collect();
        let sent = overview.into_iter().flat_map(|overview| &overview.sent);
        let sent: Vec<_> = sent.map(|request| sent_card(request, cx)).collect();
        page()
            .gap(px(12.))
            .pt(px(if is_roomy { 20. } else { 10. }))
            .child(heading("Share with friends", is_roomy))
            .child(lead(
                "Pick which of your computers each friend may use. They see nothing until you do.",
                is_roomy,
            ))
            .children(invite)
            .children(online.and_then(|online| online.problem.clone()).map(problem))
            .children(received)
            .children(friends)
            .children(sent)
    }
}

/// A card with an address on the left and buttons on the right.
fn row(email: &str, text: &'static str, buttons: Div) -> Div {
    card().flex_none().w_full().max_w(px(WIDTH)).child(
        div()
            .flex()
            .items_center()
            .gap(px(16.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        // In full, because it is all there is to tell who this is.
                        div().font_weight(FontWeight::SEMIBOLD).child(email.to_owned()),
                    )
                    .child(note(text)),
            )
            .child(buttons.flex().flex_none().gap(px(6.))),
    )
}

fn received_card(request: &FriendRequest, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let id = request.id;
    let buttons = div()
        .child(
            small_main_button(named("accept", id), "Accept")
                .on_click(cx.listener(move |shell, _, _, cx| shell.accept(id, cx)))
                .test_support(),
        )
        .child(
            small_button(named("decline", id), "Decline")
                .on_click(cx.listener(move |shell, _, _, cx| shell.dismiss(id, cx)))
                .test_support(),
        );
    row(&request.email, "Wants to be your friend", buttons)
}

fn sent_card(request: &FriendRequest, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let id = request.id;
    let button = small_button(named("take back", id), "Take back")
        .on_click(cx.listener(move |shell, _, _, cx| shell.dismiss(id, cx)))
        .test_support();
    row(&request.email, "Waiting for an answer", div().child(button))
}

impl Shell {
    fn friend_card(&self, online: &Online, friend: &Friend, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
        let id = friend.id;
        let buttons = match online.removing == Some(id) {
            true => div()
                .child(
                    small_main_button(named("unfriend for good", id), "Remove friend")
                        .on_click(cx.listener(move |shell, _, _, cx| shell.unfriend(id, cx)))
                        .test_support(),
                )
                .child(
                    small_button(named("cancel", id), "Cancel")
                        .on_click(cx.listener(|shell, _, _, cx| shell.keep_as_is(cx)))
                        .test_support(),
                ),
            false => div().child(
                small_button(named("unfriend", id), "Remove")
                    .aria_label(format!("Remove {}", friend.email))
                    .on_click(cx.listener(move |shell, _, _, cx| shell.ask_to_remove(id, cx)))
                    .test_support(),
            ),
        };
        let devices = online.overview.iter().flat_map(|overview| &overview.devices);
        let limits = devices.clone().filter(|device| device.shared_with.contains(&id));
        let limits: Vec<_> = limits.map(|device| self.limit(device, friend, cx)).collect();
        let shares =
            devices.map(|device| {
                let is_shared = device.shared_with.contains(&id);
                let shared = device.id;
                div()
                    .id(ElementId::Name(format!("share {shared} {id}").into()))
                    .role(Role::Switch)
                    .aria_label(format!("Share {} with {}", device.name, friend.email))
                    .aria_toggled(if is_shared { Toggled::True } else { Toggled::False })
                    .tab_index(0)
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .min_w_0()
                    .max_w_full()
                    .px(px(11.))
                    .py(px(3.))
                    .rounded_full()
                    .border_1()
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .cursor_pointer()
                    .map(|pill| match is_shared {
                        true => pill.border_color(theme::volt()).bg(theme::volt()),
                        false => pill.border_color(theme::outline()).text_color(theme::haze()),
                    })
                    .hover(|pill| pill.border_color(rgba(0xffffff66)))
                    .focus_visible(|pill| pill.border_color(theme::chalk()))
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.share(shared, id, (!is_shared).then_some(Control::ALL), cx)
                    }))
                    .child(
                        div()
                            .flex_none()
                            .size(px(7.))
                            .rounded_full()
                            .map(|dot| match is_shared {
                                true => dot.bg(theme::chalk()),
                                false => dot.border_1().border_color(theme::haze()),
                            }),
                    )
                    .child(div().truncate().child(device.name.clone()))
                    .test_support()
            });
        let shares = div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .children(shares.collect::<Vec<_>>());
        row(&friend.email, "May use the computers you switch on:", buttons)
            .gap(px(10.))
            .child(shares)
            .children(limits)
    }

    /// What a friend may use on one computer.
    fn limit(&self, device: &Device, friend: &Friend, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
        let (device_id, friend_id) = (device.id, friend.id);
        let limit = device.limits.iter().find(|limit| limit.friend == friend_id);
        let control = limit.map_or(Control::ALL, |limit| limit.control);
        let opened = Some((device_id, Some(friend_id)));
        let is_open = self.choosing == opened;
        let shell = cx.weak_entity();
        let choose = move |control, _: &mut Window, cx: &mut App| {
            shell
                .update(cx, |shell, cx| {
                    shell.choosing = None;
                    shell.share(device_id, friend_id, Some(control), cx);
                })
                .ok();
        };
        let choices = is_open.then(|| {
            let choices = modes::choices(format!("{device_id} {friend_id}"), control, Control::ALL, choose);
            div().flex().flex_wrap().gap(px(6.)).children(choices)
        });
        let label = modes::name(control);
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(note(format!("On {}:", device.name)).mt_0().min_w_0().truncate())
                    .child(
                        modes::opener(
                            ElementId::Name(format!("limit {device_id} {friend_id}").into()),
                            label,
                            is_open,
                        )
                        .aria_label(format!("What {} may use on {}: {label}", friend.email, device.name))
                        .px(px(10.))
                        .py(px(2.))
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            shell.choosing = opened.filter(|_| !is_open);
                            cx.notify();
                        }))
                        .test_support(),
                    ),
            )
            .children(choices)
    }
}

fn named(action: &'static str, id: Uuid) -> ElementId {
    ElementId::Name(format!("{action} {id}").into())
}
