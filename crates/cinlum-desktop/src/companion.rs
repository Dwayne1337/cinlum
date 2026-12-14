//! Companion Remote controls only the current player. The engine owns pairing
//! and the listener, while GPUI retains room authority and playback state.
use crate::{app::CinlumApp, playback::bounded_seek};
use gpui::Context;

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Toggle,
    Seek(i64),
}

fn action(command: &str, playing: bool, position: i64, duration: i64) -> Option<Action> {
    match command {
        "toggle" => Some(Action::Toggle),
        "play" if !playing => Some(Action::Toggle),
        "pause" if playing => Some(Action::Toggle),
        "seek_forward" | "seek_backward" => {
            let delta = if command == "seek_forward" {
                10_000
            } else {
                -10_000
            };
            Some(Action::Seek(bounded_seek(
                position.saturating_add(delta),
                duration,
            )))
        }
        _ => None,
    }
}

fn settled_commands<E>(drained: Result<Vec<String>, E>, switching: bool) -> Result<Vec<String>, E> {
    if switching { Ok(Vec::new()) } else { drained }
}

#[test]
fn switching_discards_commands_and_drain_errors_only_during_handoff() {
    assert!(settled_commands(Err("stopped"), true).unwrap().is_empty());
    assert!(
        settled_commands::<()>(Ok(vec!["play".into()]), true)
            .unwrap()
            .is_empty()
    );
    assert_eq!(settled_commands(Err("stopped"), false), Err("stopped"));
    assert_eq!(
        settled_commands::<()>(Ok(vec!["play".into()]), false).unwrap(),
        ["play"]
    );
}

fn apply_audio_command(
    player: &crate::mpv::MpvPlayer,
    command: &str,
    playing: &mut bool,
    position: &mut i64,
    duration: i64,
) -> bool {
    match action(command, *playing, *position, duration) {
        Some(Action::Toggle) => {
            player.set_flag("pause", *playing);
            *playing = !*playing;
        }
        Some(Action::Seek(target)) => {
            player.command(&[
                "seek",
                &format!("{:.3}", target as f64 / 1000.0),
                "absolute",
            ]);
            *position = target;
        }
        None => return false,
    }
    true
}

fn toggle_request(settings: &mut cinlum_core::AppSettings) {
    // The preference holds the requested state until a save succeeds.
    // The pairing code tracks only the live listener.
    settings.companion_remote_enabled = !settings.companion_remote_enabled;
}

#[test]
fn second_click_cancels_an_unsaved_remote_enable_before_a_later_save() {
    let mut settings = cinlum_core::AppSettings {
        companion_remote_enabled: false,
        ..Default::default()
    };
    toggle_request(&mut settings);
    assert!(settings.companion_remote_enabled);
    // No listener or pairing code was created by the failed save.
    toggle_request(&mut settings);
    assert!(!settings.companion_remote_enabled);
}

impl CinlumApp {
    pub(crate) fn stop_remote(&mut self) {
        let _ = self
            .engine
            .configure_companion_remote(false, self.settings.companion_remote_port);
        self.remote_pairing = None;
        self.show_pairing = false;
    }

    pub(crate) fn configure_remote(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.show_pairing = false;
        let enabled = enabled && self.active_profile.is_some();
        match self
            .engine
            .configure_companion_remote(enabled, self.settings.companion_remote_port)
        {
            Ok(code) => {
                self.settings.companion_remote_enabled = code.is_some();
                self.remote_pairing = code;
            }
            Err(error) => {
                self.stop_remote();
                self.settings.companion_remote_enabled = false;
                self.error_banner = Some(format!("Could not start Companion Remote: {error}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn restore_remote(&mut self, cx: &mut Context<Self>) {
        let requested = self.settings.companion_remote_enabled;
        self.configure_remote(requested, cx);
        if requested && self.remote_pairing.is_none() && self.active_profile.is_some() {
            self.persist_settings(cx);
        }
    }

    pub fn toggle_remote(&mut self, cx: &mut Context<Self>) {
        if self.profile_loading || self.active_profile.is_none() {
            return;
        }
        toggle_request(&mut self.settings);
        if !self.persist_settings(cx) {
            self.stop_remote();
        }
    }

    pub(crate) fn poll_remote(&mut self, cx: &mut Context<Self>) {
        if self.remote_pairing.is_none() {
            return;
        }
        let commands = match settled_commands(
            self.engine.try_drain_remote_commands(),
            self.profile_loading,
        ) {
            Ok(commands) => commands,
            Err(error) => {
                self.stop_remote();
                self.settings.companion_remote_enabled = false;
                self.error_banner = Some(format!(
                    "Companion Remote stopped: {error}. Turn it on again to retry."
                ));
                cx.notify();
                return;
            }
        };
        if commands.is_empty() {
            return;
        }
        let permitted = if self.active_video.is_some() {
            self.can_control_video()
        } else {
            self.engine
                .wt_state()
                .is_none_or(|room| !room.is_connected || room.can_control)
        };
        if !permitted {
            return;
        }
        for command in commands {
            if let Some(v) = &self.active_video {
                if v.transitioning
                    || v.error.is_some()
                    || v.player.as_ref().is_none_or(|p| p.is_loading())
                {
                    continue;
                }
                match action(&command, v.is_playing, v.current_time_ms, v.duration_ms) {
                    Some(Action::Toggle) => self.video_toggle_play_pause(cx),
                    Some(Action::Seek(target)) => {
                        self.video_seek_to_ms(target, cx);
                    }
                    None => {}
                }
            } else if let Some(a) = &mut self.active_audio
                && let Some(p) = &a.player
                && !p.is_loading()
            {
                let was_playing = a.is_playing;
                if apply_audio_command(
                    p,
                    &command,
                    &mut a.is_playing,
                    &mut a.current_time_ms,
                    a.duration_ms,
                ) {
                    if a.is_playing != was_playing {
                        self.report_audio_transport();
                    }
                    cx.notify();
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn check_paired_audio(player: &crate::mpv::MpvPlayer) {
        use futures_util::{SinkExt, StreamExt};
        use std::time::Duration;
        use tokio_tungstenite::tungstenite::Message;

        let data = tempfile::tempdir().unwrap();
        let engine = cinlum_core::CinlumEngine::new(data.path().to_string_lossy().into()).unwrap();
        let (port, code) = engine.start_ephemeral_companion_remote().unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(4), async {
                    let (mut client, _) =
                        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}"))
                            .await
                            .unwrap();
                    client.next().await.unwrap().unwrap();
                    client
                        .send(Message::Text(
                            serde_json::json!({"pair":code}).to_string().into(),
                        ))
                        .await
                        .unwrap();
                    let mut playing = true;
                    let mut position = 0;
                    for (command, paused) in [("pause", true), ("play", false)] {
                        client
                            .send(Message::Text(
                                serde_json::json!({"command":command}).to_string().into(),
                            ))
                            .await
                            .unwrap();
                        loop {
                            let batch = engine.try_drain_remote_commands().unwrap();
                            if let [received] = batch.as_slice() {
                                assert!(apply_audio_command(
                                    player,
                                    received,
                                    &mut playing,
                                    &mut position,
                                    8000
                                ));
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                        assert_eq!(playing, !paused);
                        assert_eq!(player.get_flag("pause"), Some(paused));
                    }
                })
                .await
                .unwrap();
            });
        engine.configure_companion_remote(false, port).unwrap();
    }

    #[test]
    fn companion_commands_are_idempotent_and_seek_within_the_active_item() {
        for playing in [true, false] {
            assert_eq!(
                action("play", playing, 0, 0),
                (!playing).then_some(Action::Toggle)
            );
            assert_eq!(
                action("pause", playing, 0, 0),
                playing.then_some(Action::Toggle)
            );
            assert_eq!(action("toggle", playing, 0, 0), Some(Action::Toggle));
        }
        assert_eq!(
            action("seek_forward", true, 2000, 30000),
            Some(Action::Seek(12000))
        );
        assert_eq!(
            action("seek_forward", false, 25000, 30000),
            Some(Action::Seek(30000))
        );
        assert_eq!(
            action("seek_backward", true, 2000, 30000),
            Some(Action::Seek(0))
        );
        assert_eq!(action("other", true, 0, 0), None);
    }
}
