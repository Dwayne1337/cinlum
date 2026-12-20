//! Installed builds use the OS and architecture channel embedded by the packager.
use crate::{app::CinlumApp, theme::Palette, views::secondary_button};
use gpui::{AnyElement, Context, div, prelude::*, px};
use std::path::Path;
use velopack::{
    UpdateCheck, UpdateInfo, UpdateManager,
    sources::{GithubSource, HttpSource},
};
use velorra::{TabItem, Tabs};

const REPOSITORY: &str = "https://github.com/Dwayne1337/cinlum";

fn platform_feed() -> &'static str {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "macos-arm64"
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "windows-x64"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "linux-arm64"
    } else {
        // The remaining supported desktop target is Linux x86-64. Keeping the
        // fallback here also lets unsupported development targets compile.
        "linux-x64"
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Channel {
    Stable,
    Nightly,
}

impl Channel {
    fn load(path: &Path, build: Option<&str>) -> Self {
        let saved = std::fs::read_to_string(path).ok();
        match saved.as_deref().map(str::trim) {
            Some("stable") => Self::Stable,
            Some("nightly") => Self::Nightly,
            _ if build == Some("nightly") => Self::Nightly,
            _ => Self::Stable,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Stable => "Stable",
            Self::Nightly => "Nightly",
        }
    }
}

pub struct Updates {
    channel: Channel,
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
    DownloadFailed,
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

fn manager(channel: Channel, downloading: bool) -> Result<UpdateManager, velopack::Error> {
    if channel == Channel::Nightly {
        // Nightlies are GitHub prereleases. Also offer a newer promoted stable build.
        UpdateManager::new(GithubSource::new(REPOSITORY, None, true), None, None)
    } else {
        // Stable may be much older than the most recent page of nightlies.
        // Velopack needs the platform feed itself, not GitHub's generic latest
        // release download endpoint (which resolves to an installer asset).
        let url = format!(
            "{REPOSITORY}/releases/latest/download/releases.{}.json",
            platform_feed()
        );
        // Velopack times the entire transfer, including the full package.
        let timeout_ms = if downloading { 30 * 60_000 } else { 30_000 };
        UpdateManager::new(stable_source(&url, timeout_ms), None, None)
    }
}

fn run(channel: Channel, action: State) -> anyhow::Result<State> {
    let manager = manager(channel, matches!(action, State::Available(_)))?;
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
        let channel = Channel::load(
            &Self::preference_path(),
            option_env!("CINLUM_BUILD_CHANNEL"),
        );
        Self {
            channel,
            version: manager(channel, false)
                .map(|m| m.get_current_version_as_string())
                .unwrap_or_default(),
            state: State::Idle,
        }
    }

    // Updates affect every profile on this desktop. Keep the choice out of synced settings.
    fn preference_path() -> std::path::PathBuf {
        crate::resolve_data_dir()
            .expect("validated at startup")
            .join("update-channel")
    }

    fn busy(&self) -> bool {
        matches!(
            self.state,
            State::Checking | State::Downloading | State::Restart
        )
    }

    fn select(&mut self, channel: Channel, path: &Path) -> std::io::Result<()> {
        if channel != self.channel && !self.busy() {
            std::fs::write(path, channel.label().to_ascii_lowercase())?;
            self.channel = channel;
            // An offer belongs to the feed that produced it.
            self.state = State::Idle;
        }
        Ok(())
    }

    fn should_check_on_startup(&self) -> bool {
        !self.version.is_empty() && matches!(self.state, State::Idle)
    }

    fn sidebar_label(&self) -> Option<&'static str> {
        match self.state {
            State::Available(_) => Some("Update and restart"),
            State::Downloading => Some("Downloading update…"),
            State::Restart => Some("Restarting…"),
            State::DownloadFailed => Some("Update failed · Check again"),
            State::Idle | State::Checking | State::Current | State::Failed => None,
        }
    }

    pub fn sidebar(&self, p: Palette, cx: &mut Context<CinlumApp>) -> Option<AnyElement> {
        let label = self.sidebar_label()?;
        let ink = crate::theme::accent_ink(p);
        Some(
            div()
                .flex_none()
                .px(px(12.0))
                .pb(px(10.0))
                .child(
                    div()
                        .id("sidebar-update")
                        .flex()
                        .items_center()
                        .gap_2()
                        .px(px(11.0))
                        .py(px(9.0))
                        .rounded(px(9.0))
                        .bg(p.accent_soft())
                        .text_color(ink)
                        .text_size(px(13.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(crate::views::icon_svg("icons/download.svg", 16.0, ink))
                        .child(label)
                        .when(!self.busy(), |row| {
                            row.cursor_pointer()
                                .hover(|style| style.bg(p.surface_hover))
                                .on_click(cx.listener(|app, _, _, cx| start(app, cx)))
                        }),
                )
                .into_any_element(),
        )
    }

    pub fn row(&self, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
        if self.version.is_empty() {
            return div().into_any_element();
        }
        let (message, button) = match &self.state {
            State::Idle => (
                "Check for a newer version.".into(),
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
            State::Failed | State::DownloadFailed => (
                "Update failed. Check your connection and try again.".into(),
                Some("Retry"),
            ),
        };
        let owner = cx.entity().downgrade();
        let control = button.map(|label| {
            secondary_button("desktop-update", label, p, |app, _, cx| start(app, cx), cx)
        });
        let selector = Tabs::new("desktop-update-channel", self.channel)
            .segmented()
            .palette(p.with_accent(crate::theme::accent_ink(p)))
            .items(
                [Channel::Stable, Channel::Nightly]
                    .map(|channel| TabItem::new(channel, channel.label()).disabled(self.busy())),
            )
            .on_change(move |&channel, _, cx| {
                let _ = owner.update(cx, |app, cx| {
                    if let Err(error) = app.updates.select(channel, &Self::preference_path()) {
                        tracing::warn!(%error, "Could not save update channel");
                        app.toast = Some("Couldn’t save the update channel.".into());
                    }
                    cx.notify();
                });
            });
        let description = match self.channel {
            Channel::Stable => "Only newer stable releases.",
            Channel::Nightly => "Includes early builds that may be unstable.",
        };
        velorra::section_card(
            p,
            vec![
                velorra::setting_row(
                    "Update channel",
                    description,
                    selector.into_any_element(),
                    p,
                ),
                velorra::setting_row(
                    format!("Cinlum {}", self.version),
                    message,
                    div().children(control).into_any_element(),
                    p,
                ),
            ],
        )
        .into_any_element()
    }
}

pub fn check_on_startup(app: &mut CinlumApp, cx: &mut Context<CinlumApp>) {
    if app.updates.should_check_on_startup() {
        start(app, cx);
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
    let channel = app.updates.channel;
    let job = cx
        .background_executor()
        .spawn(async move { run(channel, action) });
    cx.spawn(async move |weak, cx| {
        let result = job.await;
        let _ = weak.update(cx, |app, cx| {
            app.updates.state = result.unwrap_or_else(|error| {
                tracing::warn!(%error, "Desktop update failed");
                if matches!(app.updates.state, State::Downloading) {
                    State::DownloadFailed
                } else {
                    State::Failed
                }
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
    fn stable_feed_uses_the_platform_specific_velopack_feed() {
        let url = format!(
            "{REPOSITORY}/releases/latest/download/releases.{}.json",
            platform_feed()
        );
        assert!(url.ends_with(&format!("releases.{}.json", platform_feed())));
        assert!(!url.ends_with("/releases/latest/download"));
    }

    #[test]
    fn startup_only_checks_installed_idle_builds_and_keeps_background_checks_quiet() {
        let mut updates = Updates {
            version: String::new(),
            channel: Channel::Stable,
            state: State::Idle,
        };
        assert!(!updates.should_check_on_startup());
        updates.version = "1.0.0".into();
        assert!(updates.should_check_on_startup());
        assert!(updates.sidebar_label().is_none());
        for state in [State::Checking, State::Current, State::Failed] {
            updates.state = state;
            assert!(!updates.should_check_on_startup());
            assert!(updates.sidebar_label().is_none());
        }
        updates.state = State::Available(Box::default());
        assert!(!updates.should_check_on_startup());
        assert_eq!(updates.sidebar_label(), Some("Update and restart"));
        for state in [State::Downloading, State::Restart, State::DownloadFailed] {
            updates.state = state;
            assert!(updates.sidebar_label().is_some());
        }
    }

    #[test]
    fn channel_follows_build_until_saved_and_survives_build_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update-channel");
        assert_eq!(Channel::load(&path, Some("nightly")), Channel::Nightly);
        assert_eq!(Channel::load(&path, Some("stable")), Channel::Stable);
        let mut updates = Updates {
            version: "1.0.0".into(),
            channel: Channel::Stable,
            state: State::Available(Box::default()),
        };
        updates.select(Channel::Nightly, &path).unwrap();
        assert!(matches!(updates.state, State::Idle));
        assert_eq!(Channel::load(&path, Some("stable")), Channel::Nightly);
        updates.select(Channel::Stable, &path).unwrap();
        assert_eq!(Channel::load(&path, Some("nightly")), Channel::Stable);
    }

    #[test]
    fn busy_or_failed_changes_keep_the_current_channel_and_offer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update-channel");
        let mut updates = Updates {
            version: "1.0.0".into(),
            channel: Channel::Stable,
            state: State::Idle,
        };
        for state in [State::Checking, State::Downloading, State::Restart] {
            updates.state = state;
            updates.select(Channel::Nightly, &path).unwrap();
            assert_eq!(updates.channel, Channel::Stable);
            assert!(!path.exists());
        }
        updates.state = State::Available(Box::default());
        assert!(updates.select(Channel::Nightly, dir.path()).is_err());
        assert_eq!(updates.channel, Channel::Stable);
        assert!(matches!(updates.state, State::Available(_)));
    }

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
