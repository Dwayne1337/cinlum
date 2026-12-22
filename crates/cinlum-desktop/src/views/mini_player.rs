use gpui::{
    AnyElement, Context, CursorStyle, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    SharedString, Window, canvas, div, prelude::*, px, rgb, rgba,
};

use crate::{
    app::CinlumApp,
    theme::{format_duration_ms, palette_for_window},
    views::icon_svg,
};

use velorra::{FloatingPanelBounds, FloatingPanelLayout, PressIconButton, ResizeCorner};

const MINI_LAYOUT: FloatingPanelLayout = FloatingPanelLayout {
    aspect_ratio: 16.0 / 9.0,
    margin: 16.0,
    top_inset: 56.0,
    min_width: 240.0,
};

#[derive(Clone, Copy)]
pub struct MiniPlayerGesture {
    pub pointer: Point<Pixels>,
    pub bounds: FloatingPanelBounds,
    pub corner: Option<ResizeCorner>,
    resized: bool,
}

impl MiniPlayerGesture {
    fn record_width(&mut self, width: f32) {
        self.resized = self.corner.is_some() && self.bounds.width != width;
    }
}

#[test]
fn mini_player_saves_only_a_changed_corner_width() {
    let mut gesture = MiniPlayerGesture {
        pointer: gpui::point(px(0.), px(0.)),
        bounds: FloatingPanelBounds::new(1200., 900., 400., MINI_LAYOUT),
        corner: Some(ResizeCorner::TopLeft),
        resized: false,
    };
    assert!(!gesture.resized);
    gesture.record_width(400.);
    assert!(!gesture.resized);
    gesture.record_width(480.);
    assert!(gesture.resized);
    gesture.record_width(400.);
    assert!(!gesture.resized);
    gesture.corner = None;
    gesture.record_width(480.);
    assert!(!gesture.resized);
}

pub struct MiniPlayerState {
    pub bounds: FloatingPanelBounds,
    pub gesture: Option<MiniPlayerGesture>,
    pub hovered: bool,
}

fn docked_bounds(viewport: gpui::Size<Pixels>, width: f32) -> FloatingPanelBounds {
    FloatingPanelBounds::new(
        viewport.width.into(),
        viewport.height.into(),
        width,
        MINI_LAYOUT,
    )
}

#[test]
fn mini_player_keeps_its_bottom_margin_below_the_caption() {
    let viewport = gpui::size(px(1080.), px(760.));
    for caption in [true, false] {
        let content = super::layout_content(viewport, caption);
        let panel = docked_bounds(content.size, 400.);
        let bottom = f32::from(content.origin.y) + panel.y + panel.height();
        assert_eq!(bottom, f32::from(viewport.height) - MINI_LAYOUT.margin);
    }
}

impl CinlumApp {
    pub fn video_toggle_mini_player(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mini_player.is_some() {
            self.mini_player = None;
            window.focus(&self.focus_handle, cx);
        } else {
            if self.active_video.is_none() {
                return;
            }
            self.video_return_from_pip(cx);
            let viewport = super::content_bounds(window).size;
            self.mini_player = Some(MiniPlayerState {
                bounds: docked_bounds(
                    viewport,
                    self.settings
                        .playback_defaults
                        .normalized()
                        .mini_player_width as f32,
                ),
                gesture: None,
                hovered: false,
            });
            window.focus(&self.mini_player_focus, cx);
        }
        self.close_player_menus(cx);
        if let Some(video) = &mut self.active_video {
            video.pending_surface_click = None;
            video.seek_dragging = false;
            video.volume_dragging = false;
            if let Some(player) = &video.player {
                player.set_video_fit(video.fit_mode, self.mini_player.is_some());
            }
        }
        self.video_touch_hud(cx);
        cx.notify();
    }

    pub fn mini_player_pointer_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(mini) = &mut self.mini_player else {
            return false;
        };
        let Some(gesture) = &mut mini.gesture else {
            return false;
        };
        if !event.dragging() {
            mini.gesture = None;
            return false;
        }
        let viewport = super::content_bounds(window).size;
        let dx = f32::from(event.position.x - gesture.pointer.x);
        let dy = f32::from(event.position.y - gesture.pointer.y);
        mini.bounds = if let Some(corner) = gesture.corner {
            gesture.bounds.resized(
                corner,
                dx,
                dy,
                viewport.width.into(),
                viewport.height.into(),
            )
        } else {
            gesture
                .bounds
                .moved(dx, dy, viewport.width.into(), viewport.height.into())
        };
        gesture.record_width(mini.bounds.width);
        cx.notify();
        true
    }
}

pub fn render_mini_player(
    this: &CinlumApp,
    window: &Window,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let (Some(video), Some(mini)) = (&this.active_video, &this.mini_player) else {
        return div().into_any_element();
    };
    let viewport = super::content_bounds(window).size;
    let palette = palette_for_window(&this.settings, window);
    let bounds = mini
        .bounds
        .constrained(viewport.width.into(), viewport.height.into());
    let controls_visible =
        mini.hovered || mini.gesture.is_some() || !video.is_playing || video.error.is_some();
    let owner = cx.entity().downgrade();
    let progress = if video.duration_ms > 0 {
        (video.current_time_ms as f32 / video.duration_ms as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    #[cfg(target_os = "macos")]
    let native_surface = this
        .video_surface
        .as_ref()
        .filter(|_| {
            video.has_frame()
                && video
                    .player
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
        .absolute()
        .left(px(bounds.x))
        .top(px(bounds.y))
        .w(px(bounds.width))
        .h(px(bounds.height()))
        .rounded(px(10.0))
        .overflow_hidden()
        .bg(rgb(0))
        .shadow_lg()
        // Paint NativeView behind the interactive mini-player layer so hover,
        // drag, double-click, and corner resize handles stay in front of BlockMouse.
        .when_some(native_surface, |el, native_view| {
            el.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(10.0))
                    .overflow_hidden()
                    .child(native_view),
            )
        })
        .child(
            div()
                .id("in-app-mini-player")
                .track_focus(&this.mini_player_focus)
                .absolute()
                .inset_0()
                .rounded(px(10.0))
                .overflow_hidden()
                .occlude()
                .cursor(if mini.gesture.is_some() {
                    CursorStyle::ClosedHand
                } else {
                    CursorStyle::OpenHand
                })
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .on_hover(cx.listener(|app, hovered, _, cx| {
                    if let Some(mini) = &mut app.mini_player {
                        mini.hovered = *hovered;
                    }
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |app, event: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        window.focus(&app.mini_player_focus, cx);
                        if event.click_count >= 2 {
                            app.video_toggle_mini_player(window, cx);
                            return;
                        }
                        if let Some(mini) = &mut app.mini_player {
                            mini.gesture = Some(MiniPlayerGesture {
                                pointer: event.position,
                                bounds,
                                corner: None,
                                resized: false,
                            });
                        }
                        cx.notify();
                    }),
                )
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            let owner_move = owner.clone();
                            window.on_mouse_event(
                                move |event: &MouseMoveEvent, phase, window, cx| {
                                    if phase.capture()
                                        && owner_move
                                            .update(cx, |app, cx| {
                                                app.mini_player_pointer_move(event, window, cx)
                                            })
                                            .unwrap_or(false)
                                    {
                                        cx.stop_propagation();
                                    }
                                },
                            );
                            let owner_up = owner.clone();
                            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                                if phase.capture() && event.button == MouseButton::Left {
                                    let dragging = owner_up
                                        .update(cx, |app, cx| {
                                            let gesture =
                                                app.mini_player.as_mut().and_then(|mini| {
                                                    mini.gesture
                                                        .take()
                                                        .map(|gesture| (gesture, mini.bounds.width))
                                                });
                                            let dragging = gesture.is_some();
                                            if let Some((gesture, width)) = gesture
                                                && gesture.resized
                                            {
                                                app.settings.playback_defaults.mini_player_width =
                                                    width as f64;
                                                app.persist_settings(cx);
                                            }
                                            if dragging {
                                                cx.notify();
                                            }
                                            dragging
                                        })
                                        .unwrap_or(false);
                                    if dragging {
                                        cx.stop_propagation();
                                    }
                                }
                            });
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .when(!has_native_surface, |el| {
                    el.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .overflow_hidden()
                            .when_some(video.current_frame.clone(), |el, frame| {
                                el.child(
                                    super::player::video_image(
                                        frame,
                                        crate::state::VideoFit::Fit,
                                        1.0,
                                        video.video_aspect,
                                        bounds.width,
                                        bounds.height(),
                                    )
                                    .rounded(px(10.0)),
                                )
                            }),
                    )
                })
                .when(video.error.is_some() || !video.has_frame(), |el| {
                    el.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.0))
                            .text_color(rgb(0xFFFFFF))
                            .child(if video.error.is_some() {
                                "Playback unavailable"
                            } else {
                                "Loading…"
                            }),
                    )
                })
                .when(controls_visible, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px(48.0))
                            .bg(gpui::linear_gradient(
                                180.0,
                                gpui::linear_color_stop(rgba(0x000000C0), 0.0),
                                gpui::linear_color_stop(rgba(0x00000000), 1.0),
                            ))
                            .px(px(6.0))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .px(px(5.0))
                                    .text_size(px(11.5))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(0xFFFFFF))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(SharedString::from(video.item.title.clone())),
                            )
                            .child(mini_button(
                                "mini-player-restore",
                                "icons/maximize.svg",
                                16.0,
                                |app, window, cx| app.video_toggle_mini_player(window, cx),
                                cx,
                            ))
                            .child(mini_button(
                                "mini-player-close",
                                "icons/x.svg",
                                17.0,
                                |app, window, cx| app.close_video_player(window, cx),
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px((bounds.width - 48.0) / 2.0))
                            .top(px((bounds.height() - 48.0) / 2.0))
                            .size(px(48.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(mini_button(
                                "mini-player-play-pause",
                                if video.is_playing {
                                    "icons/pause.svg"
                                } else {
                                    "icons/play.svg"
                                },
                                28.0,
                                |app, _, cx| app.video_toggle_play_pause(cx),
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(36.0))
                            .px(px(10.0))
                            .bg(gpui::linear_gradient(
                                0.0,
                                gpui::linear_color_stop(rgba(0x000000B0), 0.0),
                                gpui::linear_color_stop(rgba(0x00000000), 1.0),
                            ))
                            .flex()
                            .items_center()
                            .text_size(px(10.5))
                            .text_color(rgb(0xFFFFFF))
                            .child(SharedString::from(format!(
                                "{} / {}",
                                format_duration_ms(video.current_time_ms),
                                format_duration_ms(video.duration_ms)
                            ))),
                    )
                })
                .when_some(video.visible_skip(), |el, skip| {
                    let label = skip.auto_skip_countdown.map_or_else(
                        || skip.label.clone(),
                        |seconds| format!("{} ({seconds}s)", skip.label),
                    );
                    el.child(
                        div()
                            .absolute()
                            .right(px(30.0))
                            .bottom(px(skip.mini_inset()))
                            .flex()
                            .items_center()
                            .gap_1()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .when(skip.auto_skip_countdown.is_some(), |el| {
                                el.child(
                                    div()
                                        .id("mini-player-cancel-auto-skip")
                                        .px(px(8.0))
                                        .py(px(5.0))
                                        .rounded(px(6.0))
                                        .bg(rgba(0x000000C0))
                                        .cursor_pointer()
                                        .text_size(px(11.0))
                                        .text_color(rgb(0xFFFFFF))
                                        .child("Cancel")
                                        .on_click(cx.listener(|app, _, _, cx| {
                                            cx.stop_propagation();
                                            app.video_cancel_auto_skip(false, cx);
                                        })),
                                )
                            })
                            .child(
                                div()
                                    .id("mini-player-skip")
                                    .px(px(8.0))
                                    .py(px(5.0))
                                    .rounded(px(6.0))
                                    .bg(rgba(0x000000A0))
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .text_color(rgb(0xFFFFFF))
                                    .child(SharedString::from(label))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        cx.stop_propagation();
                                        app.video_skip_active_marker(cx);
                                    })),
                            ),
                    )
                })
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(2.0))
                        .bg(rgba(0xFFFFFF24))
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(progress))
                                .bg(palette.accent),
                        ),
                )
                .children(
                    [
                        ResizeCorner::TopLeft,
                        ResizeCorner::TopRight,
                        ResizeCorner::BottomLeft,
                        ResizeCorner::BottomRight,
                    ]
                    .into_iter()
                    .map(|corner| {
                        div()
                            .id(SharedString::from(format!("mini-player-resize-{corner:?}")))
                            .absolute()
                            .when(corner.left(), |el| el.left_0())
                            .when(!corner.left(), |el| el.right_0())
                            .when(corner.top(), |el| el.top_0())
                            .when(!corner.top(), |el| el.bottom_0())
                            .size(px(if corner.top() { 18.0 } else { 26.0 }))
                            .cursor(if corner.left() == corner.top() {
                                CursorStyle::ResizeUpLeftDownRight
                            } else {
                                CursorStyle::ResizeUpRightDownLeft
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(controls_visible && corner.left() == corner.top(), |el| {
                                el.child(icon_svg(
                                    "icons/resize-diagonal.svg",
                                    15.0,
                                    rgba(0xFFFFFFB0),
                                ))
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(
                                    move |app, event: &gpui::MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        window.focus(&app.mini_player_focus, cx);
                                        if let Some(mini) = &mut app.mini_player {
                                            mini.gesture = Some(MiniPlayerGesture {
                                                pointer: event.position,
                                                bounds,
                                                corner: Some(corner),
                                                resized: false,
                                            });
                                        }
                                        cx.notify();
                                    },
                                ),
                            )
                    }),
                ),
        )
        .into_any_element()
}

fn mini_button(
    id: &'static str,
    icon: &'static str,
    size: f32,
    f: impl Fn(&mut CinlumApp, &mut Window, &mut Context<CinlumApp>) + 'static,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    PressIconButton::new(id, icon)
        .icon_size(size)
        .on_press(cx.listener(move |app: &mut CinlumApp, _, window, cx| {
            window.focus(&app.mini_player_focus, cx);
            f(app, window, cx);
        }))
        .into_any_element()
}
