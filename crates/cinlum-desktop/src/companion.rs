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
        self.configure_remote(!self.settings.companion_remote_enabled, cx);
        if !self.persist_settings(cx) {
            self.stop_remote();
            self.settings.companion_remote_enabled = false;
        }
    }

    pub(crate) fn poll_remote(&mut self, cx: &mut Context<Self>) {
        if self.remote_pairing.is_none() {
            return;
        }
        let commands = self.engine.drain_remote_commands();
        if self.profile_loading || commands.is_empty() {
            return;
        }
        if self
            .engine
            .wt_state()
            .is_some_and(|room| room.is_connected && !room.can_control)
        {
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
                    Some(Action::Seek(target)) => self.video_seek_to_ms(target, cx),
                    None => {}
                }
            } else if let Some(a) = &mut self.active_audio
                && let Some(p) = &a.player
                && !p.is_loading()
            {
                match action(&command, a.is_playing, a.current_time_ms, a.duration_ms) {
                    Some(Action::Toggle) => self.audio_toggle_play_pause(cx),
                    Some(Action::Seek(target)) => {
                        p.command(&[
                            "seek",
                            &format!("{:.3}", target as f64 / 1000.0),
                            "absolute",
                        ]);
                        a.current_time_ms = target;
                        cx.notify();
                    }
                    None => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
