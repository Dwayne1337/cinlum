use gpui::{
    AnyElement, Context, ImageSource, MouseButton, ObjectFit, SharedString, canvas, div, img,
    linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba, svg,
};

pub use super::floating_player::FloatingPlayer;
use crate::app::CinlumApp;
use crate::state::{PlayerPanel, VideoFit};
use crate::theme::{Palette, format_duration_ms, media_subtitle_line};
use crate::views::icon_svg;

// mpv already letterboxes Fit frames. Fit the picture inside those bars
// to the new viewport, otherwise an aspect change can add bars on all sides.
fn fit_frame_scale(frame_aspect: f32, video_aspect: f32, viewport_aspect: f32) -> f32 {
    let picture_width = frame_aspect.min(video_aspect);
    let picture_height = picture_width / video_aspect;
    let fit_picture = (viewport_aspect / picture_width).min(1.0 / picture_height);
    let fit_frame = (viewport_aspect / frame_aspect).min(1.0);
    fit_picture / fit_frame
}

pub(super) fn video_image(
    frame: std::sync::Arc<gpui::RenderImage>,
    fit: VideoFit,
    zoom: f64,
    aspect: Option<f32>,
    width: f32,
    height: f32,
) -> gpui::Img {
    let mut scale = zoom as f32;
    let mode = match fit {
        VideoFit::Stretch => ObjectFit::Fill,
        VideoFit::Fill => ObjectFit::Cover,
        VideoFit::Fit => {
            if let Some(aspect) = aspect.filter(|a| a.is_finite() && *a > 0.0)
                && width > 0.0
                && height > 0.0
            {
                let size = frame.size(0);
                scale *= fit_frame_scale(
                    size.width.0 as f32 / size.height.0 as f32,
                    aspect,
                    width / height,
                );
            }
            ObjectFit::Contain
        }
    };
    img(ImageSource::Render(frame))
        .w(gpui::relative(scale))
        .h(gpui::relative(scale))
        .flex_none()
        .object_fit(mode)
}

#[test]
fn resizing_fits_picture_without_double_letterboxing() {
    // A square picture within a wide or tall frame should fill a square viewport.
    assert_eq!(fit_frame_scale(2.0, 1.0, 1.0), 2.0);
    assert_eq!(fit_frame_scale(0.5, 1.0, 1.0), 2.0);
    assert_eq!(fit_frame_scale(2.0, 1.0, 1.5), 2.0 / 1.5);
    assert_eq!(fit_frame_scale(2.0, 1.0, 2.0), 1.0);
    assert_eq!(fit_frame_scale(2.0, 2.0, 0.5), 1.0);
}

/// Full-window cinematic GPUI video player overlay powered by cross-platform libmpv BGRA frames.
pub fn render_video_player(
    this: &CinlumApp,
    p: Palette,
    window: &gpui::Window,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let Some(v) = &this.active_video else {
        return div().into_any_element();
    };

    let viewport_width: f32 = window.viewport_size().width.into();
    let show_labels = viewport_width >= 1440.0;
    let speed_label = format!("{}x", v.speed);
    let progress = if v.duration_ms > 0 {
        (v.current_time_ms as f32 / v.duration_ms as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let volume_ratio = if v.is_muted {
        0.0
    } else {
        v.volume.clamp(0.0, 1.0) as f32
    };
    let subtitle_line = media_subtitle_line(&v.item);
    let scrub_bounds_paint = v.scrub_bounds.clone();
    let vol_bounds_paint = v.volume_bounds.clone();
    let vol_bounds_click = v.volume_bounds.clone();

    #[cfg(target_os = "macos")]
    let native_surface = this
        .video_surface
        .as_ref()
        .filter(|_| {
            v.has_frame()
                && v.player
                    .as_ref()
                    .is_some_and(|player| player.uses_native_surface())
        })
        .map(|surface| surface.native_view());
    #[cfg(target_os = "macos")]
    let has_native_surface = native_surface.is_some();
    #[cfg(not(target_os = "macos"))]
    let native_surface: Option<gpui::NativeView> = None;
    #[cfg(not(target_os = "macos"))]
    let has_native_surface = false;

    div()
        .id("video-player-root")
        .absolute()
        .inset_0()
        // The entire player owns input, including bare video and letterbox areas.
        // Opaque paint alone does not block the browsing controls underneath.
        .occlude()
        .bg(rgb(0x000000))
        // Paint NativeView BEFORE the interactive layer: NativeViewElement inserts
        // HitboxBehavior::BlockMouse, so every mouse listener (hover/HUD reveal,
        // click play/pause, scrubbing) must sit in front of it.
        .when_some(native_surface, |el, native_view| {
            el.child(div().absolute().inset_0().child(native_view))
        })
        .child(
            div()
                .id("video-player-interactive")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .flex_col()
                .on_mouse_move(cx.listener(|app, ev: &gpui::MouseMoveEvent, window, cx| {
                    app.video_touch_hud(cx);
                    let Some(v) = &mut app.active_video else {
                        return;
                    };
                    if ev.pressed_button != Some(MouseButton::Left) {
                        v.seek_dragging = false;
                        v.volume_dragging = false;
                        return;
                    }
                    let (seek, volume) = (v.seek_dragging, v.volume_dragging);
                    if seek {
                        app.video_hover_seek(ev.position.x, window, cx);
                    }
                    if volume {
                        let bounds = app
                            .active_video
                            .as_ref()
                            .and_then(|v| *v.volume_bounds.lock().unwrap());
                        if let Some(b) = bounds {
                            let x: f32 = (ev.position.x - b.origin.x).into();
                            let w: f32 = b.size.width.into();
                            app.video_set_volume((x / w.max(1.0)).clamp(0.0, 1.0) as f64, cx);
                        }
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|app, _, _, _| {
                        if let Some(v) = &mut app.active_video {
                            v.volume_dragging = false;
                        }
                    }),
                )
                // 1. Live GPU video surface (clicks here either close open popovers or toggle play/pause; double-click = fullscreen)
                .child(
                    div()
                        .id("video-surface")
                        .absolute()
                        .inset_0()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|app, ev: &gpui::MouseDownEvent, window, cx| {
                                app.video_surface_click(ev.click_count, window, cx);
                            }),
                        )
                        .when(!has_native_surface, |el| {
                            el.child(match &v.current_frame {
                                Some(frame) => video_image(
                                    frame.clone(),
                                    v.fit_mode,
                                    v.zoom,
                                    v.video_aspect,
                                    viewport_width,
                                    window.viewport_size().height.into(),
                                )
                                .into_any_element(),
                                None => div()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap_3()
                                    .when(v.error.is_none(), |el| {
                                        el.child(
                                            div()
                                                .w(px(44.0))
                                                .h(px(44.0))
                                                .rounded_full()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(icon_svg("icons/play.svg", 20.0, p.accent)),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.5))
                                                .text_color(rgb(0xA3A3A3))
                                                .child("Starting stream..."),
                                        )
                                    })
                                    .into_any_element(),
                            })
                        }),
                )
                .when(
                    this.settings.ambient_lighting
                        && v.fit_mode == VideoFit::Fit
                        && (v.zoom - 1.0).abs() < 0.01,
                    |el| {
                        let height: f32 = window.viewport_size().height.into();
                        let aspect = v
                            .player
                            .as_ref()
                            .and_then(|p| p.get_double("video-params/aspect"))
                            .unwrap_or(16.0 / 9.0) as f32;
                        let vertical = ((height - viewport_width / aspect.max(0.1)) / 2.0).max(0.0);
                        let horizontal = ((viewport_width - height * aspect) / 2.0).max(0.0);
                        #[cfg(target_os = "macos")]
                        let color = v
                            .player
                            .as_ref()
                            .and_then(|player| player.ambient_color_rgba())
                            .map(rgba)
                            .unwrap_or_else(|| ambient_color(v.current_frame.as_ref()));
                        #[cfg(not(target_os = "macos"))]
                        let color = ambient_color(v.current_frame.as_ref());
                        el.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .h(px(vertical))
                                .bg(color),
                        )
                        .child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .right_0()
                                .h(px(vertical))
                                .bg(color),
                        )
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left_0()
                                .w(px(horizontal))
                                .bg(color),
                        )
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .right_0()
                                .w(px(horizontal))
                                .bg(color),
                        )
                    },
                )
                .when(v.is_buffering && v.has_frame() && v.error.is_none(), |el| {
                    el.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .px_4()
                                    .py_2()
                                    .rounded_full()
                                    .bg(rgba(0x000000AA))
                                    .text_size(px(13.0))
                                    .text_color(rgb(0xFFFFFF))
                                    .child("Buffering…"),
                            ),
                    )
                })
                .when(
                    this.settings.auto_play_next
                        && !v.next_up_cancelled
                        && !v.sleep_at_end
                        && v.duration_ms > 0
                        && (1..=30_000).contains(&(v.duration_ms - v.current_time_ms))
                        && (this.video_queue.next().is_some() || v.session.next_item.is_some())
                        && this.can_advance_video(),
                    |el| {
                        let queued = this.video_queue.next();
                        let queued_id = queued.map(|entry| entry.id);
                        let next = queued
                            .map(|entry| &entry.item)
                            .or(v.session.next_item.as_ref())
                            .unwrap()
                            .clone();
                        el.child(
                            div()
                                .absolute()
                                .right(px(24.0))
                                .bottom(px(160.0))
                                .w(px(320.0))
                                .p_4()
                                .rounded(px(12.0))
                                .bg(rgba(0x111111EE))
                                .occlude()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(div().text_size(px(11.0)).text_color(rgb(0xA3A3A3)).child(
                                    SharedString::from(format!(
                                        "UP NEXT · {}s",
                                        ((v.duration_ms - v.current_time_ms) / 1000).max(0)
                                    )),
                                ))
                                .child(
                                    div()
                                        .text_size(px(14.0))
                                        .text_color(rgb(0xFFFFFF))
                                        .child(SharedString::from(next.title.clone())),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .gap_2()
                                        .child(super::player_settings::small_button(
                                            "play-up-next".into(),
                                            "Play now".into(),
                                            true,
                                            p,
                                            move |app, window, cx| {
                                                if app.can_advance_video() {
                                                    if let Some(id) = queued_id {
                                                        app.play_queued(id, true, window, cx)
                                                    } else {
                                                        app.play_item(
                                                            next.clone(),
                                                            None,
                                                            window,
                                                            cx,
                                                        )
                                                    }
                                                }
                                            },
                                            cx,
                                        ))
                                        .child(super::player_settings::small_button(
                                            "cancel-up-next".into(),
                                            "Cancel".into(),
                                            false,
                                            p,
                                            |app, _, cx| {
                                                if let Some(v) = &mut app.active_video {
                                                    v.next_up_cancelled = true;
                                                }
                                                cx.notify();
                                            },
                                            cx,
                                        )),
                                ),
                        )
                    },
                )
                // 2. Error card (occludes clicks so it never toggles play/pause)
                .when_some(v.error.clone(), |el, err| {
                    el.child(
                        div()
                            .absolute()
                            .inset_0()
                            .occlude()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .max_w(px(480.0))
                                    .p(px(26.0))
                                    .rounded(px(16.0))
                                    .bg(rgba(0x111111F2))
                                    .border_1()
                                    .border_color(rgba(0xEF444466))
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap_3()
                                    .child(icon_svg("icons/alert-triangle.svg", 32.0, p.danger))
                                    .child(
                                        div()
                                            .text_size(px(16.0))
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(rgb(0xFFFFFF))
                                            .child("Playback Error"),
                                    )
                                    .child(
                                        div()
                                            .text_center()
                                            .text_size(px(13.0))
                                            .text_color(rgb(0xD4D4D4))
                                            .child(SharedString::from(err)),
                                    )
                                    .child(
                                        div()
                                            .id("player-err-close")
                                            .mt(px(4.0))
                                            .px(px(18.0))
                                            .py(px(9.0))
                                            .rounded(px(10.0))
                                            .bg(p.accent)
                                            .text_color(p.accent_text)
                                            .text_size(px(13.0))
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .cursor_pointer()
                                            .child("Close Player")
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(|app, _, window, cx| {
                                                cx.stop_propagation();
                                                app.close_video_player(window, cx);
                                            })),
                                    ),
                            ),
                    )
                })
                // A brief, unboxed icon pulse replaces play/pause text notifications.
                .when_some(
                    v.playback_feedback.filter(|_| v.error.is_none()),
                    |el, feedback| {
                        let progress =
                            (feedback.started.elapsed().as_secs_f32() / 0.65).clamp(0.0, 1.0);
                        let enter = (progress / 0.16).min(1.0);
                        let fade = ((1.0 - progress) / 0.55).clamp(0.0, 1.0);
                        let size = 48.0 + 14.0 * (1.0 - (1.0 - progress).powi(3));
                        el.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    div()
                                        .size(px(80.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .opacity(enter * fade)
                                        .child(icon_svg(
                                            if feedback.playing {
                                                "icons/play.svg"
                                            } else {
                                                "icons/pause.svg"
                                            },
                                            size,
                                            rgb(0xFFFFFF),
                                        )),
                                ),
                        )
                    },
                )
                // Other action feedback stays discreet, without notification bubbles.
                .when_some(v.osd_toast.clone(), |el, message| {
                    el.child(
                        div()
                            .absolute()
                            .left(px(28.0))
                            .bottom(if v.show_controls { px(86.0) } else { px(28.0) })
                            .max_w(px(560.0))
                            .text_size(px(12.5))
                            .text_color(rgb(0xFFFFFF))
                            .child(SharedString::from(message)),
                    )
                })
                // 4. Cinematic Skip Intro / Recap / Opening / Credits pill
                .when_some(v.visible_skip(), |el, prompt| {
                    let label = match prompt.auto_skip_countdown {
                        Some(sec) if sec > 0 => format!("{} ({sec}s)", prompt.label),
                        _ => prompt.label.clone(),
                    };
                    el.child(
                        div()
                            .absolute()
                            .bottom(if v.show_controls { px(82.0) } else { px(38.0) })
                            .right(px(28.0))
                            .occlude()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(prompt.auto_skip_countdown.is_some(), |el| {
                                el.child(hud_icon_button(
                                    this,
                                    "cancel-auto-skip",
                                    "icons/x.svg",
                                    Some("Cancel"),
                                    false,
                                    p,
                                    |app, _, cx| app.video_cancel_auto_skip(false, cx),
                                    cx,
                                ))
                            })
                            .child(
                                div()
                                    .id("skip-marker-pill")
                                    .px(px(18.0))
                                    .py(px(10.0))
                                    .rounded_full()
                                    .bg(p.accent)
                                    .hover(|s| s.opacity(0.92))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_color(p.accent_text)
                                    .text_size(px(13.5))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .cursor_pointer()
                                    .child(icon_svg("icons/fast-forward.svg", 15.0, p.accent_text))
                                    .child(SharedString::from(label))
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        cx.stop_propagation();
                                        app.video_skip_active_marker(cx);
                                    })),
                            ),
                    )
                })
                // Invisible top drag strip when HUD is hidden in windowed mode so moving
                // the player window works cleanly without toggling playback.
                .when(!v.show_controls && !window.is_fullscreen(), |el| {
                    el.child(
                        div()
                            .id("player-hidden-drag")
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px(28.0))
                            .on_mouse_down(MouseButton::Left, |ev, window, cx| {
                                cx.stop_propagation();
                                if ev.click_count >= 2 {
                                    window.toggle_fullscreen();
                                } else {
                                    window.start_window_move();
                                }
                            }),
                    )
                })
                // 5. Top Gradient HUD Bar (occludes clicks so buttons NEVER trigger play/pause!)
                .when(v.show_controls, |el| {
                    el.child(
                        div()
                            .id("player-top-hud")
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .occlude()
                            .on_mouse_down(MouseButton::Left, |ev, window, cx| {
                                cx.stop_propagation();
                                if ev.click_count >= 2 {
                                    window.toggle_fullscreen();
                                } else if !window.is_fullscreen() {
                                    window.start_window_move();
                                }
                            })
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .pl(px(
                                if cfg!(target_os = "macos") && !window.is_fullscreen() {
                                    82.0
                                } else {
                                    24.0
                                },
                            ))
                            .pr(px(24.0))
                            .pt(px(11.0))
                            .pb(px(24.0))
                            .bg(linear_gradient(
                                180.0,
                                linear_color_stop(rgba(0x000000D4), 0.0),
                                linear_color_stop(rgba(0x00000000), 1.0),
                            ))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .id("player-close-btn")
                                            .flex_none()
                                            .h(px(36.0))
                                            .px(px(6.0))
                                            .rounded_full()
                                            .hover(|s| s.opacity(0.7))
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .text_color(rgb(0xFFFFFF))
                                            .text_size(px(13.0))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .cursor_pointer()
                                            .child(icon_svg(
                                                "icons/chevron-left.svg",
                                                16.0,
                                                rgb(0xFFFFFF),
                                            ))
                                            .child("Back")
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(|app, _, window, cx| {
                                                cx.stop_propagation();
                                                app.close_video_player(window, cx);
                                            })),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .flex()
                                            .items_center()
                                            .gap(px(12.0))
                                            .child(
                                                div()
                                                    .min_w(px(0.0))
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_ellipsis()
                                                    .text_size(px(16.0))
                                                    .font_weight(gpui::FontWeight::BOLD)
                                                    .text_color(rgb(0xFFFFFF))
                                                    .child(SharedString::from(
                                                        v.item.title.clone(),
                                                    )),
                                            )
                                            .when(!subtitle_line.is_empty(), |sub_el| {
                                                sub_el.child(
                                                    div()
                                                        .flex_none()
                                                        .whitespace_nowrap()
                                                        .text_size(px(12.0))
                                                        .text_color(rgb(0xC2C9D6))
                                                        .child(SharedString::from(subtitle_line)),
                                                )
                                            }),
                                    ),
                            ),
                    )
                })
                // 6. Floating Popovers (Audio / Subtitles / Chapters) anchored cleanly above the bottom dock
                .when(v.show_controls && v.show_audio_menu, |el| {
                    let rows: Vec<AnyElement> = v
                        .session
                        .audio_streams
                        .iter()
                        .enumerate()
                        .map(|(idx, st)| {
                            let sid = st.id.clone();
                            let title = st.display_title.clone();
                            let active = v.selected_audio_id.as_deref() == Some(st.id.as_str());
                            popover_row(
                                format!("aud-opt-{}", st.id),
                                title.clone(),
                                (!st.codec.is_empty()).then(|| st.codec.to_uppercase()),
                                active,
                                p,
                                move |app, _, cx| {
                                    app.video_select_audio(sid.clone(), idx, title.clone(), cx);
                                },
                                cx,
                            )
                        })
                        .collect();
                    el.child(floating_popover(this, "Audio Track", rows, p, cx))
                })
                .when(v.show_controls && v.show_sub_menu, |el| {
                    let mut rows: Vec<AnyElement> = vec![popover_row(
                        "sub-opt-off".into(),
                        "Off".into(),
                        None,
                        v.selected_subtitle_id.is_none(),
                        p,
                        |app, _, cx| app.video_select_subtitle(None, cx),
                        cx,
                    )];
                    for st in &v.session.subtitle_streams {
                        let st_c = st.clone();
                        let active = v.selected_subtitle_id.as_deref() == Some(st.id.as_str());
                        rows.push(popover_row(
                            format!("sub-opt-{}", st.id),
                            st.display_title.clone(),
                            (!st.codec.is_empty()).then(|| st.codec.to_uppercase()),
                            active,
                            p,
                            move |app, _, cx| app.video_select_subtitle(Some(st_c.clone()), cx),
                            cx,
                        ));
                    }
                    el.child(floating_popover(this, "Subtitles", rows, p, cx))
                })
                .when(
                    v.show_controls && v.show_chapters_menu && !v.session.chapters.is_empty(),
                    |el| {
                        let mut rows: Vec<AnyElement> = vec![
                            popover_row(
                                "chapter-previous".into(),
                                "Previous chapter".into(),
                                crate::playback::fallback_hint(
                                    &this.settings.hotkeys,
                                    "previous_chapter",
                                )
                                .map(str::to_owned),
                                false,
                                p,
                                |app, _, cx| app.video_step_chapter(-1, cx),
                                cx,
                            ),
                            popover_row(
                                "chapter-next".into(),
                                "Next chapter".into(),
                                crate::playback::fallback_hint(
                                    &this.settings.hotkeys,
                                    "next_chapter",
                                )
                                .map(str::to_owned),
                                false,
                                p,
                                |app, _, cx| app.video_step_chapter(1, cx),
                                cx,
                            ),
                        ];
                        rows.extend(
                            v.session
                                .chapters
                                .iter()
                                .enumerate()
                                .map(|(index, ch)| {
                                    let start = ch.start_ms;
                                    let active = crate::playback::chapter_active(
                                        &v.session.chapters,
                                        index,
                                        v.current_time_ms,
                                        v.duration_ms,
                                    );
                                    popover_row(
                                        format!("ch-opt-{}", ch.id),
                                        ch.title.clone(),
                                        Some(format_duration_ms(ch.start_ms)),
                                        active,
                                        p,
                                        move |app, _, cx| {
                                            app.video_seek_to_ms(start, cx);
                                            if let Some(v) = &mut app.active_video {
                                                v.show_chapters_menu = false;
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    )
                                })
                                .collect::<Vec<_>>(),
                        );
                        el.child(floating_popover(this, "Chapters", rows, p, cx))
                    },
                )
                // 7. One continuous row for transport, timeline and player actions.
                .when(v.show_controls, |el| {
                    let options = div()
                        .id("player-inline-options")
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(hud_icon_button(
                            this,
                            "hud-speed",
                            "icons/gauge.svg",
                            if show_labels {
                                Some(speed_label.as_str())
                            } else {
                                None
                            },
                            (v.speed - 1.0).abs() > 0.01,
                            p,
                            |app, _, cx| app.open_player_panel(PlayerPanel::Speed, cx),
                            cx,
                        ))
                        .when(!v.session.chapters.is_empty(), |r| {
                            r.child(hud_icon_button(
                                this,
                                "hud-chapters",
                                "icons/layers.svg",
                                None,
                                v.show_chapters_menu,
                                p,
                                |app, _, cx| {
                                    if let Some(v) = &mut app.active_video {
                                        v.show_chapters_menu = !v.show_chapters_menu;
                                        v.panel = None;
                                        v.show_audio_menu = false;
                                        v.show_sub_menu = false;
                                    }
                                    app.video_touch_hud(cx);
                                },
                                cx,
                            ))
                        })
                        .when(!v.session.audio_streams.is_empty(), |r| {
                            r.child(hud_icon_button(
                                this,
                                "hud-audio",
                                "icons/audio-lines.svg",
                                None,
                                v.show_audio_menu,
                                p,
                                |app, _, cx| {
                                    if let Some(v) = &mut app.active_video {
                                        v.show_audio_menu = !v.show_audio_menu;
                                        v.panel = None;
                                        v.show_sub_menu = false;
                                        v.show_chapters_menu = false;
                                    }
                                    app.video_touch_hud(cx);
                                },
                                cx,
                            ))
                        })
                        .child(hud_icon_button(
                            this,
                            "hud-subs",
                            "icons/subtitles.svg",
                            None,
                            v.show_sub_menu,
                            p,
                            |app, _, cx| {
                                if let Some(v) = &mut app.active_video {
                                    v.show_sub_menu = !v.show_sub_menu;
                                    v.panel = None;
                                    v.show_audio_menu = false;
                                    v.show_chapters_menu = false;
                                }
                                app.video_touch_hud(cx);
                            },
                            cx,
                        ))
                        .child(hud_icon_button(
                            this,
                            "hud-zoom",
                            "icons/zoom-in.svg",
                            None,
                            (v.zoom - 1.0).abs() > 0.01 || v.panel == Some(PlayerPanel::Zoom),
                            p,
                            |app, _, cx| app.open_player_panel(PlayerPanel::Zoom, cx),
                            cx,
                        ))
                        .child(hud_icon_button(
                            this,
                            "hud-settings",
                            "icons/sliders.svg",
                            None,
                            v.panel.is_some(),
                            p,
                            |app, _, cx| app.open_player_panel(PlayerPanel::Settings, cx),
                            cx,
                        ))
                        .child(hud_icon_button(
                            this,
                            "hud-pip",
                            "icons/picture-in-picture.svg",
                            None,
                            this.pip_window.is_some(),
                            p,
                            |app, window, cx| app.video_toggle_pip(window, cx),
                            cx,
                        ))
                        .child(hud_icon_button(
                            this,
                            "hud-mini-player",
                            "icons/in-app-mini-player.svg",
                            None,
                            this.mini_player.is_some(),
                            p,
                            |app, window, cx| app.video_toggle_mini_player(window, cx),
                            cx,
                        ))
                        .child(hud_icon_button(
                            this,
                            "hud-fullscreen",
                            "icons/maximize.svg",
                            None,
                            false,
                            p,
                            |app, window, cx| {
                                window.toggle_fullscreen();
                                app.video_touch_hud(cx);
                            },
                            cx,
                        ));
                    let transport = div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .child(hud_icon_button(
                            this,
                            "hud-back-10",
                            "icons/rotate-ccw.svg",
                            None,
                            false,
                            p,
                            |app, _, cx| app.video_seek_relative(-10.0, cx),
                            cx,
                        ))
                        .child(
                            div()
                                .id("hud-play-pause")
                                .w(px(32.0))
                                .h(px(34.0))
                                .flex_none()
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(|s| s.opacity(0.7))
                                .child(icon_svg(
                                    if v.is_playing {
                                        "icons/pause.svg"
                                    } else {
                                        "icons/play.svg"
                                    },
                                    22.0,
                                    rgb(0xFFFFFF),
                                ))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|app, _, _, cx| {
                                    cx.stop_propagation();
                                    app.video_toggle_play_pause(cx);
                                })),
                        )
                        .child(hud_icon_button(
                            this,
                            "hud-fwd-10",
                            "icons/rotate-cw.svg",
                            None,
                            false,
                            p,
                            |app, _, cx| app.video_seek_relative(10.0, cx),
                            cx,
                        ));
                    let volume = div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(hud_icon_button(
                            this,
                            "hud-mute",
                            if v.is_muted || volume_ratio <= 0.01 {
                                "icons/volume-x.svg"
                            } else {
                                "icons/volume-2.svg"
                            },
                            None,
                            v.is_muted,
                            p,
                            |app, _, cx| app.video_toggle_mute(cx),
                            cx,
                        ))
                        .child(
                            div()
                                .id("player-vol-hit")
                                .relative()
                                .flex_none()
                                .w(px(if viewport_width >= 1180.0 { 72.0 } else { 44.0 }))
                                .h(px(28.0))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |app, ev: &gpui::MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(v) = &mut app.active_video {
                                            v.volume_dragging = true;
                                        }
                                        if let Some(bounds) = *vol_bounds_click.lock().unwrap() {
                                            let width: f32 = bounds.size.width.into();
                                            let x: f32 = (ev.position.x - bounds.origin.x).into();
                                            if width > 1.0 {
                                                app.video_set_volume(
                                                    (x / width).clamp(0.0, 1.0) as f64,
                                                    cx,
                                                );
                                            }
                                        }
                                    }),
                                )
                                .child(
                                    canvas(
                                        move |bounds, _, _| {
                                            *vol_bounds_paint.lock().unwrap() = Some(bounds);
                                        },
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .inset_0(),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(4.0))
                                        .rounded_full()
                                        .bg(rgba(0xFFFFFF2E))
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .h_full()
                                                .w(gpui::relative(volume_ratio))
                                                .bg(rgb(0xFFFFFF)),
                                        ),
                                ),
                        );
                    let transport_and_volume = div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .child(transport)
                        .child(volume);
                    // The bottom HUD occludes the player root, so it cannot receive
                    // releases over the timeline. Finish both clicks and drags here.
                    let finish_seek = |outside: bool| {
                        cx.listener(move |app, event: &gpui::MouseUpEvent, _, cx| {
                            let Some(v) = app.active_video.as_mut().filter(|v| v.seek_dragging)
                            else {
                                return;
                            };
                            v.seek_dragging = false;
                            cx.stop_propagation();
                            if outside {
                                v.seek_preview_ms = None;
                                cx.notify();
                            }
                            if let Some(target) = v.timeline_position_ms(event.position.x) {
                                app.video_seek_to_ms(target, cx);
                            }
                        })
                    };
                    let timeline = div()
                        .id("player-scrub-hit")
                        .relative()
                        .flex_1()
                        .min_w(px(80.0))
                        .h(px(28.0))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|app, ev: &gpui::MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                if let Some(v) = &mut app.active_video {
                                    v.seek_dragging = true;
                                }
                                app.video_hover_seek(ev.position.x, window, cx);
                            }),
                        )
                        .on_mouse_up(MouseButton::Left, finish_seek(false))
                        .on_mouse_up_out(MouseButton::Left, finish_seek(true))
                        .on_mouse_move(cx.listener(|app, ev: &gpui::MouseMoveEvent, window, cx| {
                            app.video_hover_seek(ev.position.x, window, cx)
                        }))
                        .on_hover(cx.listener(|app, hovered, _, cx| {
                            if !hovered
                                && let Some(v) = &mut app.active_video
                                && !v.seek_dragging
                            {
                                v.seek_preview_ms = None;
                                cx.notify();
                            }
                        }))
                        .child(
                            canvas(
                                move |bounds, _, _| {
                                    *scrub_bounds_paint.lock().unwrap() = Some(bounds);
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        )
                        .child(
                            div()
                                .relative()
                                .w_full()
                                .h(px(6.0))
                                .rounded_full()
                                .overflow_hidden()
                                .bg(rgba(0xFFFFFF30))
                                .child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top_0()
                                        .h_full()
                                        .w(gpui::relative(if v.duration_ms > 0 {
                                            (v.buffered_until_ms as f32 / v.duration_ms as f32)
                                                .clamp(0.0, 1.0)
                                        } else {
                                            0.0
                                        }))
                                        .bg(rgba(0xFFFFFF33)),
                                )
                                .child(div().h_full().w(gpui::relative(progress)).bg(p.accent))
                                // Paint chapter dividers last, so progress never hides completed chapters.
                                .children(
                                    v.session
                                        .chapters
                                        .iter()
                                        .filter(|ch| ch.start_ms > 0 && ch.start_ms < v.duration_ms)
                                        .map(|ch| {
                                            div()
                                                .absolute()
                                                .left(gpui::relative(
                                                    ch.start_ms as f32 / v.duration_ms as f32,
                                                ))
                                                .top_0()
                                                .h_full()
                                                .w(px(3.0))
                                                .bg(rgba(0x000000E0))
                                        }),
                                ),
                        );
                    el.child(
                        div()
                            .id("player-bottom-hud")
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .right_0()
                            .occlude()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .px(px(20.0))
                            .pt(px(32.0))
                            .pb(px(16.0))
                            .bg(linear_gradient(
                                0.0,
                                linear_color_stop(rgba(0x000000E4), 0.0),
                                linear_color_stop(rgba(0x00000000), 1.0),
                            ))
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .id("player-transport-row")
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(transport_and_volume)
                                    .when(
                                        v.queue
                                            .iter()
                                            .position(|i| i.id == v.item.id)
                                            .is_some_and(|i| i > 0),
                                        |el| {
                                            el.child(hud_icon_button(
                                                this,
                                                "hud-previous-episode",
                                                "icons/skip-back.svg",
                                                None,
                                                false,
                                                p,
                                                |app, window, cx| {
                                                    app.video_step_episode(-1, window, cx)
                                                },
                                                cx,
                                            ))
                                        },
                                    )
                                    .when(
                                        this.video_queue.next().is_some()
                                            || v.session.next_item.is_some(),
                                        |el| {
                                            el.child(hud_icon_button(
                                                this,
                                                "hud-next-episode",
                                                "icons/skip-forward.svg",
                                                None,
                                                false,
                                                p,
                                                |app, window, cx| {
                                                    app.video_step_episode(1, window, cx)
                                                },
                                                cx,
                                            ))
                                        },
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .w(px(48.0))
                                            .text_right()
                                            .text_size(px(12.0))
                                            .text_color(rgb(0xECEFF6))
                                            .child(SharedString::from(format_duration_ms(
                                                v.current_time_ms,
                                            ))),
                                    )
                                    .child(timeline)
                                    .child(
                                        div()
                                            .flex_none()
                                            .w(px(48.0))
                                            .text_size(px(12.0))
                                            .text_color(rgb(0xA3A3A3))
                                            .child(SharedString::from(format_duration_ms(
                                                v.duration_ms,
                                            ))),
                                    )
                                    .when_some(
                                        crate::theme::playback_end_time_label(
                                            v.duration_ms,
                                            v.current_time_ms,
                                            v.speed,
                                            v.is_playing,
                                        ),
                                        |el, label| {
                                            el.child(
                                                div()
                                                    .id("player-finish-time")
                                                    .flex_none()
                                                    .text_size(px(11.0))
                                                    .text_color(rgb(0xA3A3A3))
                                                    .child(SharedString::from(label)),
                                            )
                                        },
                                    )
                                    .child(options),
                            ),
                    )
                })
                // 8. Seek preview and player settings
                .when_some(v.seek_preview_ms, |el, position| {
                    el.child(
                        div()
                            .id("player-seek-preview")
                            .absolute()
                            .bottom(px(48.0))
                            .left(px(
                                (v.seek_preview_x - 90.0).clamp(20.0, viewport_width - 200.0)
                            ))
                            .w(px(180.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(5.0))
                            .when_some(v.bif_preview.clone(), |el, image| {
                                el.child(
                                    img(ImageSource::Render(image))
                                        .w_full()
                                        .h(px(101.0))
                                        .rounded(px(9.0))
                                        .object_fit(ObjectFit::Cover),
                                )
                            })
                            .child(
                                div()
                                    .w_full()
                                    .text_center()
                                    .text_size(px(12.0))
                                    .text_color(rgb(0xFFFFFF))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(SharedString::from(
                                        match v
                                            .session
                                            .chapters
                                            .iter()
                                            .filter(|ch| ch.start_ms <= position)
                                            .max_by_key(|ch| ch.start_ms)
                                        {
                                            Some(chapter) => format!(
                                                "{} · {}",
                                                format_duration_ms(position),
                                                chapter.title
                                            ),
                                            None => format_duration_ms(position),
                                        },
                                    )),
                            ),
                    )
                })
                .when_some(
                    super::player_settings::render_panel(this, window, p, cx),
                    |el, panel| el.child(panel),
                ),
        )
        .into_any_element()
}

/// Persistent bottom mini-player bar for Music & Audiobooks (.m4b / FLAC / MP3 / AAC via libmpv).
pub fn render_music_mini_bar(
    this: &CinlumApp,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> Option<AnyElement> {
    let audio = this.active_audio.as_ref()?;
    let track = audio.current_track()?;
    let thumb = track
        .thumb_url
        .as_deref()
        .and_then(|u| this.image_for_url(u, cx));
    let progress = if audio.duration_ms > 0 {
        (audio.current_time_ms as f32 / audio.duration_ms as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };

    Some(
        div()
            .w_full()
            .h(px(70.0))
            .px(px(18.0))
            .bg(p.sidebar)
            .border_t_1()
            .border_color(p.border_strong)
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .w(px(280.0))
                    .child(
                        div()
                            .w(px(46.0))
                            .h(px(46.0))
                            .rounded(px(9.0))
                            .overflow_hidden()
                            .bg(p.elevated)
                            .child(match thumb {
                                Some(img_arc) => img(ImageSource::Render(img_arc))
                                    .size_full()
                                    .object_fit(ObjectFit::Cover)
                                    .into_any_element(),
                                None => div()
                                    .size_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon_svg("icons/music.svg", 18.0, p.accent))
                                    .into_any_element(),
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(SharedString::from(track.title.clone())),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(p.text_muted)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(SharedString::from(
                                        track
                                            .grandparent_title
                                            .clone()
                                            .or_else(|| track.parent_title.clone())
                                            .unwrap_or_else(|| "Audio".into()),
                                    )),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(mini_icon_btn(
                                "audio-prev",
                                "icons/skip-back.svg",
                                p,
                                |app, _, cx| app.audio_prev(cx),
                                cx,
                            ))
                            .child(
                                div()
                                    .id("audio-toggle")
                                    .w(px(32.0))
                                    .h(px(32.0))
                                    .rounded_full()
                                    .bg(p.accent)
                                    .hover(|s| s.opacity(0.9))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .child(icon_svg(
                                        if audio.error.is_some() {
                                            "icons/refresh-cw.svg"
                                        } else if audio.is_playing {
                                            "icons/pause.svg"
                                        } else {
                                            "icons/play.svg"
                                        },
                                        14.0,
                                        p.accent_text,
                                    ))
                                    .on_click(
                                        cx.listener(|app, _, _, cx| {
                                            app.audio_toggle_play_pause(cx)
                                        }),
                                    ),
                            )
                            .child(mini_icon_btn(
                                "audio-next",
                                "icons/skip-forward.svg",
                                p,
                                |app, _, cx| app.audio_next(cx),
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .w(px(380.0))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().text_size(px(10.5)).text_color(p.text_subtle).child(
                                SharedString::from(format_duration_ms(audio.current_time_ms)),
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .h(px(4.0))
                                    .rounded_full()
                                    .bg(p.elevated)
                                    .overflow_hidden()
                                    .child(div().h_full().w(gpui::relative(progress)).bg(p.accent)),
                            )
                            .child(
                                div().text_size(px(10.5)).text_color(p.text_subtle).child(
                                    SharedString::from(format_duration_ms(audio.duration_ms)),
                                ),
                            ),
                    ),
            )
            .child(div().w(px(120.0)).flex().justify_end().child(mini_icon_btn(
                "audio-stop",
                "icons/x.svg",
                p,
                |app, _, cx| app.stop_audio(cx),
                cx,
            )))
            .into_any_element(),
    )
}

pub(crate) fn player_menu_surface(
    this: &CinlumApp,
    id: impl Into<SharedString>,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> gpui::Stateful<gpui::Div> {
    let trigger = this.active_video.as_ref().and_then(|v| v.menu_anchor.get());
    div()
        .id(id.into())
        .on_mouse_down_out(
            cx.listener(move |app, event: &gpui::MouseDownEvent, _, cx| {
                if trigger.is_some_and(|bounds| bounds.contains(&event.position)) {
                    return;
                }
                app.close_player_menus(cx);
            }),
        )
        .p(px(6.0))
        .rounded(px(10.0))
        .bg(p.sidebar)
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .flex()
        .flex_col()
        .gap(px(2.0))
}

pub(crate) fn place_player_menu(this: &CinlumApp, panel: AnyElement) -> AnyElement {
    if let Some(bounds) = this.active_video.as_ref().and_then(|v| v.menu_anchor.get()) {
        gpui::deferred(velorra::popover_above(bounds).child(panel))
            .with_priority(3)
            .into_any_element()
    } else {
        div()
            .absolute()
            .right(px(20.0))
            .bottom(px(70.0))
            .child(panel)
            .into_any_element()
    }
}

fn floating_popover(
    this: &CinlumApp,
    title: &'static str,
    rows: Vec<AnyElement>,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let panel = player_menu_surface(this, format!("popover-{title}"), p, cx)
        .w(px(340.0))
        .max_h(px(360.0))
        .child(
            div()
                .flex_none()
                .px(px(10.0))
                .py(px(9.0))
                .text_size(px(12.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(p.text_muted)
                .child(title),
        )
        .child(
            div()
                .id(SharedString::from(format!("popover-scroll-{title}")))
                .min_h(px(0.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(rows),
        )
        .into_any_element();
    place_player_menu(this, panel)
}

pub(crate) fn popover_row(
    id: String,
    title: String,
    meta: Option<String>,
    active: bool,
    p: Palette,
    on_click: impl Fn(&mut CinlumApp, &mut gpui::Window, &mut Context<CinlumApp>) + 'static,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    div()
        .id(SharedString::from(id))
        .w_full()
        .flex_none()
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(|s| s.bg(p.surface_hover))
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |app, _, window, cx| {
            cx.stop_propagation();
            on_click(app, window, cx);
        }))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.5))
                .font_weight(if active {
                    gpui::FontWeight::SEMIBOLD
                } else {
                    gpui::FontWeight::MEDIUM
                })
                .text_color(if active { p.accent } else { p.text })
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(SharedString::from(title)),
        )
        .child(
            div()
                .flex_none()
                .max_w(px(140.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .when_some(meta, |el, m| {
                    el.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(p.text_muted)
                            .child(SharedString::from(m)),
                    )
                })
                .when(active, |el| {
                    el.child(icon_svg("icons/check.svg", 14.0, p.accent))
                }),
        )
        .into_any_element()
}

// Keep identity, appearance, action and GPUI context explicit at each UI call site.
#[allow(clippy::too_many_arguments)]
fn hud_icon_button(
    this: &CinlumApp,
    id: &'static str,
    icon_path: &'static str,
    label: Option<&str>,
    active: bool,
    p: Palette,
    on_click: impl Fn(&mut CinlumApp, &mut gpui::Window, &mut Context<CinlumApp>) + 'static,
    cx: &mut Context<CinlumApp>,
) -> impl IntoElement {
    let bounds = std::rc::Rc::new(std::cell::Cell::new(None));
    let measured = bounds.clone();
    let anchor = this
        .active_video
        .as_ref()
        .map(|v| (v.menu_trigger, v.menu_anchor.clone()));
    let owner = cx.entity().entity_id();
    let fg = if active { p.accent } else { rgb(0xFFFFFF) };
    div()
        .id(id)
        .relative()
        .child(
            canvas(
                move |new_bounds, _, cx| {
                    measured.set(Some(new_bounds));
                    if let Some((Some(trigger), anchor)) = anchor
                        && trigger == id
                        && anchor.get() != Some(new_bounds)
                    {
                        anchor.set(Some(new_bounds));
                        cx.notify(owner);
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .h(px(34.0))
        .flex_none()
        .px(px(7.0))
        .rounded_full()
        .cursor_pointer()
        .hover(|s| s.opacity(0.7))
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_color(fg)
        .text_size(px(12.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(svg().path(icon_path).size(px(15.0)).text_color(fg))
        .when_some(label, |el, txt| {
            el.child(SharedString::from(txt.to_string()))
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |app, _, window, cx| {
            cx.stop_propagation();
            if let Some(v) = &mut app.active_video {
                v.menu_trigger = Some(id);
                v.menu_anchor.set(bounds.get());
            }
            on_click(app, window, cx);
        }))
}

fn mini_icon_btn(
    id: &'static str,
    icon_path: &'static str,
    p: Palette,
    on_click: impl Fn(&mut CinlumApp, &mut gpui::Window, &mut Context<CinlumApp>) + 'static,
    cx: &mut Context<CinlumApp>,
) -> impl IntoElement {
    div()
        .id(id)
        .w(px(30.0))
        .h(px(30.0))
        .rounded_full()
        .cursor_pointer()
        .hover(|s| s.bg(p.surface_hover))
        .flex()
        .items_center()
        .justify_center()
        .child(icon_svg(icon_path, 15.0, p.text_muted))
        .on_click(cx.listener(move |app, _, window, cx| on_click(app, window, cx)))
}

fn ambient_color(frame: Option<&std::sync::Arc<gpui::RenderImage>>) -> gpui::Rgba {
    let Some(bytes) = frame.and_then(|f| f.as_bytes(0)) else {
        return rgba(0x00000000);
    };
    let mut red = 0u64;
    let mut green = 0u64;
    let mut blue = 0u64;
    let mut count = 0;
    for pixel in bytes.as_chunks::<4>().0.iter().step_by(2048) {
        blue += pixel[0] as u64;
        green += pixel[1] as u64;
        red += pixel[2] as u64;
        count += 1;
    }
    if count == 0 {
        return rgba(0x00000000);
    }
    rgba(
        (((red / count) as u32) << 24)
            | (((green / count) as u32) << 16)
            | (((blue / count) as u32) << 8)
            | 0xB0,
    )
}
