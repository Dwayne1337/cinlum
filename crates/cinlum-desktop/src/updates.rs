//! Installed builds use the OS and architecture channel embedded by the packager.
use crate::{app::CinlumApp, theme::Palette, views::secondary_button};
use gpui::{AnyElement, Context, div, prelude::*};
use velopack::{
    UpdateCheck, UpdateInfo, UpdateManager,
    sources::{GithubSource, HttpSource},
};

const REPOSITORY: &str = "https://github.com/Dwayne1337/cinlum";
const CHANNEL: &str = match option_env!("CINLUM_BUILD_CHANNEL") {
    Some(channel) => channel,
    None => "development",
};

pub struct Updates {
    version: String,
    state: State,
}

enum State {
    Idle,
    Checking,
    Current,
    Available(Box<UpdateInfo>),
    Downloading,
    Restart,
    Failed,
}

fn manager() -> Result<UpdateManager, velopack::Error> {
    if CHANNEL == "nightly" {
        // Nightlies are GitHub prereleases. Also offer a newer promoted stable build.
        UpdateManager::new(GithubSource::new(REPOSITORY, None, true), None, None)
    } else {
        // Stable may be much older than the most recent page of nightlies.
        let url = format!("{REPOSITORY}/releases/latest/download");
        UpdateManager::new(HttpSource::new(url), None, None)
    }
}

fn run(action: State) -> anyhow::Result<State> {
    let manager = manager()?;
    if let State::Available(info) = action {
        manager.download_updates(&info, None)?;
        manager.wait_exit_then_apply_updates(&*info, false, true, Vec::<String>::new())?;
        return Ok(State::Restart);
    }
    match manager.check_for_updates()? {
        UpdateCheck::UpdateAvailable(info) => Ok(State::Available(info)),
        UpdateCheck::NoUpdateAvailable => Ok(State::Current),
        UpdateCheck::RemoteIsEmpty => anyhow::bail!("No matching Cinlum release feed"),
    }
}

impl Updates {
    pub fn new() -> Self {
        Self {
            version: manager()
                .map(|m| m.get_current_version_as_string())
                .unwrap_or_default(),
            state: State::Idle,
        }
    }

    pub fn row(&self, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
        if self.version.is_empty() {
            return div().into_any_element();
        }
        let (message, button) = match &self.state {
            State::Idle => (
                if CHANNEL == "nightly" {
                    "Nightly updates"
                } else {
                    "Stable updates"
                }
                .into(),
                Some("Check for updates"),
            ),
            State::Current => ("You’re up to date.".into(), Some("Check again")),
            State::Checking => ("Checking for updates…".into(), None),
            State::Available(info) => (
                format!(
                    "Version {} available. Cinlum will restart.",
                    info.TargetFullRelease.Version
                ),
                Some("Update and restart"),
            ),
            State::Downloading => ("Downloading and verifying update…".into(), None),
            State::Restart => ("Restarting…".into(), None),
            State::Failed => (
                "Update failed. Check your connection and try again.".into(),
                Some("Retry"),
            ),
        };
        let control = button.map(|label| {
            secondary_button("desktop-update", label, p, |app, _, cx| start(app, cx), cx)
        });
        velorra::setting_row(
            format!("Cinlum {}", self.version),
            message,
            div().children(control).into_any_element(),
            p,
        )
    }
}

fn start(app: &mut CinlumApp, cx: &mut Context<CinlumApp>) {
    let busy = match app.updates.state {
        State::Checking | State::Downloading | State::Restart => return,
        State::Available(_) => State::Downloading,
        _ => State::Checking,
    };
    let action = std::mem::replace(&mut app.updates.state, busy);
    cx.notify();
    let job = cx.background_executor().spawn(async move { run(action) });
    cx.spawn(async move |weak, cx| {
        let result = job.await;
        let _ = weak.update(cx, |app, cx| {
            app.updates.state = result.unwrap_or_else(|error| {
                tracing::warn!(%error, "Desktop update failed");
                State::Failed
            });
            if matches!(app.updates.state, State::Restart) {
                cx.quit();
            }
            cx.notify();
        });
    })
    .detach();
}
