use crate::{app::CinlumApp, state::VideoFit};
use gpui::{
    Context, Entity, FocusHandle, Focusable, MouseButton, Render, RenderImage, Window, div,
    prelude::*, px, rgb,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use velorra::PressIconButton;

#[derive(Clone, Debug, PartialEq, Eq)]
struct SkipIdentity {
    session: u64,
    key: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PromptAction {
    Cancel,
    Skip,
}

impl PromptAction {
    fn shortcut(key: &str, countdown: bool) -> Option<Self> {
        match key {
            "c" if countdown => Some(Self::Cancel),
            "s" => Some(Self::Skip),
            _ => None,
        }
    }
}

impl SkipIdentity {
    fn permits(
        &self,
        action: PromptAction,
        session: u64,
        key: Option<&str>,
        transitioning: bool,
    ) -> bool {
        self.session == session
            && key == Some(self.key.as_str())
            && (action == PromptAction::Cancel || !transitioning)
    }

    fn perform(&self, action: PromptAction, app: &mut CinlumApp, cx: &mut Context<CinlumApp>) {
        let Some(v) = &app.active_video else { return };
        let Some(skip) = v.visible_skip() else { return };
        if !self.permits(
            action,
            v.video_requests.session(),
            v.active_skip_key.as_deref(),
            v.transitioning,
        ) {
            return;
        }
        match action {
            PromptAction::Cancel if skip.auto_skip_countdown.is_some() => {
                app.video_cancel_auto_skip(false, cx)
            }
            PromptAction::Cancel => {}
            PromptAction::Skip => app.video_skip_active_marker(cx),
        }
    }
}

#[test]
fn pip_prompt_requires_both_session_and_source_marker() {
    use PromptAction::*;
    let identity = SkipIdentity {
        session: 8,
        key: "Intro:0:10000".into(),
    };
    let key = Some(identity.key.as_str());
    for action in [Cancel, Skip] {
        assert!(identity.permits(action, 8, key, false));
        assert!(!identity.permits(action, 9, key, false));
        assert!(!identity.permits(action, 8, Some("Credits:0:10000"), false));
        assert!(!identity.permits(action, 8, None, false));
    }
    assert!(identity.permits(Cancel, 8, key, true));
    assert!(!identity.permits(Cancel, 9, key, true));
    assert!(!identity.permits(Skip, 8, key, true));
    assert_eq!(PromptAction::shortcut("c", true), Some(Cancel));
    assert_eq!(PromptAction::shortcut("c", false), None);
    assert_eq!(PromptAction::shortcut("s", false), Some(Skip));
    assert_eq!(PromptAction::shortcut("space", true), None);
}

pub struct FloatingPlayer {
    app: Entity<CinlumApp>,
    frame: Option<Arc<RenderImage>>,
    #[cfg(target_os = "macos")]
    video_surface: Option<crate::mpv_surface::MacVideoSurface>,
    error: Option<String>,
    skip: Option<(SkipIdentity, crate::state::ActiveSkipPrompt)>,
    playing: bool,
    zoom: f64,
    fit: VideoFit,
    show_controls: bool,
    last_interaction: Instant,
    focus_handle: FocusHandle,
}

impl FloatingPlayer {
    pub fn new(
        app: Entity<CinlumApp>,
        frame: Option<Arc<RenderImage>>,
        playing: bool,
        zoom: f64,
        fit: VideoFit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        velorra::configure_floating_window(window);
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        #[cfg(target_os = "macos")]
        let video_surface = {
            let player = app
                .read(cx)
                .active_video
                .as_ref()
                .and_then(|v| v.player.as_ref())
                .filter(|p| p.uses_native_surface())
                .cloned();
            player.and_then(|player| {
                let surface = crate::mpv_surface::MacVideoSurface::new(window, cx).ok()?;
                surface.seed_surface(player.latest_surface());
                player.set_surface_presenter(Some(surface.presenter()));
                Some(surface)
            })
        };
        #[cfg(target_os = "macos")]
        let uses_native_surface = video_surface.is_some();
        #[cfg(not(target_os = "macos"))]
        let uses_native_surface = false;
        // The small window owns the frame pump. The hidden main window still polls
        // playback status, but never renders or uploads a second copy of the video.
        cx.spawn_in(window, async move |weak, cx| {
            loop {
                let delay = if uses_native_surface {
                    Duration::from_millis(160)
                } else {
                    Duration::from_millis(16)
                };
                cx.background_executor().timer(delay).await;
                if weak
                    .update_in(cx, |this, window, cx| {
                        let snapshot = this.app.update(cx, |app, _| {
                            if !app.pip_window.is_some_and(|pip| {
                                pip.window_id() == window.window_handle().window_id()
                            }) {
                                return None;
                            }
                            let changed = app.pump_video_frame(window);
                            app.active_video.as_ref().map(|v| {
                                (
                                    changed,
                                    v.current_frame.clone(),
                                    v.error.clone(),
                                    v.is_playing,
                                    v.zoom,
                                    v.fit_mode,
                                    v.visible_skip().zip(v.active_skip_key.as_ref()).map(
                                        |(prompt, key)| {
                                            (
                                                SkipIdentity {
                                                    session: v.video_requests.session(),
                                                    key: key.clone(),
                                                },
                                                prompt.clone(),
                                            )
                                        },
                                    ),
                                )
                            })
                        });
                        if let Some((changed, frame, error, playing, zoom, fit, skip)) = snapshot {
                            let controls = !playing
                                || error.is_some()
                                || this.last_interaction.elapsed() < Duration::from_secs(2);
                            if this.show_controls && !controls {
                                crate::lifecycle::hide_idle_player_cursor(window, cx);
                            }
                            if changed
                                || this.skip != skip
                                || this.error != error
                                || this.playing != playing
                                || this.zoom != zoom
                                || this.fit != fit
                                || this.show_controls != controls
                            {
                                this.frame = frame;
                                this.skip = skip;
                                this.error = error;
                                this.playing = playing;
                                this.zoom = zoom;
                                this.fit = fit;
                                this.show_controls = controls;
                                cx.notify();
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            app,
            frame,
            #[cfg(target_os = "macos")]
            video_surface,
            error: None,
            skip: None,
            playing,
            zoom,
            fit,
            show_controls: true,
            last_interaction: Instant::now(),
            focus_handle,
        }
    }

    pub fn release_frame(&mut self, window: &mut Window) {
        if let Some(frame) = self.frame.take() {
            let _ = window.drop_image(frame);
        }
    }

    pub fn return_to_main(&self, cx: &mut Context<Self>) {
        // Finish the input callback before closing this window or updating the main one.
        let app = self.app.clone();
        cx.defer(move |cx| app.update(cx, |app, cx| app.video_return_from_pip(cx)));
    }
}

impl Focusable for FloatingPlayer {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for FloatingPlayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let video_aspect = self
            .app
            .read(cx)
            .active_video
            .as_ref()
            .and_then(|v| v.video_aspect);
        #[cfg(target_os = "macos")]
        let native_view = if let Some(surface) = &mut self.video_surface {
            if let Some(player) = self
                .app
                .read(cx)
                .active_video
                .as_ref()
                .and_then(|v| v.player.as_ref())
            {
                let vp = window.viewport_size();
                let scale = window.scale_factor();
                player.set_render_size(
                    (f32::from(vp.width) * scale).max(320.0) as u32,
                    (f32::from(vp.height) * scale).max(180.0) as u32,
                );
            }
            surface.sync_layout(
                crate::mpv_surface::VideoLayoutParams {
                    fit: self.fit,
                    zoom: self.zoom,
                    video_aspect,
                    corner_radius: 10.0,
                },
                rgb(0x000000),
                cx,
            );
            Some(surface.native_view())
        } else {
            None
        };
        #[cfg(not(target_os = "macos"))]
        let native_view: Option<gpui::NativeView> = None;

        div()
            .size_full()
            .relative()
            .bg(rgb(0))
            .rounded(px(10.0))
            .overflow_hidden()
            // Paint NativeView behind the interactive PiP drag/hover layer.
            .when_some(native_view, |el, view| {
                el.child(div().absolute().inset_0().child(view))
            })
            .child(
                velorra::window_drag_region_with_double_click(
                    "pip-player",
                    cx.listener(|this, _, window, cx| {
                        window.focus(&this.focus_handle, cx);
                        this.app
                            .update(cx, |app, cx| app.video_toggle_play_pause(cx));
                    }),
                )
                .track_focus(&self.focus_handle)
                .absolute()
                .inset_0()
                .occlude()
                .rounded(px(10.0))
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_move(cx.listener(|this, _, _, cx| {
                    this.last_interaction = Instant::now();
                    if !this.show_controls {
                        this.show_controls = true;
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        window.focus(&this.focus_handle, cx);
                    }),
                )
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    if !event.keystroke.modifiers.modified()
                        && this.error.is_none()
                        && let Some((identity, prompt)) = &this.skip
                        && let Some(action) = PromptAction::shortcut(
                            &event.keystroke.key,
                            prompt.auto_skip_countdown.is_some(),
                        )
                    {
                        cx.stop_propagation();
                        if !event.is_held {
                            this.app
                                .update(cx, |app, cx| identity.perform(action, app, cx));
                        }
                        return;
                    }
                    match event.keystroke.key.as_str() {
                        "space" => this
                            .app
                            .update(cx, |app, cx| app.video_toggle_play_pause(cx)),
                        "left" => this
                            .app
                            .update(cx, |app, cx| app.video_seek_relative(-10.0, cx)),
                        "right" => this
                            .app
                            .update(cx, |app, cx| app.video_seek_relative(10.0, cx)),
                        "m" => this.app.update(cx, |app, cx| app.video_toggle_mute(cx)),
                        "escape" | "p" => this.return_to_main(cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                    this.last_interaction = Instant::now();
                }))
                .when(
                    {
                        #[cfg(target_os = "macos")]
                        {
                            self.video_surface.is_none()
                        }
                        #[cfg(not(target_os = "macos"))]
                        {
                            true
                        }
                    },
                    |el| {
                        el.when_some(self.frame.clone(), |el, frame| {
                            el.child(super::player::video_image(
                                frame,
                                self.fit,
                                self.zoom,
                                video_aspect,
                                window.viewport_size().width.into(),
                                window.viewport_size().height.into(),
                            ))
                        })
                    },
                )
                .when_some(self.error.clone(), |el, error| {
                    el.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(rgb(0))
                            .px(px(40.))
                            .text_color(rgb(0xffffff))
                            .child(error),
                    )
                })
                // X11 drag uses bubbling; keep the parent hover live over controls.
                .when(self.show_controls, |el| {
                    el.when(self.error.is_none(), |el| {
                        el.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    PressIconButton::new(
                                        "pip-play-pause",
                                        if self.playing {
                                            "icons/pause.svg"
                                        } else {
                                            "icons/play.svg"
                                        },
                                    )
                                    .when(!cfg!(target_os = "linux"), |button| button.occlude())
                                    .size(56.0)
                                    .icon_size(30.0)
                                    .on_press(cx.listener(
                                        |this, _, window, cx| {
                                            window.focus(&this.focus_handle, cx);
                                            this.last_interaction = Instant::now();
                                            this.app.update(cx, |app, cx| {
                                                app.video_toggle_play_pause(cx)
                                            });
                                        },
                                    )),
                                ),
                        )
                    })
                    .child(
                        div().absolute().top(px(6.0)).right(px(6.0)).child(
                            PressIconButton::new("pip-return", "icons/picture-in-picture.svg")
                                .when(!cfg!(target_os = "linux"), |button| button.occlude())
                                .size(40.0)
                                .icon_size(20.0)
                                .on_press(cx.listener(|this, _, _, cx| this.return_to_main(cx))),
                        ),
                    )
                })
                .when_some(
                    self.skip.as_ref().filter(|_| self.error.is_none()),
                    |el, (identity, skip)| {
                        let cancel = identity.clone();
                        let seek = identity.clone();
                        let label = skip.auto_skip_countdown.map_or_else(
                            || skip.label.clone(),
                            |seconds| format!("{} ({seconds}s)", skip.label),
                        );
                        el.child(
                            div()
                                .absolute()
                                .bottom(px(10.))
                                .right(px(10.))
                                .flex()
                                .gap_1()
                                .text_color(rgb(0xffffff))
                                .text_size(px(12.))
                                .rounded(px(6.))
                                .bg(gpui::rgba(0x000000cc))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .when(skip.auto_skip_countdown.is_some(), |el| {
                                    el.child(
                                        div()
                                            .id("pip-cancel-skip")
                                            .p(px(8.))
                                            .cursor_pointer()
                                            .child("Cancel (C)")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.app.update(cx, |app, cx| {
                                                    cancel.perform(PromptAction::Cancel, app, cx);
                                                });
                                            })),
                                    )
                                })
                                .child(
                                    div()
                                        .id("pip-skip")
                                        .p(px(8.))
                                        .cursor_pointer()
                                        .child(format!("{label} (S)"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.app.update(cx, |app, cx| {
                                                seek.perform(PromptAction::Skip, app, cx);
                                            });
                                        })),
                                ),
                        )
                    },
                )
                .child(velorra::window_resize_handles(window)),
            )
    }
}

/// Keep only PiP on screen without destroying the main window or its playback state.
pub fn hide_main_window(window: &Window) {
    velorra::hide_window(window);
}

pub fn show_main_window(window: &mut Window) {
    // Background launches are used for visual verification and must not steal focus.
    #[cfg(feature = "debug-bridge")]
    let activate = !velorra::is_background_launch();
    #[cfg(not(feature = "debug-bridge"))]
    let activate = true;
    velorra::show_window(window, activate);
}
