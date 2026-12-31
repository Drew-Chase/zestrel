//! What someone uses of another computer, in words and as buttons.

use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::{
    AnyElement, App, Div, ElementId, IntoElement, ParentElement, SharedString, Stateful, StatefulInteractiveElement,
    Styled, TestSupportExt, Window, div, prelude::FluentBuilder, px,
};
use zestrel_protocol::Control;

use crate::controls::small_button;
use crate::theme;

pub const ALL: [Control; 4] = [
    Control::ALL,
    Control {
        mouse: true,
        keyboard: false,
    },
    Control {
        mouse: false,
        keyboard: true,
    },
    Control::NOTHING,
];

pub fn name(control: Control) -> &'static str {
    match (control.mouse, control.keyboard) {
        (true, true) => "Mouse and keyboard",
        (true, false) => "Mouse only",
        (false, true) => "Keyboard only",
        (false, false) => "View only",
    }
}

/// One button for each choice within `limit`.
pub fn choices(
    id: impl std::fmt::Display,
    current: Control,
    limit: Control,
    choose: impl Fn(Control, &mut Window, &mut App) + Clone + 'static,
) -> impl Iterator<Item = AnyElement> {
    let id = id.to_string();
    let possible = ALL.into_iter().filter(move |control| control.and(limit) == *control);
    possible.map(move |control| {
        let choose = choose.clone();
        small_button(ElementId::Name(format!("{} {id}", name(control)).into()), name(control))
            .px(px(10.))
            .py(px(2.))
            .text_size(px(12.))
            .line_height(px(16.))
            .when(control == current, |button| {
                button.bg(theme::sunrise()).text_color(theme::chalk())
            })
            .on_click(move |_, window, cx| choose(control, window, cx))
            .test_support()
            .into_any_element()
    })
}

/// Opens and closes the choices.
pub fn opener(id: impl Into<ElementId>, label: impl Into<SharedString>, is_open: bool) -> Stateful<Div> {
    let icon = match is_open {
        true => IconName::ChevronUp,
        false => IconName::ChevronDown,
    };
    small_button(id, label)
        .gap(px(4.))
        .child(div().flex_none().child(Icon::new(icon).xsmall()))
}
