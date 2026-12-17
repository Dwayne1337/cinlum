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

fn stable_source(url: &str, timeout_ms: u64) -> HttpSource {
    HttpSource::new_with_options(
        url,
        velopack::HttpOptions {
            TimeoutMilliseconds: timeout_ms,
            ..Default::default()
        },
    )
}

fn manager(downloading: bool) -> Result<UpdateManager, velopack::Error> {
    if CHANNEL == "nightly" {
        // Nightlies are GitHub prereleases. Also offer a newer promoted stable build.
        UpdateManager::new(GithubSource::new(REPOSITORY, None, true), None, None)
    } else {
        // Stable may be much older than the most recent page of nightlies.
        let url = format!("{REPOSITORY}/releases/latest/download");
        // Velopack times the entire transfer, including the full package.
        let timeout_ms = if downloading { 30 * 60_000 } else { 30_000 };
        UpdateManager::new(stable_source(&url, timeout_ms), None, None)
    }
}

fn run(action: State) -> anyhow::Result<State> {
    let manager = manager(matches!(action, State::Available(_)))?;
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
            version: manager(false)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
        time::Duration,
    };
    use velopack::{VelopackAsset, sources::UpdateSource};

    #[test]
    fn stalled_download_times_out_and_can_be_retried() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            for stall in [true, false] {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = [0; 4096];
                assert!(socket.read(&mut request).unwrap() > 0);
                if stall {
                    thread::sleep(Duration::from_millis(750));
                }
                let _ = socket.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                );
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("update.nupkg");
        let asset = VelopackAsset {
            FileName: "update.nupkg".into(),
            ..Default::default()
        };
        assert!(
            stable_source(&url, 250)
                .download_release_entry(&asset, &file, None)
                .is_err()
        );
        stable_source(&url, 5000)
            .download_release_entry(&asset, &file, None)
            .unwrap();
        server.join().unwrap();
        assert_eq!(std::fs::read(file).unwrap(), b"ok");
    }
}
