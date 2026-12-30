//! Keeps the app up to date. It installs updates by itself while nobody would notice, and otherwise offers them.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use gpui_kit::{
    AppContext, Context, IntoElement, ParentElement, StatefulInteractiveElement, Styled, TestSupportExt, div, px,
};
use zestrel_brand::{MAKER, NAME};
use zestrel_update::{Installation, Next, Source, Version, current_version};

use crate::background::{self, QUIETLY};
use crate::controls::{card, card_title, note, small_button};
use crate::settings;
use crate::shell::Shell;

const LOOK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// How often to see whether nobody uses the app.
const TRY_EVERY: Duration = Duration::from_secs(60);
/// The first start has better things to do.
const START_AFTER: Duration = Duration::from_secs(20);
/// Downloading and installing takes no longer than this.
const LONGEST_UPDATE: Duration = Duration::from_secs(40 * 60);
/// Remembers the version that was installed last.
const TRIED: &str = "last-update";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Update {
    /// Development builds, and programs that can't be replaced.
    Impossible,
    /// Nothing newer is known.
    Newest,
    Ready(Version),
    Installing(Version),
    Failed(Version),
}

impl Shell {
    /// Looks for updates as long as the app runs.
    pub(crate) fn follow_updates(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let ways = cx.background_spawn(async {
                zestrel_update::forget_old_program();
                Source::official().zip(Installation::detect())
            });
            let Some((source, installation)) = ways.await else {
                return;
            };
            let shown = this.update(cx, |shell, _| {
                shell.update = Update::Newest;
                shell.updater = Some((source.clone(), installation));
            });
            if shown.is_err() {
                return;
            }
            cx.background_executor().timer(START_AFTER).await;
            loop {
                let source = source.clone();
                let look = cx.background_spawn(async move { source.newer_than(&current_version()) });
                match look.await {
                    Ok(Some(release)) => {
                        let found = this.update(cx, |shell, cx| shell.found(release.version, cx));
                        if found.is_err() {
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(error) => tracing::info!("no news about updates: {error:#}"),
                }
                for _ in 0..LOOK_EVERY.as_secs() / TRY_EVERY.as_secs() {
                    if this.update(cx, |shell, cx| shell.update_unnoticed(cx)).is_err() {
                        return;
                    }
                    cx.background_executor().timer(TRY_EVERY).await;
                }
            }
        })
        .detach();
    }

    fn found(&mut self, version: Version, cx: &mut Context<Self>) {
        if !matches!(self.update, Update::Installing(_)) {
            self.update = Update::Ready(version);
            cx.notify();
        }
    }

    fn update_unnoticed(&mut self, cx: &mut Context<Self>) {
        let Update::Ready(version) = &self.update else { return };
        let is_used = self.has_window() || self.has_indicator || !self.guests().is_empty();
        let is_visiting = self
            .sessions
            .values()
            .any(|window| window.update(cx, |_, _, _| ()).is_ok());
        // An update that doesn't work must not end the app again and again.
        if !is_used && !is_visiting && settings::recall(TRIED).as_deref() != Some(&version.to_string()) {
            self.install_update(cx);
        }
    }

    fn install_update(&mut self, cx: &mut Context<Self>) {
        let (Update::Ready(version) | Update::Failed(version)) = self.update.clone() else {
            return;
        };
        let Some((source, installation)) = self.updater.clone() else {
            return;
        };
        settings::remember(TRIED, &version.to_string());
        self.update = Update::Installing(version.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let program = installation.clone();
            let work = cx.background_spawn(async move { installation.update(&source, &current_version()) });
            match work.await {
                Ok(Next::Restart) => {
                    this.update(cx, |shell, cx| restart(program.program(), shell.has_window(), cx))
                        .ok();
                    return;
                }
                // This copy is ended from outside.
                Ok(Next::Wait) => cx.background_executor().timer(LONGEST_UPDATE).await,
                Err(error) => {
                    tracing::error!("the update wasn't installed: {error:#}");
                    // Nothing has changed, so the next look may try again.
                    settings::remember(TRIED, "");
                }
            }
            this.update(cx, |shell, cx| {
                shell.update = Update::Failed(version);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Whether the user has to decide about an update.
    pub(crate) fn offers_update(&self) -> bool {
        matches!(self.update, Update::Ready(_) | Update::Failed(_))
    }

    pub(crate) fn about(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let text = match &self.update {
            Update::Impossible => format!("{MAKER}, in early development"),
            Update::Newest => format!("{MAKER}. New versions install themselves"),
            Update::Ready(version) => format!("Version {version} is ready. {NAME} starts again to install it"),
            Update::Installing(version) => format!("Installing version {version}. {NAME} starts again in a moment"),
            Update::Failed(version) => format!("Version {version} couldn't be installed. You can try it again"),
        };
        let button = self.offers_update().then(|| {
            small_button("update", "Update now")
                .on_click(cx.listener(|shell, _, _, cx| shell.install_update(cx)))
                .test_support()
        });
        card()
            .flex_none()
            .flex_row()
            .items_center()
            .gap(px(20.))
            .max_w(px(580.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(card_title(format!("{NAME} {}", current_version())))
                    .child(note(text)),
            )
            .children(button)
    }
}

/// Ends this copy and starts the new one, in the way this one was started.
fn restart(program: Option<&Path>, has_window: bool, cx: &mut Context<Shell>) {
    if background::restart_service() {
        return;
    }
    let Some(program) = program else { return };
    let mut command = Command::new(program);
    command.args([background::AFTER, &std::process::id().to_string()]);
    if !has_window {
        command.arg(QUIETLY);
    }
    match command.spawn() {
        Ok(_) => cx.quit(),
        Err(error) => tracing::error!("the new version doesn't start: {error}"),
    }
}
