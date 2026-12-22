pub mod admin;
pub mod browse;
pub mod detail;
pub mod floating_player;
pub mod home;
pub mod library;
pub mod media_menu;
pub mod mini_player;
pub mod player;
pub mod player_settings;
pub mod search_explore;
pub mod settings;
pub mod watch_together;

use cinlum_core::MediaItem;
use gpui::{
    AnyElement, Bounds, Context, ImageSource, ObjectFit, Pixels, SharedString, Size, div, img,
    point, prelude::*, px, rgb, rgba, size,
};
pub use velorra::{
    badge_pill, danger_button, danger_icon_button, icon_only_button, icon_svg, primary_icon_button,
    secondary_button, secondary_icon_button, toggle_switch,
};

use crate::app::CinlumApp;
use crate::theme::{Palette, media_subtitle_line};

fn is_activation_key(key: &str, modifiers: gpui::Modifiers) -> bool {
    !modifiers.modified() && matches!(key, "enter" | "space")
}

#[test]
fn card_and_filter_activation_accepts_only_unmodified_enter_or_space() {
    for key in ["enter", "space"] {
        assert!(is_activation_key(key, Default::default()));
        assert!(!is_activation_key(
            key,
            gpui::Modifiers {
                control: true,
                ..Default::default()
            }
        ));
    }
    for key in ["tab", "escape", "a"] {
        assert!(!is_activation_key(key, Default::default()));
    }
}

trait ActionControl: StatefulInteractiveElement + Sized {
    fn on_activate(
        self,
        ring: gpui::Rgba,
        cx: &mut Context<CinlumApp>,
        action: impl Fn(&mut CinlumApp, &mut gpui::Window, &mut Context<CinlumApp>) + 'static,
    ) -> Self {
        let action = std::rc::Rc::new(action);
        let keyboard = action.clone();
        self.tab_index(0)
            // GPUI paints drop shadows behind the entire control, including
            // transparent rows and cards. Keep keyboard focus on the edge.
            .focus(|style| {
                style.shadow(vec![
                    gpui::BoxShadow::new(px(0.), px(0.), ring.into())
                        .spread_radius(px(2.))
                        .inset(),
                ])
            })
            // Handle activation locally even on older GPUI. Suppress synthesized
            // key-up clicks so modern GPUI invokes the same action exactly once.
            .capture_key_down(
                cx.listener(move |app, event: &gpui::KeyDownEvent, window, cx| {
                    if is_activation_key(&event.keystroke.key, event.keystroke.modifiers) {
                        window.prevent_default();
                        cx.stop_propagation();
                        if !event.is_held {
                            keyboard(app, window, cx);
                        }
                    }
                }),
            )
            .capture_key_up(|event, window, cx| {
                if is_activation_key(&event.keystroke.key, event.keystroke.modifiers) {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .on_click(cx.listener(move |app, _, window, cx| action(app, window, cx)))
    }
}
impl ActionControl for gpui::Stateful<gpui::Div> {}

pub const PAGE_TOP_PADDING: f32 = 6.0;
pub const PAGE_INSET: f32 = 28.0;

/// Keep horizontal wheel input available to nested rows. GPUI otherwise
/// maps pure horizontal gestures to vertical movement on a Y-only viewport.
/// Velorra's scroll_area hides the viewport, so compose its scrollbar here.
fn axis_scroll_area(
    id: &'static str,
    scroll: &gpui::ScrollHandle,
    state: &velorra::ScrollbarState,
    content: AnyElement,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let scrollbar = velorra::vertical_scrollbar(format!("{id}-bar"), scroll, state, p, cx);
    div()
        .relative()
        .flex_1()
        .min_h(px(0.))
        .w_full()
        .overflow_hidden()
        .flex()
        .child(
            div()
                .id(id)
                .flex_1()
                .min_w(px(0.))
                .h_full()
                .overflow_y_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(scroll)
                .child(div().w_full().flex_none().child(content)),
        )
        // The detail artwork reaches the window edge. The row insets leave
        // room to drag the thumb without covering text or actions.
        .child(if id == "detail-scroll" {
            div()
                .absolute()
                .top_0()
                .right_0()
                .h_full()
                .child(scrollbar)
                .into_any_element()
        } else {
            scrollbar
        })
        .into_any_element()
}

/// Give the scroll area a bounded viewport while letting wrapped content grow vertically.
fn scroll_page(
    this: &CinlumApp,
    id: &'static str,
    content: gpui::Div,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let content = content.into_any_element();
    let area = match id {
        "person-scroll" | "detail-scroll" => {
            axis_scroll_area(id, &this.page_scroll, &this.page_scrollbar, content, p, cx)
        }
        _ => velorra::scroll_area(id, &this.page_scroll, &this.page_scrollbar, content, p, cx),
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(area)
        .into_any_element()
}

fn page_title(title: impl Into<SharedString>, p: Palette) -> gpui::Div {
    div()
        .min_w(px(0.0))
        .text_size(px(24.0))
        .line_height(px(32.0))
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(p.text)
        .truncate()
        .child(title.into())
}

const WINDOWS_TITLEBAR_HEIGHT: f32 = 32.0;

/// Bounds of cinlum-root in window coordinates. Only the Windows caption
/// occupies its own row. The other platforms draw controls over the content.
pub fn content_bounds(window: &gpui::Window) -> Bounds<Pixels> {
    layout_content(
        window.viewport_size(),
        cfg!(target_os = "windows") && !window.is_fullscreen(),
    )
}

fn layout_content(viewport: Size<Pixels>, has_caption: bool) -> Bounds<Pixels> {
    let top = if has_caption {
        px(WINDOWS_TITLEBAR_HEIGHT)
    } else {
        px(0.)
    };
    Bounds::new(
        point(px(0.), top),
        size(viewport.width, (viewport.height - top).max(px(0.))),
    )
}

#[test]
fn caption_reserves_one_row_and_fullscreen_restores_the_viewport() {
    let viewport = size(px(1080.), px(760.));
    let content = layout_content(viewport, true);
    assert_eq!(content.origin, point(px(0.), px(32.)));
    assert_eq!(content.size, size(px(1080.), px(728.)));
    let fullscreen = layout_content(viewport, false);
    assert_eq!(fullscreen.size, viewport);
    assert_eq!(fullscreen.origin, point(px(0.), px(0.)));
    let tiny = layout_content(size(px(10.), px(8.)), true);
    assert_eq!(tiny.size.height, px(0.));
}

#[cfg(target_os = "windows")]
pub fn windows_titlebar(window: &gpui::Window, p: Palette, show_sidebar: bool) -> impl IntoElement {
    use gpui::WindowControlArea::{Close, Drag, Max, Min};

    let light = p.is_light();
    let (background, foreground, hover) = if light {
        (0xffffff, 0x000000, 0xe5e5e5)
    } else {
        (0x000000, 0xffffff, 0x292929)
    };
    let maximize = if window.is_maximized() {
        "\u{e923}"
    } else {
        "\u{e922}"
    };
    // Let GPUI route clicks, double-clicks and dragging through Win32 hit tests.
    div()
        .w_full()
        .h(px(WINDOWS_TITLEBAR_HEIGHT))
        .flex_none()
        .flex()
        .bg(rgb(background))
        .text_color(rgb(foreground))
        .font_family("Segoe MDL2 Assets")
        .text_size(px(10.0))
        .child(
            div()
                .flex_1()
                .h_full()
                .window_control_area(Drag)
                .when(show_sidebar && !light, |drag| {
                    drag.child(
                        div()
                            .w(px(crate::theme::SIDEBAR_WIDTH))
                            .h_full()
                            .bg(p.sidebar)
                            .border_r_1()
                            .border_color(p.border),
                    )
                }),
        )
        .children(
            [
                ("window-minimize", Min, "\u{e921}", hover, foreground),
                ("window-maximize", Max, maximize, hover, foreground),
                ("window-close", Close, "\u{e8bb}", 0xc42b1c, 0xffffff),
            ]
            .into_iter()
            .map(|(id, area, glyph, hover_bg, hover_fg)| {
                div()
                    .id(id)
                    .w(px(46.0))
                    .h_full()
                    .window_control_area(area)
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(move |s| s.bg(rgb(hover_bg)).text_color(rgb(hover_fg)))
                    .child(glyph)
            }),
        )
}

pub fn content_drag_height(window: &gpui::Window) -> f32 {
    if cfg!(target_os = "windows")
        || (cfg!(target_os = "linux")
            && matches!(window.window_decorations(), gpui::Decorations::Server))
    {
        0.0
    } else {
        26.0
    }
}

pub fn profile_avatar(
    this: &CinlumApp,
    identity: &str,
    name: &str,
    url: Option<&str>,
    diameter: f32,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let avatar = this.avatar_for_url(&format!("plex-profile:{identity}"), url, cx);
    div()
        .size(px(diameter))
        .flex_none()
        .rounded_full()
        .overflow_hidden()
        .bg(p.elevated)
        .flex()
        .items_center()
        .justify_center()
        .text_color(p.text_muted)
        .text_size(px(diameter * 0.4))
        .child(match avatar {
            Some(image) => img(ImageSource::Render(image))
                .size_full()
                .rounded_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            None => div()
                .child(SharedString::from(
                    name.chars()
                        .next()
                        .unwrap_or('U')
                        .to_uppercase()
                        .to_string(),
                ))
                .into_any_element(),
        })
        .into_any_element()
}

fn media_card(
    this: &CinlumApp,
    elem_id: SharedString,
    cx: &mut Context<CinlumApp>,
) -> (gpui::Stateful<gpui::Div>, bool) {
    let hover_id = elem_id.to_string();
    let hovered = this.hovered_media_card.as_deref() == Some(hover_id.as_str());
    let card = div()
        .id(elem_id)
        .on_hover(cx.listener(move |app, over, _, cx| {
            if *over {
                app.hovered_media_card = Some(hover_id.clone());
            } else if app.hovered_media_card.as_ref() == Some(&hover_id) {
                app.hovered_media_card = None;
            }
            cx.notify();
        }));
    (card, hovered)
}

/// GPUI masks child paint to a rectangle. Keep both ends inside the
/// straight section of the rounded card and clear of the hover stroke.
fn card_progress(ratio: f32, radius: f32, p: Palette) -> impl IntoElement {
    div()
        .absolute()
        .bottom(px(6.))
        .left(px(radius))
        .right(px(radius))
        .h(px(4.))
        .rounded_full()
        .bg(rgba(0x000000B0))
        .child(
            div()
                .h_full()
                .rounded_full()
                .w(gpui::relative(ratio.clamp(0., 1.)))
                .bg(p.accent),
        )
}

/// Keep hover feedback on the artwork: accent outline and one white play control.
fn media_hover_overlay(
    item: &MediaItem,
    radius: f32,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let item = item.clone();
    velorra::HoverOverlay::new(
        "media-hover-fade",
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("media-hover-play")
                    .size(px(48.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon_svg("icons/play.svg", 32.0, rgb(0xFFFFFF)))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        cx.stop_propagation();
                        app.play_item(item.clone(), None, window, cx);
                    })),
            ),
    )
    .radius(radius)
    .border_color(p.accent)
    .into_any_element()
}

/// Clean borderless poster card with subtle hover border glow, crisp vector watched checkmark,
/// watched status and a compact progress bar.
pub fn poster_card(
    this: &CinlumApp,
    item: &MediaItem,
    card_id_prefix: &str,
    width: f32,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    poster_card_inner(this, item, card_id_prefix, width, p, false, cx)
}

pub fn detail_poster_card(
    this: &CinlumApp,
    item: &MediaItem,
    card_id_prefix: &str,
    width: f32,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    poster_card_inner(this, item, card_id_prefix, width, p, true, cx)
}

fn poster_card_inner(
    this: &CinlumApp,
    item: &MediaItem,
    card_id_prefix: &str,
    width: f32,
    p: Palette,
    open_details: bool,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let (height, decode_size) =
        crate::library_artwork::card_dimensions(item.media_type, width, open_details);
    let progress = if item.duration_ms > 0 && item.view_offset_ms > 0 {
        Some((item.view_offset_ms as f32 / item.duration_ms as f32).clamp(0.02, 1.0))
    } else {
        None
    };

    let thumb_source = item.thumb_url.as_deref().map(|url| {
        this.images
            .visible_image(url, decode_size, this.tokio.clone(), 10.0)
    });

    let subtitle = media_subtitle_line(item);
    let item_clone = item.clone();
    let is_folder = matches!(this.selection, crate::state::Destination::Library { .. })
        && this.library_view.folder_mode
        && item.media_type == cinlum_core::MediaType::Folder;
    let play_track = item.media_type == cinlum_core::MediaType::Track && !open_details;

    let elem_id = SharedString::from(format!("{card_id_prefix}::{}::{}", item.server_id, item.id));

    let (card, hovered) = media_card(this, elem_id, cx);
    card.on_mouse_down(gpui::MouseButton::Right, media_menu::for_item(item, cx))
        .w(px(width))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .cursor_pointer()
        .on_click(cx.listener(move |app, _, window, cx| {
            if is_folder {
                app.open_library_folder(&item_clone, cx);
            } else if play_track {
                app.play_item(item_clone.clone(), None, window, cx);
            } else {
                app.select_media(&item_clone, window, cx);
            }
        }))
        .child(
            div()
                .relative()
                .w(px(width))
                .h(px(height))
                .flex_none()
                .rounded(px(11.0))
                .overflow_hidden()
                .bg(p.surface)
                .border_1()
                .border_color(rgba(0x00000000))
                .hover(|s| s.border_color(p.accent))
                .child(
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .p_3()
                        .text_center()
                        .child(icon_svg("icons/film.svg", 22.0, p.text_subtle))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(p.text_subtle)
                                .child(SharedString::from(item.title.clone())),
                        ),
                )
                .when_some(thumb_source, |el, source| {
                    el.child(div().absolute().inset_0().size_full().child(source))
                })
                .when(
                    hovered && !is_folder && item.media_type != cinlum_core::MediaType::Playlist,
                    |el| el.child(media_hover_overlay(item, 11., p, cx)),
                )
                // Top-right crisp vector watched badge
                .when(item.is_watched, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(7.0))
                            .right(px(7.0))
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded_full()
                            .bg(p.accent)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon_svg("icons/check.svg", 12.5, p.accent_text)),
                    )
                })
                // Bottom progress bar
                .when_some(progress, |el, ratio| el.child(card_progress(ratio, 11., p))),
        )
        .child(
            // Definite widths are essential inside an intrinsic horizontal scroller:
            // percentage-only labels otherwise resolve to zero and render just an ellipsis.
            div()
                .w(px(width))
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .px(px(2.0))
                .child(
                    div()
                        .w(px(width - 4.0))
                        .flex_none()
                        .line_height(px(19.0))
                        .text_size(px(13.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .line_clamp(2)
                        .child(SharedString::from(item.title.clone())),
                )
                .when(!subtitle.is_empty(), |el| {
                    el.child(
                        div()
                            .w(px(width - 4.0))
                            .flex_none()
                            .line_height(px(17.0))
                            .text_size(px(11.5))
                            .text_color(p.text_muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(SharedString::from(subtitle)),
                    )
                }),
        )
        .into_any_element()
}

/// Cinematic 16:9 landscape card ideal for Continue Watching and episode rows.
pub fn landscape_card(
    this: &CinlumApp,
    item: &MediaItem,
    card_id_prefix: &str,
    width: f32,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let height = (width * 9.0 / 16.0).round();
    let progress = if item.duration_ms > 0 && item.view_offset_ms > 0 {
        Some((item.view_offset_ms as f32 / item.duration_ms as f32).clamp(0.03, 1.0))
    } else {
        None
    };

    let artwork = if item.media_type == cinlum_core::MediaType::Episode {
        item.thumb_url.as_deref().or(item.art_url.as_deref())
    } else {
        item.art_url.as_deref().or(item.thumb_url.as_deref())
    };
    let decode_size = ((width * 2.0).ceil() as u32).div_ceil(128) * 128;
    let art_img = artwork.map(|url| {
        this.images
            .visible_image(url, decode_size, this.tokio.clone(), 10.0)
    });

    let subtitle = media_subtitle_line(item);
    let item_clone = item.clone();
    let elem_id = SharedString::from(format!("{card_id_prefix}::{}::{}", item.server_id, item.id));

    let (card, hovered) = media_card(this, elem_id, cx);
    card.on_mouse_down(gpui::MouseButton::Right, media_menu::for_item(item, cx))
        .w(px(width))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .cursor_pointer()
        .on_click(cx.listener(move |app, _, window, cx| {
            if item_clone.media_type == cinlum_core::MediaType::Track {
                app.play_item(item_clone.clone(), None, window, cx);
            } else {
                app.select_media(&item_clone, window, cx);
            }
        }))
        .child(
            div()
                .relative()
                .w(px(width))
                .h(px(height))
                .flex_none()
                .rounded(px(12.0))
                .overflow_hidden()
                .bg(p.surface)
                .border_1()
                .border_color(rgba(0x00000000))
                .hover(|s| s.border_color(p.accent))
                .child(
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon_svg("icons/tv.svg", 24.0, p.text_subtle)),
                )
                .when_some(art_img, |el, image| {
                    el.child(div().absolute().inset_0().size_full().child(image))
                })
                .when(hovered, |el| {
                    el.child(media_hover_overlay(item, 12., p, cx))
                })
                .when_some(progress, |el, ratio| el.child(card_progress(ratio, 12., p))),
        )
        .child(
            // Definite widths are essential inside an intrinsic horizontal scroller:
            // percentage-only labels otherwise resolve to zero and render just an ellipsis.
            div()
                .w(px(width))
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .px(px(2.0))
                .child(
                    div()
                        .w(px(width - 4.0))
                        .flex_none()
                        .h(px(20.0))
                        .line_height(px(20.0))
                        .text_size(px(13.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(SharedString::from(item.title.clone())),
                )
                .when(!subtitle.is_empty(), |el| {
                    el.child(
                        div()
                            .w(px(width - 4.0))
                            .flex_none()
                            .line_height(px(17.0))
                            .text_size(px(11.5))
                            .text_color(p.text_muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(SharedString::from(subtitle)),
                    )
                }),
        )
        .into_any_element()
}

pub fn horizontal_media_row(
    this: &CinlumApp,
    row_id: &str,
    title: &str,
    items: &[MediaItem],
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let scroll = this
        .row_scrolls
        .borrow_mut()
        .entry(row_id.to_string())
        .or_default()
        .clone();
    let use_landscape = title.eq_ignore_ascii_case("Continue Watching")
        || (!items.is_empty()
            && items
                .iter()
                .all(|i| i.media_type == cinlum_core::MediaType::Episode));

    let cards: Vec<AnyElement> = items
        .iter()
        .map(|it| {
            if use_landscape {
                landscape_card(this, it, row_id, 268.0, p, cx)
            } else {
                poster_card(this, it, row_id, 154.0, p, cx)
            }
        })
        .collect();

    let stride = if use_landscape { 282.0 } else { 168.0 };
    velorra::horizontal_scroller(
        row_id,
        title.to_string(),
        Some(SharedString::from(format!("{} items", items.len()))),
        scroll,
        stride,
        14.0,
        cards,
        p,
        cx,
    )
}

pub fn retry_banner(
    message: String,
    retry: fn(&mut CinlumApp, &mut Context<CinlumApp>),
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    div()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(11.0))
        .bg(rgba(0xF59E0B1A))
        .border_1()
        .border_color(rgba(0xF59E0B4A))
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(icon_svg("icons/alert-triangle.svg", 16.0, p.warning))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(p.text)
                        .child(SharedString::from(message)),
                ),
        )
        .child(secondary_icon_button(
            "retry-offline-servers",
            Some("icons/refresh-cw.svg"),
            "Retry",
            p,
            move |app, _, cx| retry(app, cx),
            cx,
        ))
        .into_any_element()
}
