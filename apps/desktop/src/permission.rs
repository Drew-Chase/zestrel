//! KDE shows the screen to other programs only after the user has approved it once, in a window of KDE itself.

use gpui_kit::{Context, IntoElement, ParentElement, StatefulInteractiveElement, Styled, TestSupportExt, div, px};

use crate::controls::{card, card_title, note, small_main_button};
use crate::shell::Shell;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// Also on desktops that don't ask.
    Given,
    Missing,
    /// KDE's window is open.
    Asked,
    /// The user said no, or didn't let KDE remember it.
    Refused,
}

impl Shell {
    /// Only there while others can't connect because of it.
    pub(crate) fn permission_card(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let permission = self.online()?.permission;
        let text = match permission {
            Permission::Given => return None,
            Permission::Missing => {
                "KDE asks you once whether Zestrel may show your screen and use mouse and keyboard. Until then, \
                 others can't connect to this computer"
            }
            Permission::Asked => "Press Approve in KDE's window, and leave its box ticked",
            Permission::Refused => {
                "KDE didn't allow it. Try again, press Approve, and leave the box ticked, or it would ask every time"
            }
        };
        let button = (permission != Permission::Asked).then(|| {
            small_main_button("allow in KDE", "Allow in KDE")
                .on_click(cx.listener(|shell, _, _, cx| shell.ask_permission(cx)))
                .test_support()
        });
        Some(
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
                        .child(card_title("Let KDE share this screen"))
                        .child(note(text)),
                )
                .children(button),
        )
    }

    fn ask_permission(&mut self, cx: &mut Context<Self>) {
        if let Some(online) = self.online_mut() {
            online.permission = Permission::Asked;
            online.line.ask_permission();
        }
        cx.notify();
    }
}
