pub mod admin;
pub mod browse;
pub mod detail;
pub mod floating_player;
pub mod home;
pub mod library;
pub mod mini_player;
pub mod player;
pub mod player_settings;
pub mod search_explore;
pub mod settings;
pub mod watch_together;

use cinlum_core::MediaItem;
use gpui::{
    AnyElement, Context, ImageSource, ObjectFit, SharedString, div, img, prelude::*, px, rgb, rgba,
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
        p: Palette,
        cx: &mut Context<CinlumApp>,
        action: impl Fn(&mut CinlumApp, &mut gpui::Window, &mut Context<CinlumApp>) + 'static,
    ) -> Self {
        let action = std::rc::Rc::new(action);
        let keyboard = action.clone();
        self.tab_index(0)
            .focus(|style| {
                style.shadow(vec![
                    gpui::BoxShadow::new(px(0.), px(0.), p.text.into()).spread_radius(px(2.)),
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

/// Give the scroll area a bounded viewport while letting wrapped content grow vertically.
fn scroll_page(
    this: &CinlumApp,
    id: &'static str,
    content: gpui::Div,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(velorra::scroll_area(
            id,
            &this.page_scroll,
            &this.page_scrollbar,
            content.into_any_element(),
            p,
            cx,
        ))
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

pub fn content_drag_height(window: &gpui::Window) -> f32 {
    if cfg!(target_os = "linux") && matches!(window.window_decorations(), gpui::Decorations::Server)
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

/// Keep hover feedback on the artwork: accent outline and one white play control.
fn media_hover_overlay(item: &MediaItem, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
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
    let server_id = item.server_id.clone();
    let item_id = item.id.clone();
    let item_clone = item.clone();
    let is_folder = matches!(this.selection, crate::state::Destination::Library { .. })
        && this.library_view.folder_mode
        && item.media_type == cinlum_core::MediaType::Folder;
    let is_episode_or_track = matches!(
        item.media_type,
        cinlum_core::MediaType::Episode | cinlum_core::MediaType::Track
    );

    let elem_id = SharedString::from(format!("{card_id_prefix}::{}::{}", item.server_id, item.id));

    let hover_id = elem_id.to_string();
    let hovered = this.hovered_media_card.as_deref() == Some(hover_id.as_str());
    div()
        .id(elem_id)
        .on_hover(cx.listener(move |app, over, _, cx| {
            if *over {
                app.hovered_media_card = Some(hover_id.clone());
            } else if app.hovered_media_card.as_ref() == Some(&hover_id) {
                app.hovered_media_card = None;
            }
            cx.notify();
        }))
        .w(px(width))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .cursor_pointer()
        .on_click(cx.listener(move |app, _, window, cx| {
            if is_folder {
                app.open_library_folder(&item_clone, cx);
            } else if is_episode_or_track && !open_details {
                app.play_item(item_clone.clone(), None, window, cx);
            } else {
                app.open_detail(server_id.clone(), item_id.clone(), cx);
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
                    |el| el.child(media_hover_overlay(item, p, cx)),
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
                .when_some(progress, |el, ratio| {
                    el.child(
                        div()
                            .absolute()
                            .bottom(px(0.0))
                            .left(px(0.0))
                            .right(px(0.0))
                            .h(px(4.0))
                            .bg(rgba(0x000000B0))
                            .child(div().h_full().w(px(width * ratio)).bg(p.accent)),
                    )
                }),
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

    let hover_id = elem_id.to_string();
    let hovered = this.hovered_media_card.as_deref() == Some(hover_id.as_str());
    div()
        .id(elem_id)
        .on_hover(cx.listener(move |app, over, _, cx| {
            if *over {
                app.hovered_media_card = Some(hover_id.clone());
            } else if app.hovered_media_card.as_ref() == Some(&hover_id) {
                app.hovered_media_card = None;
            }
            cx.notify();
        }))
        .w(px(width))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .cursor_pointer()
        .on_click(cx.listener(move |app, _, window, cx| {
            app.play_item(item_clone.clone(), None, window, cx);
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
                .when(hovered, |el| el.child(media_hover_overlay(item, p, cx)))
                .when_some(progress, |el, ratio| {
                    el.child(
                        div()
                            .absolute()
                            .bottom(px(0.0))
                            .left(px(0.0))
                            .right(px(0.0))
                            .h(px(4.0))
                            .bg(rgba(0x000000B0))
                            .child(div().h_full().w(px(width * ratio)).bg(p.accent)),
                    )
                }),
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
