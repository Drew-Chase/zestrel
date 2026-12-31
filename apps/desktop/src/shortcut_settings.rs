//! The card in the settings where the user chooses other shortcuts for sessions.

use gpui_kit::{
    Context, Div, ParentElement, StatefulInteractiveElement, Styled, Subscription, TestSupportExt, Window, div,
    prelude::FluentBuilder, px,
};

use crate::controls::{card, card_title, note, problem, small_button, text_button};
use crate::shell::Shell;
use crate::shortcuts::{Keys, Shortcut, Shortcuts};
use crate::theme;

/// Waits for the keys that shall do something from now on.
pub struct Recording {
    shortcut: Shortcut,
    problem: Option<&'static str>,
    #[cfg(not(target_os = "macos"))]
    grab: Option<crate::keyboard::Grab>,
    #[cfg(not(target_os = "macos"))]
    _keys: gpui_kit::Task<()>,
    _strokes: Subscription,
    /// Other windows need the keyboard too.
    _activation: Subscription,
}

impl Recording {
    /// Whether keys come straight from the keyboard.
    fn has_grab(&self) -> bool {
        #[cfg(not(target_os = "macos"))]
        return self.grab.is_some();
        #[cfg(target_os = "macos")]
        false
    }
}

impl Shell {
    pub(crate) fn shortcut_card(&self, cx: &mut Context<Self>) -> Div {
        let rows = Shortcut::ALL.map(|shortcut| self.shortcut_row(shortcut, cx));
        let problem_here = self.recording.as_ref().and_then(|recording| recording.problem);
        card()
            .flex_none()
            .max_w(px(540.))
            .gap(px(8.))
            .child(
                div()
                    .child(card_title("Shortcuts during a session"))
                    .child(note("Click one, then press the keys you want instead")),
            )
            .children(rows)
            .children(problem_here.map(problem))
    }

    fn shortcut_row(&self, shortcut: Shortcut, cx: &mut Context<Self>) -> Div {
        let keys = self.settings.shortcuts.keys(shortcut);
        let usual = Shortcuts::default().keys(shortcut);
        let is_recording = (self.recording.as_ref()).is_some_and(|recording| recording.shortcut == shortcut);
        let label = match is_recording {
            true => "Press the keys…".to_owned(),
            false => keys.label(),
        };
        let button = small_button(shortcut.title(), label)
            .aria_label(format!("{}: {}", shortcut.title(), keys.label()))
            .when(is_recording, |button| {
                button.bg(theme::sunrise()).text_color(theme::chalk())
            })
            .on_click(cx.listener(move |shell, _, window, cx| match is_recording {
                true => shell.stop_recording(cx),
                false => shell.start_recording(shortcut, window, cx),
            }))
            .test_support();
        let reset = (keys != usual && !is_recording).then(|| {
            text_button(("usual", shortcut as usize), "Reset")
                .aria_label(format!("Reset: {}", shortcut.title()))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    if shell.settings.shortcuts.set(shortcut, usual).is_ok() {
                        shell.use_shortcuts(cx);
                    }
                }))
                .test_support()
        });
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().flex_1().min_w_0().truncate().child(shortcut.title()))
            .children(reset)
            .child(button)
    }

    fn start_recording(&mut self, shortcut: Shortcut, window: &mut Window, cx: &mut Context<Self>) {
        // Ends an earlier one first.
        self.recording = None;
        #[cfg(not(target_os = "macos"))]
        let (sender, mut pressed) = tokio::sync::mpsc::unbounded_channel();
        #[cfg(not(target_os = "macos"))]
        let held = std::sync::Mutex::new(crate::shortcuts::Held::default());
        let own_window = window.window_handle();
        let this = cx.weak_entity();
        self.recording = Some(Recording {
            shortcut,
            problem: None,
            // The names that the app hears don't say where a key is.
            #[cfg(not(target_os = "macos"))]
            grab: crate::keyboard::Grab::new(window, true, move |key, is_down| {
                let mut held = held.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(keys) = held.press(key, is_down) {
                    let _ = sender.send(keys);
                }
                true
            }),
            #[cfg(not(target_os = "macos"))]
            _keys: cx.spawn(async move |shell, cx| {
                while let Some(keys) = pressed.recv().await {
                    if shell.update(cx, |shell, cx| shell.record(keys, cx)).is_err() {
                        return;
                    }
                }
            }),
            // The app must not react to them.
            _strokes: cx.intercept_keystrokes(move |event, window, cx| {
                if window.window_handle() != own_window {
                    return;
                }
                cx.stop_propagation();
                let stroke = &event.keystroke;
                this.update(cx, |shell, cx| {
                    let is_heard = shell.recording.as_ref().is_some_and(Recording::has_grab);
                    if let Some(keys) = Keys::from_name(&stroke.key, stroke.modifiers).filter(|_| !is_heard) {
                        shell.record(keys, cx);
                    }
                })
                .ok();
            }),
            _activation: cx.observe_window_activation(window, |shell, window, cx| {
                if !window.is_window_active() {
                    shell.stop_recording(cx);
                }
            }),
        });
        cx.notify();
    }

    fn stop_recording(&mut self, cx: &mut Context<Self>) {
        self.recording = None;
        cx.notify();
    }

    fn record(&mut self, keys: Keys, cx: &mut Context<Self>) {
        let Some(recording) = &mut self.recording else { return };
        if keys.is_escape() {
            return self.stop_recording(cx);
        }
        match self.settings.shortcuts.set(recording.shortcut, keys) {
            Ok(()) => {
                self.recording = None;
                self.use_shortcuts(cx);
            }
            Err(problem) => recording.problem = Some(problem),
        }
        cx.notify();
    }

    fn use_shortcuts(&mut self, cx: &mut Context<Self>) {
        self.shortcuts.send_replace(self.settings.shortcuts);
        self.save_settings(cx);
        cx.notify();
    }
}
