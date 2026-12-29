//! The part of the settings about codes at sign-in: the authenticator app, and where the password is enough.

use std::sync::Arc;
use std::time::SystemTime;

use gpui_kit::component::input::{InputContentType, InputEvent, InputState};
use gpui_kit::{
    AppContext, ClipboardItem, Context, Div, Entity, FontWeight, Image, ImageFormat, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, TestSupportExt, Window, div, img,
    prelude::FluentBuilder, px,
};
use qrcode::{Color, QrCode};
use uuid::Uuid;
use zestrel_client::Result;
use zestrel_protocol::{AuthorizedIp, NewAuthenticator, Security};

use crate::account::ago;
use crate::controls::{card, card_title, field, labeled, main_button, note, problem, small_button, text_button};
use crate::online::request;

enum Stage {
    Overview,
    /// Asks for the password before a new authenticator app is set up.
    Start,
    Scan {
        secret: String,
        picture: Arc<Image>,
    },
    /// The recovery codes, which can't be shown again later.
    Save(Vec<String>),
    TurnOff,
}

/// What a request led to.
enum Step {
    Scan(NewAuthenticator),
    Save(Vec<String>),
    Done,
}

pub struct SecurityCard {
    token: String,
    security: Option<Security>,
    stage: Stage,
    password: Entity<InputState>,
    code: Entity<InputState>,
    is_busy: bool,
    was_copied: bool,
    problem: Option<SharedString>,
    _enter: [Subscription; 2],
}

impl SecurityCard {
    pub fn new(token: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        let code = cx.new(|cx| InputState::new(window, cx).placeholder("123456"));
        let _enter = [&password, &code].map(|input| {
            cx.subscribe_in(input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit(window, cx);
                }
            })
        });
        Self {
            token,
            security: None,
            stage: Stage::Overview,
            password,
            code,
            is_busy: false,
            was_copied: false,
            problem: None,
            _enter,
        }
    }

    /// Asks the server again, because other computers may have changed something.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let token = self.token.clone();
        let security = request(move |client| async move { client.security(&token).await });
        cx.spawn(async move |this, cx| {
            let security = security.await;
            this.update(cx, |this, cx| {
                match security {
                    Ok(security) => this.security = Some(security),
                    Err(error) => this.problem = Some(error.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn show(&mut self, stage: Stage, window: &mut Window, cx: &mut Context<Self>) {
        for input in [&self.password, &self.code] {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        match stage {
            Stage::Start | Stage::TurnOff => self.password.update(cx, |input, cx| input.focus(window, cx)),
            Stage::Scan { .. } => self.code.update(cx, |input, cx| input.focus(window, cx)),
            Stage::Overview | Stage::Save(_) => {}
        }
        self.stage = stage;
        self.problem = None;
        self.was_copied = false;
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let token = self.token.clone();
        let password = self.password.read(cx).value().to_string();
        let code = self.code.read(cx).value().trim().to_owned();
        match self.stage {
            Stage::Overview | Stage::Save(_) => {}
            Stage::Start => {
                let start = request(move |client| async move { client.start_authenticator(&token, &password).await });
                self.run(async { start.await.map(Step::Scan) }, window, cx);
            }
            Stage::Scan { .. } => {
                let confirm = request(move |client| async move { client.confirm_authenticator(&token, &code).await });
                self.run(async { confirm.await.map(Step::Save) }, window, cx);
            }
            Stage::TurnOff => {
                let remove =
                    request(move |client| async move { client.remove_authenticator(&token, &password, &code).await });
                self.run(async { remove.await.map(|()| Step::Done) }, window, cx);
            }
        }
    }

    fn forget(&mut self, ip: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let token = self.token.clone();
        let forget = request(move |client| async move { client.forget_ip(&token, ip).await });
        self.run(async { forget.await.map(|()| Step::Done) }, window, cx);
    }

    fn run(&mut self, work: impl Future<Output = Result<Step>> + 'static, window: &Window, cx: &mut Context<Self>) {
        if self.is_busy {
            return;
        }
        self.is_busy = true;
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.is_busy = false;
                match result {
                    Ok(Step::Scan(new)) => match qr_code(&new.uri) {
                        Some(picture) => {
                            let secret = new.secret;
                            this.show(Stage::Scan { secret, picture }, window, cx);
                        }
                        None => this.problem = Some("The QR code couldn't be drawn.".into()),
                    },
                    Ok(Step::Save(codes)) => this.show(Stage::Save(codes), window, cx),
                    Ok(Step::Done) => {
                        this.show(Stage::Overview, window, cx);
                        this.refresh(cx);
                    }
                    Err(error) => this.problem = Some(error.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn copy_button(&self, text: String, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        small_button("copy", if self.was_copied { "Copied" } else { "Copy" })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                this.was_copied = true;
                cx.notify();
            }))
            .test_support()
    }

    /// The button that continues, and the way back.
    fn buttons(&self, action: &'static str, cx: &mut Context<Self>) -> Div {
        let action = if self.is_busy { "One moment…" } else { action };
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                main_button("continue", action, self.is_busy)
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                    .test_support(),
            )
            .child(
                text_button("cancel", "Cancel")
                    .on_click(cx.listener(|this, _, window, cx| this.show(Stage::Overview, window, cx)))
                    .test_support(),
            )
    }

    fn password_field(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let change =
            |input: gpui_kit::component::input::Input| input.content_type(InputContentType::Password).mask_toggle();
        labeled("Password", field("Password", &self.password, change, window, cx))
    }

    fn code_field(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let change = |input: gpui_kit::component::input::Input| input.content_type(InputContentType::OneTimeCode);
        labeled("Code", field("Code", &self.code, change, window, cx))
    }

    fn overview(&self, cx: &mut Context<Self>) -> Div {
        let Some(security) = &self.security else {
            return div().child(card_title("Sign-in codes")).child(note("One moment…"));
        };
        let (text, action, next) = match security.has_authenticator {
            true => {
                let left = match security.recovery_codes {
                    1 => "1 recovery code is left.".to_owned(),
                    count => format!("{count} recovery codes are left."),
                };
                (
                    format!("New places need a code from your authenticator app. {left}"),
                    "Turn off",
                    (|| Stage::TurnOff) as fn() -> Stage,
                )
            }
            false => (
                "New places need a code that we email you. An authenticator app is safer.".to_owned(),
                "Use an app",
                (|| Stage::Start) as fn() -> Stage,
            ),
        };
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |time| time.as_secs() as i64);
        let ips = security
            .authorized_ips
            .iter()
            .map(|ip| ip_row(ip, now, cx))
            .collect::<Vec<_>>();
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(20.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(card_title("Sign-in codes"))
                            .child(note(text)),
                    )
                    .child(
                        small_button("authenticator", action)
                            .on_click(cx.listener(move |this, _, window, cx| this.show(next(), window, cx)))
                            .test_support(),
                    ),
            )
            .when(!security.authorized_ips.is_empty(), |overview| {
                overview
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Only your password is needed at"),
                    )
                    .children(ips)
            })
    }
}

fn ip_row(ip: &AuthorizedIp, now: i64, cx: &mut Context<SecurityCard>) -> Div {
    let id = ip.id;
    div()
        .flex()
        .items_center()
        .gap(px(20.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(ip.ip.clone()))
                .child(note(format!("Last sign-in {}", ago(now - ip.last_login))).mt_0()),
        )
        .child(
            small_button(("forget", id.as_u64_pair().0), "Forget")
                .on_click(cx.listener(move |this, _, window, cx| this.forget(id, window, cx)))
                .test_support(),
        )
}

/// Dark on white with a margin, because many phones can't read it any other way.
fn qr_code(text: &str) -> Option<Arc<Image>> {
    const MARGIN: usize = 4;
    let code = QrCode::new(text).ok()?;
    let width = code.width();
    let size = width + 2 * MARGIN;
    let squares: String = (0..width * width)
        .map(|at| (at % width, at / width))
        .filter(|&at| code[at] == Color::Dark)
        .map(|(x, y)| format!("M{} {}h1v1h-1z", x + MARGIN, y + MARGIN))
        .collect();
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}" width="{pixels}" height="{pixels}" shape-rendering="crispEdges"><rect width="{size}" height="{size}" fill="#fff"/><path d="{squares}" fill="#0e0b24"/></svg>"##,
        pixels = size * 8
    );
    Some(Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes())))
}

impl Render for SecurityCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.stage {
            Stage::Overview => self.overview(cx),
            Stage::Start => div()
                .child(card_title("Use an authenticator app"))
                .child(note("It replaces the codes by email. Enter your password to begin."))
                .child(div().h(px(16.)))
                .child(self.password_field(window, cx))
                .child(self.buttons("Continue", cx).mt(px(16.))),
            Stage::Scan { secret, picture } => {
                let spaced: Vec<_> = secret.as_bytes().chunks(4).map(String::from_utf8_lossy).collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(
                        div()
                            .child(card_title("Scan this with your app"))
                            .child(note("Then enter the code it shows.")),
                    )
                    .child(img(picture.clone()).size(px(200.)).rounded(px(18.)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(20.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(note("Or type in this key:").mt_0())
                                    .child(div().font_weight(FontWeight::SEMIBOLD).child(spaced.join(" "))),
                            )
                            .child(self.copy_button(secret.clone(), cx)),
                    )
                    .child(self.code_field(window, cx))
                    .child(self.buttons("Turn on", cx))
            }
            Stage::Save(codes) => div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(div().child(card_title("Save your recovery codes")).child(note(
                    "Without your phone, they're the only way in from a new place. Each works once, and you won't \
                     see them again.",
                )))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x(px(24.))
                        .gap_y(px(6.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .children(codes.iter().map(|code| div().w(px(230.)).child(code.clone()))),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(self.copy_button(codes.join("\n"), cx))
                        .child(
                            small_button("saved", "I saved them")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.show(Stage::Overview, window, cx);
                                    this.refresh(cx);
                                }))
                                .test_support(),
                        ),
                ),
            Stage::TurnOff => div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(div().child(card_title("Turn off the authenticator app")).child(note(
                    "New places will need a code by email again. Enter a code from the app, or a recovery code.",
                )))
                .child(self.password_field(window, cx))
                .child(self.code_field(window, cx))
                .child(self.buttons("Turn off", cx)),
        };
        card()
            .flex_none()
            .max_w(px(580.))
            .gap(px(16.))
            .child(content)
            .children(self.problem.clone().map(problem))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_address_still_fits_a_qr_code() {
        let uri = format!("otpauth://totp/Zestrel:{}?secret={}", "%2B".repeat(254), "A".repeat(32));
        assert!(qr_code(&uri).is_some());
    }
}
