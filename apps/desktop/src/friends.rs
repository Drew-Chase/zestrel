//! The page with friends, invitations, and which computers each friend may use.

use gpui_kit::component::input::InputContentType;
use gpui_kit::{
    Context, Div, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, TestSupportExt, Toggled, Window, div, prelude::FluentBuilder, px, rgba,
};
use uuid::Uuid;
use zestrel_protocol::{Friend, FriendRequest};

use crate::account::Online;
use crate::controls::{card, field, heading, lead, main_button, note, page, problem, small_button};
use crate::shell::Shell;
use crate::theme;

const WIDTH: f32 = 580.;

impl Shell {
    pub(crate) fn friends(&self, is_roomy: bool, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let online = self.online();
        let overview = online.and_then(|online| online.overview.as_ref());
        let invite = online.map(|online| {
            let email = field(
                "Friend's email",
                &online.invited,
                |input| input.content_type(InputContentType::EmailAddress),
                window,
                cx,
            );
            div()
                .flex()
                .items_center()
                .gap(px(12.))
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
            .map(|(online, friend)| friend_card(online, friend, cx).into_any_element())
            .collect();
        let sent = overview.into_iter().flat_map(|overview| &overview.sent);
        let sent: Vec<_> = sent.map(|request| sent_card(request, cx)).collect();
        page()
            .gap(px(18.))
            .pt(px(if is_roomy { 36. } else { 12. }))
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
                        div()
                            .text_size(px(17.))
                            .line_height(px(24.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(email.to_owned()),
                    )
                    .child(note(text)),
            )
            .child(buttons.flex().flex_none().gap(px(8.))),
    )
}

fn received_card(request: &FriendRequest, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let id = request.id;
    let buttons = div()
        .child(
            main_button(named("accept", id), "Accept", false)
                .px(px(14.))
                .py(px(5.))
                .on_click(cx.listener(move |shell, _, window, cx| shell.accept(id, window, cx)))
                .test_support(),
        )
        .child(
            small_button(named("decline", id), "Decline")
                .on_click(cx.listener(move |shell, _, window, cx| shell.dismiss(id, window, cx)))
                .test_support(),
        );
    row(&request.email, "Wants to be your friend", buttons)
}

fn sent_card(request: &FriendRequest, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let id = request.id;
    let button = small_button(named("take back", id), "Take back")
        .on_click(cx.listener(move |shell, _, window, cx| shell.dismiss(id, window, cx)))
        .test_support();
    row(&request.email, "Waiting for an answer", div().child(button))
}

fn friend_card(online: &Online, friend: &Friend, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let id = friend.id;
    let buttons = match online.removing == Some(id) {
        true => div()
            .child(
                main_button(named("unfriend for good", id), "Remove friend", false)
                    .px(px(14.))
                    .py(px(5.))
                    .on_click(cx.listener(move |shell, _, window, cx| shell.unfriend(id, window, cx)))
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
    let shares = devices.map(|device| {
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
            .gap(px(8.))
            .min_w_0()
            .max_w_full()
            .px(px(14.))
            .py(px(5.))
            .rounded_full()
            .border_2()
            .cursor_pointer()
            .map(|pill| match is_shared {
                true => pill.border_color(theme::volt()).bg(theme::volt()),
                false => pill.border_color(theme::outline()).text_color(theme::haze()),
            })
            .hover(|pill| pill.border_color(rgba(0xffffff66)))
            .focus_visible(|pill| pill.border_color(theme::chalk()))
            .on_click(cx.listener(move |shell, _, window, cx| shell.share(shared, id, !is_shared, window, cx)))
            .child(
                div()
                    .flex_none()
                    .size(px(9.))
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
        .gap(px(8.))
        .children(shares.collect::<Vec<_>>());
    row(&friend.email, "May use the computers you switch on:", buttons)
        .gap(px(14.))
        .child(shares)
}

fn named(action: &'static str, id: Uuid) -> ElementId {
    ElementId::Name(format!("{action} {id}").into())
}
