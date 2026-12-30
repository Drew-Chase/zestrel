//! Signing in, creating an account and choosing a new password.

use gpui_kit::component::input::{InputContentType, InputEvent, InputState};
use gpui_kit::{
    AppContext, Context, Entity, EventEmitter, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, TestSupportExt, Window, div, prelude::FluentBuilder, px,
};
use uuid::Uuid;
use zestrel_client::{Computer, Result};
use zestrel_protocol::{CodeNeeded, CodeSource, LoginCode, MIN_PASSWORD_LENGTH, Session};

use crate::controls::{card, field, heading, labeled, main_button, note, problem, text_button};
use crate::identity::Identity;
use crate::online::request;
use crate::settings::portable_folder;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    SignIn,
    SignUp,
    /// Asks which account needs a new password.
    Forgot,
    /// The code that creates the account.
    Confirm(Uuid),
    /// The code that allows a new password.
    Reset(Uuid),
    /// The code that a sign-in from a new place needs.
    SecondStep(CodeNeeded),
}

/// What a request led to.
enum Step {
    SignedIn(Session),
    Show(Form),
}

pub struct SignIn {
    identity: Identity,
    form: Form,
    email: Entity<InputState>,
    password: Entity<InputState>,
    code: Entity<InputState>,
    is_busy: bool,
    problem: Option<SharedString>,
    _enter: [Subscription; 3],
}

/// Sent when this computer has signed in and the sign-in was saved.
pub struct SignedIn(pub Session);

impl EventEmitter<SignedIn> for SignIn {}

impl SignIn {
    pub fn new(identity: Identity, problem: Option<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let email = cx.new(|cx| InputState::new(window, cx).placeholder("you@example.com"));
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        let code = cx.new(|cx| InputState::new(window, cx).placeholder("123456"));
        let _enter = [&email, &password, &code].map(|input| {
            cx.subscribe_in(input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit(window, cx);
                }
            })
        });
        email.update(cx, |email, cx| email.focus(window, cx));
        Self {
            identity,
            form: Form::SignIn,
            email,
            password,
            code,
            is_busy: false,
            problem,
            _enter,
        }
    }

    fn show(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
        self.form = form;
        self.problem = None;
        self.code.update(cx, |code, cx| code.set_value("", window, cx));
        if matches!(form, Form::Reset(_)) {
            self.password
                .update(cx, |password, cx| password.set_value("", window, cx));
        }
        let first = match form {
            Form::Confirm(_) | Form::Reset(_) | Form::SecondStep(_) => &self.code,
            Form::SignIn | Form::SignUp | Form::Forgot => &self.email,
        };
        first.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let email = self.email.read(cx).value().trim().to_owned();
        let password = self.password.read(cx).value().to_string();
        // Codes are often copied with spaces.
        let code: String = self.code.read(cx).value().split_whitespace().collect();
        let computer = self.identity.computer.clone();
        match self.form {
            Form::SignIn => self.run(sign_in(email, password, None, computer), window, cx),
            Form::SecondStep(CodeNeeded { id, .. }) => {
                let code = Some(LoginCode { id, code });
                self.run(sign_in(email, password, code, computer), window, cx);
            }
            Form::SignUp | Form::Forgot => self.send_code(window, cx),
            Form::Confirm(id) => {
                let confirm = request(move |client| async move { client.verify(id, &code, &email, &computer).await });
                self.run(async { confirm.await.map(Step::SignedIn) }, window, cx);
            }
            Form::Reset(id) => {
                let new = password.clone();
                let reset = request(move |client| async move { client.reset(id, &code, &new).await });
                let work = async {
                    reset.await?;
                    // The code is used up, so continue from the other form if this fails.
                    Ok(sign_in(email, password, None, computer)
                        .await
                        .unwrap_or(Step::Show(Form::SignIn)))
                };
                self.run(work, window, cx);
            }
        }
    }

    /// Asks for the code of this form, or for another one when it already shows the field for it.
    fn send_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let email = self.email.read(cx).value().trim().to_owned();
        match self.form {
            Form::SignUp | Form::Confirm(_) => {
                let password = self.password.read(cx).value().to_string();
                let register = request(move |client| async move { client.register(&email, &password).await });
                let work = async { Ok(Step::Show(Form::Confirm(register.await?))) };
                self.run(work, window, cx);
            }
            // Signing in again without a code sends another one.
            Form::SecondStep(_) => {
                let password = self.password.read(cx).value().to_string();
                let computer = self.identity.computer.clone();
                self.run(sign_in(email, password, None, computer), window, cx);
            }
            Form::SignIn | Form::Forgot | Form::Reset(_) => {
                let forgot = request(move |client| async move { client.forgot(&email).await });
                let work = async { Ok(Step::Show(Form::Reset(forgot.await?))) };
                self.run(work, window, cx);
            }
        }
    }

    fn run(&mut self, work: impl Future<Output = Result<Step>> + 'static, window: &Window, cx: &mut Context<Self>) {
        if self.is_busy {
            return;
        }
        self.is_busy = true;
        self.problem = None;
        cx.notify();
        let identity = self.identity.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            if let Ok(Step::SignedIn(session)) = &result {
                let session = session.clone();
                cx.background_spawn(async move { identity.keep(Some(&session)) }).await;
            }
            this.update_in(cx, |this, window, cx| {
                this.is_busy = false;
                match result {
                    Ok(Step::SignedIn(session)) => cx.emit(SignedIn(session)),
                    Ok(Step::Show(form)) => this.show(form, window, cx),
                    Err(error) => this.problem = Some(error.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// A link to another form.
    fn way_to(&self, form: Form, text: &'static str, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        text_button(text, text)
            .on_click(cx.listener(move |this, _, window, cx| {
                if !this.is_busy {
                    this.show(form, window, cx);
                }
            }))
            .test_support()
    }
}

async fn sign_in(email: String, password: String, code: Option<LoginCode>, computer: Computer) -> Result<Step> {
    let login = request(move |client| async move { client.login(&email, &password, code, &computer).await });
    Ok(match login.await? {
        zestrel_client::SignIn::Done(session) => Step::SignedIn(session),
        zestrel_client::SignIn::CodeNeeded(needed) => Step::Show(Form::SecondStep(needed)),
    })
}

impl Render for SignIn {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let form = self.form;
        let email = self.email.read(cx).value();
        let new_password = format!("At least {MIN_PASSWORD_LENGTH} characters");
        let (title, text, action) = match form {
            Form::SignIn => ("Welcome back", "Sign in to see your computers.".to_owned(), "Sign in"),
            Form::SignUp => (
                "Create your account",
                "One account for all your computers.".to_owned(),
                "Create account",
            ),
            Form::Forgot => (
                "Forgot your password?",
                "We'll email you a code to choose a new one.".to_owned(),
                "Send code",
            ),
            Form::Confirm(_) => (
                "Check your email",
                format!("Enter the code we sent to {}.", email.trim()),
                "Finish",
            ),
            Form::Reset(_) => (
                "Choose a new password",
                format!(
                    "If {} has an account, we sent it a code. All its computers will be signed out.",
                    email.trim()
                ),
                "Change password",
            ),
            Form::SecondStep(needed) => (
                "Is this you?",
                match needed.source {
                    CodeSource::Email => format!(
                        "You haven't signed in from here lately, so we sent a code to {}.",
                        email.trim()
                    ),
                    CodeSource::Authenticator => "You haven't signed in from here lately. Enter the code from your \
                                                  authenticator app, or a recovery code."
                        .to_owned(),
                    CodeSource::Unknown => "This sign-in needs a code. Update Zestrel if you can't find it.".to_owned(),
                },
                "Sign in",
            ),
        };
        let has_code = matches!(form, Form::Confirm(_) | Form::Reset(_) | Form::SecondStep(_));

        let has_password = matches!(form, Form::SignIn | Form::SignUp | Form::Reset(_));
        let is_new_password = has_password && form != Form::SignIn;
        let password_type = match is_new_password {
            true => InputContentType::NewPassword,
            false => InputContentType::Password,
        };
        let ways = div()
            .flex()
            .flex_wrap()
            .justify_center()
            .gap(px(6.))
            .map(|ways| match form {
                Form::SignIn => ways
                    .child(self.way_to(Form::SignUp, "Create an account", cx))
                    .child(self.way_to(Form::Forgot, "Forgot your password?", cx)),
                Form::SignUp => ways.child(self.way_to(Form::SignIn, "I already have an account", cx)),
                Form::Forgot => ways.child(self.way_to(Form::SignIn, "Back to sign in", cx)),
                Form::SecondStep(needed) if needed.source != CodeSource::Email => {
                    ways.child(self.way_to(Form::SignIn, "Back to sign in", cx))
                }
                Form::Confirm(_) | Form::Reset(_) | Form::SecondStep(_) => ways
                    .child(
                        text_button("again", "Send another code")
                            .on_click(cx.listener(|this, _, window, cx| this.send_code(window, cx)))
                            .test_support(),
                    )
                    .child(self.way_to(Form::SignIn, "Back to sign in", cx)),
            });
        card()
            .flex_none()
            .w(px(380.))
            .p(px(22.))
            .gap(px(14.))
            .child(div().child(heading(title, false)).child(note(text)))
            .when(!has_code, |card| {
                let input = field(
                    "Email",
                    &self.email,
                    |input| input.content_type(InputContentType::EmailAddress),
                    window,
                    cx,
                );
                card.child(labeled("Email", input))
            })
            .when(has_code, |card| {
                let input = field(
                    "Code",
                    &self.code,
                    |input| input.content_type(InputContentType::OneTimeCode),
                    window,
                    cx,
                );
                card.child(labeled("Code", input))
            })
            .when(has_password, |card| {
                let input = field(
                    "Password",
                    &self.password,
                    |input| input.content_type(password_type).mask_toggle(),
                    window,
                    cx,
                );
                card.child(labeled("Password", input).when(is_new_password, |field| field.child(note(new_password))))
            })
            .children(self.problem.clone().map(problem))
            .child(
                main_button(
                    "submit",
                    if self.is_busy { "One moment…" } else { action },
                    self.is_busy,
                )
                .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                .test_support(),
            )
            .child(ways)
            .when(!self.identity.is_kept, |card| {
                card.child(note(match portable_folder() {
                    Some(_) => "The app can't write to its own folder, so you'll sign in again after closing it.",
                    None => "This system's keychain isn't available, so you'll sign in again after closing the app.",
                }))
            })
    }
}
