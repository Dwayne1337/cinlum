use cinlum_core::{MediaItem, MediaType, ServerType};
use gpui::{
    AnyElement, Context, ImageSource, ObjectFit, SharedString, div, img, linear_color_stop,
    linear_gradient, prelude::*, px, rgb, rgba,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::app::CinlumApp;
use crate::theme::{Palette, format_runtime_short, media_subtitle_line};
use crate::views::{
    ActionControl, badge_pill, horizontal_media_row, icon_svg, primary_icon_button,
    secondary_icon_button,
};

fn banner_height(width: f32, viewport_height: f32) -> f32 {
    (width * 9.0 / 16.0)
        .min(viewport_height * 0.64)
        .clamp(320.0, 560.0)
}

#[test]
fn backdrop_is_bounded_even_in_a_wide_or_short_window() {
    assert_eq!(banner_height(1740.0, 1100.0), 560.0);
    assert_eq!(banner_height(1200.0, 700.0), 448.0);
    assert_eq!(banner_height(800.0, 1000.0), 450.0);
    assert_eq!(banner_height(520.0, 500.0), 320.0);
}

fn favorite_label(provider: ServerType, favorite: bool) -> Option<&'static str> {
    (provider != ServerType::Plex).then_some(if favorite { "Favorited" } else { "Favorite" })
}

#[test]
fn detail_only_offers_favorites_on_supported_servers() {
    for kind in [ServerType::Jellyfin, ServerType::Emby] {
        assert_eq!(favorite_label(kind, false), Some("Favorite"));
        assert_eq!(favorite_label(kind, true), Some("Favorited"));
    }
    assert_eq!(favorite_label(ServerType::Plex, false), None);
    assert_eq!(favorite_label(ServerType::Plex, true), None);
}

pub fn render_detail(
    this: &CinlumApp,
    p: Palette,
    window: &gpui::Window,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    render_detail_view(this, &this.detail_view, p, window, cx)
}

fn render_detail_view(
    this: &CinlumApp,
    dv: &crate::state::DetailViewState,
    p: Palette,
    window: &gpui::Window,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let top = super::content_drag_height(window) + super::PAGE_TOP_PADDING;
    if dv.is_loading && dv.detail.is_none() {
        return div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(p.text_muted)
            .child("Loading details...")
            .into_any_element();
    }

    let Some(detail) = &dv.detail else {
        return div()
            .size_full()
            .p(px(28.0))
            .pt(px(top))
            .flex()
            .flex_col()
            .gap_3()
            .child(secondary_icon_button(
                "detail-back-err",
                Some("icons/chevron-left.svg"),
                "Back",
                p,
                |app, _, cx| app.navigate_back(cx),
                cx,
            ))
            .child(
                div().text_color(p.danger).child(SharedString::from(
                    dv.error
                        .clone()
                        .unwrap_or_else(|| "Item details unavailable.".into()),
                )),
            )
            .child(secondary_icon_button(
                "detail-retry-overview",
                Some("icons/refresh-cw.svg"),
                "Retry",
                p,
                |app, _, cx| app.retry_detail_overview(cx),
                cx,
            ))
            .into_any_element();
    };

    let item = &detail.item;
    let badges = dv
        .selected_playback
        .as_ref()
        .and_then(|c| {
            dv.copy_badges
                .get(&(c.copy.server_id.clone(), c.copy.item_id.clone()))
        })
        .unwrap_or(&item.badges);
    let resolution = dv
        .selected_playback
        .as_ref()
        .and_then(|c| c.resolution.clone())
        .or_else(|| badges.resolution.clone());
    let backdrop = item
        .art_url
        .as_deref()
        .or(item.thumb_url.as_deref())
        .and_then(|u| this.image_for_url(u, cx));
    let poster = item
        .thumb_url
        .as_deref()
        .and_then(|u| this.image_for_url(u, cx));

    let local = !item.server_id.is_empty();
    let target = dv.playback_target(item);
    let item_for_watched = item.clone();
    let (watched_label, next_watched) = dv.watched_action(item.is_watched);
    let download_target = target.clone().filter(|(item, _)| dv.can_download(item));
    let target = target.filter(|(item, _)| hero_can_play(item.media_type));
    let runtime = format_runtime_short(item.duration_ms);
    let parents = episode_parents(item);
    let sub = if parents.is_empty() {
        media_subtitle_line(item)
    } else {
        item.year.map(|year| year.to_string()).unwrap_or_default()
    };
    // Measure wrapped text at its final width before the hero computes its height.
    // A percentage width with a max-width can otherwise reserve fewer lines than it paints.
    let viewport = super::content_bounds(window).size;
    let width = (f32::from(viewport.width) - crate::theme::SIDEBAR_WIDTH).max(0.0);
    let poster_width = (width * 0.19).clamp(128.0, 184.0);
    let info_width = (width - 56.0 - poster_width - 26.0).clamp(0.0, 920.0);
    // Reserve the same space before and after the image decodes. Expanding
    // the synopsis grows the page below the fade without moving the poster.
    let art_height = if item.art_url.is_some() {
        banner_height(width, viewport.height.into())
    } else {
        200.0
    };

    let mut actions = div()
        .w_full()
        .flex_none()
        .pt(px(8.0))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2();
    if local {
        actions = actions
            .when_some(target, |actions, (play_target, selected_version)| {
                actions.child(primary_icon_button(
                    "detail-play",
                    Some("icons/play.svg"),
                    if play_target.view_offset_ms > 5000 {
                        "Resume"
                    } else {
                        "Play"
                    },
                    p,
                    move |app, window, cx| {
                        app.play_item(play_target.clone(), selected_version.clone(), window, cx)
                    },
                    cx,
                ))
            })
            .child(if dv.waiting_for_watch_choice() {
                div()
                    .text_color(p.text_muted)
                    .child("Checking watched status…")
                    .into_any_element()
            } else {
                secondary_icon_button(
                    "detail-watched",
                    Some("icons/check.svg"),
                    watched_label,
                    p,
                    move |app, _, cx| app.set_watched(item_for_watched.clone(), next_watched, cx),
                    cx,
                )
                .into_any_element()
            })
            .when_some(
                favorite_label(item.server_type, item.is_favorite),
                |actions, label| {
                    let item = item.clone();
                    actions.child(secondary_icon_button(
                        "detail-fav",
                        Some("icons/heart.svg"),
                        label,
                        p,
                        move |app, _, cx| app.toggle_favorite(item.clone(), cx),
                        cx,
                    ))
                },
            )
            .when_some(
                download_target,
                |actions, (item_for_dl, download_version)| {
                    actions.child(secondary_icon_button(
                        "detail-download",
                        Some("icons/download.svg"),
                        "Download",
                        p,
                        move |app, _, cx| {
                            app.enqueue_download_version(
                                item_for_dl.clone(),
                                download_version.clone(),
                                cx,
                            )
                        },
                        cx,
                    ))
                },
            )
            .child(render_version_picker(this, dv, p, cx));
    }
    if let Some(key) = &dv.catalog_key {
        actions = actions.child(super::browse::catalog_actions(this, key, !local, p, cx));
    }

    let mut page = div().w_full().flex().flex_col().gap(px(24.0)).pb(px(40.0));

    // Keep faces in the upper part of wide crops and fade behind the text.
    let artwork = div()
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h(px(art_height))
        .overflow_hidden()
        .bg(p.elevated)
        .when_some(backdrop, |art, image| {
            let size = image.size(0);
            let scaled = width * size.height.0 as f32 / size.width.0.max(1) as f32;
            let crop = (scaled - art_height).max(0.0);
            art.child(
                img(ImageSource::Render(image))
                    .absolute()
                    .top(px(-crop * 0.25))
                    .w_full()
                    .h(px(art_height + crop))
                    .object_fit(ObjectFit::Cover),
            )
        })
        .child(div().absolute().inset_0().bg(linear_gradient(
            90.0,
            linear_color_stop(rgba(0x000000A8), 0.0),
            linear_color_stop(rgba(0x0000000A), 0.85),
        )))
        .child(div().absolute().inset_0().bg(linear_gradient(
            0.0,
            linear_color_stop(rgba(0x000000FF), 0.0),
            linear_color_stop(rgba(0x00000000), 0.68),
        )));

    page = page.child(
        div()
            .relative()
            .flex_none()
            .w_full()
            .overflow_hidden()
            .bg(rgb(0x000000))
            .child(artwork)
            .child(
                div()
                    .relative()
                    .w_full()
                    .px(px(28.0))
                    .pt(px(top))
                    .pb(px(20.0))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(art_height * 0.5 - top))
                            .flex_none()
                            .flex()
                            .items_start()
                            .child(
                                div()
                                    .id("detail-back")
                                    .h(px(34.0))
                                    .px(px(12.0))
                                    .rounded_full()
                                    .bg(rgba(0xFFFFFF18))
                                    .hover(|s| s.bg(rgba(0xFFFFFF2A)))
                                    .border_1()
                                    .border_color(rgba(0xFFFFFF1C))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_size(px(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(0xFFFFFF))
                                    .cursor_pointer()
                                    .child(icon_svg("icons/chevron-left.svg", 15.0, rgb(0xFFFFFF)))
                                    .child("Back")
                                    .on_click(cx.listener(|app, _, _, cx| app.navigate_back(cx))),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex_none()
                            .flex()
                            .gap(px(26.0))
                            .items_start()
                            .child(
                                div()
                                    .w(px(poster_width))
                                    .h(px(poster_width * 1.5))
                                    .flex_none()
                                    .rounded(px(13.0))
                                    .overflow_hidden()
                                    .bg(p.elevated)
                                    .border_1()
                                    .border_color(rgba(0xFFFFFF26))
                                    .child(match poster {
                                        Some(img_arc) => img(ImageSource::Render(img_arc))
                                            .size_full()
                                            .rounded(px(12.0))
                                            .object_fit(ObjectFit::Cover)
                                            .into_any_element(),
                                        None => div().size_full().into_any_element(),
                                    }),
                            )
                            .child(
                                div()
                                    .w(px(info_width))
                                    .flex_none()
                                    .min_w(px(0.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.0))
                                    .when(!parents.is_empty(), |el| {
                                        el.child(render_episode_parents(item, parents, cx))
                                    })
                                    .child(
                                        div()
                                            .w_full()
                                            .flex_none()
                                            .text_size(px(32.0))
                                            .font_weight(gpui::FontWeight::EXTRA_BOLD)
                                            .text_color(rgb(0xFFFFFF))
                                            .child(SharedString::from(item.title.clone())),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .flex_none()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_2()
                                            .when(!sub.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .text_size(px(13.0))
                                                        .text_color(rgb(0xD2D8E4))
                                                        .child(SharedString::from(sub)),
                                                )
                                            })
                                            .when(!runtime.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .text_size(px(13.0))
                                                        .text_color(rgb(0xB4BCCB))
                                                        .child(SharedString::from(format!(
                                                            "• {runtime}"
                                                        ))),
                                                )
                                            })
                                            .when_some(item.content_rating.clone(), |el, cr| {
                                                el.child(badge_pill(
                                                    cr,
                                                    rgba(0xFFFFFF20),
                                                    rgb(0xFFFFFF),
                                                ))
                                            })
                                            .when_some(item.rating, |el, r| {
                                                el.child(badge_pill(
                                                    format!("★ {r:.1}"),
                                                    rgba(0xE5A00D30),
                                                    rgb(0xFFFFFF),
                                                ))
                                            })
                                            .when_some(resolution, |el, res| {
                                                el.child(badge_pill(
                                                    res.to_uppercase(),
                                                    rgba(0xFFFFFF20),
                                                    rgb(0xFFFFFF),
                                                ))
                                            })
                                            .when(badges.is_dolby_vision, |el| {
                                                el.child(badge_pill(
                                                    "DOLBY VISION",
                                                    rgba(0x6366F1D0),
                                                    rgb(0xFFFFFF),
                                                ))
                                            })
                                            .when(badges.is_hdr && !badges.is_dolby_vision, |el| {
                                                el.child(badge_pill(
                                                    "HDR10",
                                                    rgba(0xE5A00DD0),
                                                    rgb(0x111318),
                                                ))
                                            })
                                            .when_some(badges.audio_codec.clone(), |el, ac| {
                                                el.child(badge_pill(
                                                    ac.to_uppercase(),
                                                    rgba(0xFFFFFF20),
                                                    rgb(0xFFFFFF),
                                                ))
                                            }),
                                    )
                                    .when(!item.genres.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .w_full()
                                                .flex_none()
                                                .text_size(px(12.0))
                                                .text_color(rgb(0x9BA3B4))
                                                .child(SharedString::from(item.genres.join(" • "))),
                                        )
                                    })
                                    .when_some(item.summary.as_deref(), |el, sum| {
                                        el.child(render_synopsis(
                                            sum,
                                            info_width.min(740.0),
                                            dv.synopsis_expanded,
                                            dv.catalog_key.clone().filter(|_| !local),
                                            cx,
                                        ))
                                    })
                                    .child(actions),
                            ),
                    ),
            ),
    );

    if let Some(error) = &dv.error {
        page = page.child(
            div()
                .flex_none()
                .px(px(28.0))
                .text_size(px(12.0))
                .text_color(p.warning)
                .child(SharedString::from(format!(
                    "Couldn't refresh details: {error}"
                )))
                .when(local, |el| {
                    el.child(super::secondary_button(
                        "retry-full-details",
                        "Retry details",
                        p,
                        |app, _, cx| app.retry_full_detail(cx),
                        cx,
                    ))
                })
                .when_some(dv.catalog_key.clone().filter(|_| !local), |el, key| {
                    el.child(super::secondary_button(
                        "retry-catalog-details",
                        "Retry lookup",
                        p,
                        move |app, _, cx| app.refresh_catalog(key.clone(), cx),
                        cx,
                    ))
                }),
        );
    }

    // Seasons & Episodes or Album Tracks
    if !detail.children.is_empty() {
        let mut body = div()
            .flex_none()
            .px(px(28.0))
            .flex()
            .flex_col()
            .gap(px(16.0));
        if item.media_type == MediaType::Show {
            let season_pills: Vec<AnyElement> = detail
                .children
                .iter()
                .map(|season| {
                    let sid = season.server_id.clone();
                    let season_id = season.id.clone();
                    let active = dv.selected_season_id.as_deref() == Some(season.id.as_str());
                    div()
                        .id(SharedString::from(format!("season-{}", season.id)))
                        .px(px(14.0))
                        .py(px(7.0))
                        .rounded_full()
                        .cursor_pointer()
                        .bg(if active { p.accent } else { p.surface })
                        .border_1()
                        .border_color(if active { p.accent } else { p.border_strong })
                        .text_size(px(12.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(if active { p.accent_text } else { p.text })
                        .child(SharedString::from(season.title.clone()))
                        .on_activate(
                            crate::theme::focus_ring(p, active),
                            cx,
                            move |app, _, cx| {
                                app.select_season(sid.clone(), season_id.clone(), cx);
                            },
                        )
                        .into_any_element()
                })
                .collect();

            body = body.child(div().flex().flex_wrap().gap_2().children(season_pills));

            if let (Some(error), Some(season)) = (&dv.season_refresh.error, &dv.selected_season_id)
            {
                let sid = dv.server_id.clone();
                let season = season.clone();
                body = body.child(
                    div()
                        .text_color(p.warning)
                        .child(format!("Could not load episodes: {error}"))
                        .child(super::secondary_button(
                            "retry-episodes",
                            "Retry episodes",
                            p,
                            move |app, _, cx| app.select_season(sid.clone(), season.clone(), cx),
                            cx,
                        )),
                );
            } else if dv.season_refresh.loading() {
                body = body.child(div().text_color(p.text_muted).child("Loading episodes…"));
            } else if dv.episodes.is_empty() {
                body = body.child(
                    div()
                        .text_color(p.text_muted)
                        .child("No episodes in this season."),
                );
            }
            let ep_rows: Vec<AnyElement> = dv
                .episodes
                .iter()
                .enumerate()
                .map(|(index, child)| render_episode_row(this, index, child, p, cx))
                .collect();
            body = body.child(div().flex().flex_col().gap(px(10.0)).children(ep_rows));
        } else {
            let child_rows: Vec<AnyElement> = detail
                .children
                .iter()
                .enumerate()
                .map(|(index, child)| render_episode_row(this, index, child, p, cx))
                .collect();
            body = body.child(div().flex().flex_col().gap(px(8.0)).children(child_rows));
        }
        page = page.child(body);
    }

    // Cast portraits use the same asynchronous image cache as library artwork.
    if !detail.cast.is_empty() {
        let people: Vec<AnyElement> = detail
            .cast
            .iter()
            .take(40)
            .enumerate()
            .map(|(index, person)| {
                super::browse::person_card(
                    this,
                    person,
                    local.then(|| item.server_id.clone()),
                    format!("detail-cast-{index}"),
                    p,
                    cx,
                )
            })
            .collect();
        page = page.child(
            div()
                .flex_none()
                .px(px(28.0))
                .flex()
                .flex_col()
                .gap(px(18.0))
                .child(
                    div()
                        .text_size(px(18.0))
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(p.text)
                        .child("Cast"),
                )
                .child(
                    div()
                        .id("cast-scroll")
                        .w_full()
                        .overflow_x_scroll()
                        .pb(px(10.0))
                        .child(div().flex().gap(px(20.0)).children(people)),
                ),
        );
    }

    // Related items
    if let Some(view) = dv
        .catalog_key
        .as_ref()
        .and_then(|key| this.catalog_views.get(key))
        .filter(|_| !local)
    {
        if !view.detail.recommendations.is_empty() {
            page = page.child(
                div()
                    .flex_none()
                    .px(px(28.0))
                    .child(super::browse::catalog_grid(
                        this,
                        "detail-catalog-related",
                        "More Like This",
                        &view.detail.recommendations,
                        p,
                        cx,
                    )),
            );
        }
        if view.loading {
            page = page.child(
                div()
                    .flex_none()
                    .px(px(28.0))
                    .text_size(px(12.0))
                    .text_color(p.text_muted)
                    .child("Loading library availability…"),
            );
        } else if view.lookup_complete && view.detail.local_items.is_empty() {
            page = page.child(
                div()
                    .flex_none()
                    .px(px(28.0))
                    .text_size(px(12.0))
                    .text_color(p.text_muted)
                    .child("This title is not in your connected libraries."),
            );
        }
    }
    if !detail.related.is_empty() {
        page = page.child(div().flex_none().px(px(28.0)).child(horizontal_media_row(
            this,
            &related_row_id(&item.server_id, &item.id),
            "More Like This",
            &detail.related,
            p,
            cx,
        )));
    }

    super::scroll_page(this, "detail-scroll", page, p, cx)
}

pub(crate) const RELATED_ROW_PREFIX: &str = "detail-related-";

fn synopsis_preview(text: &str) -> Option<&str> {
    let mut sentences = text
        .split_sentence_bound_indices()
        .filter(|(_, s)| !s.trim().is_empty());
    let (start, _) = sentences.nth(2)?;
    Some(text[..start].trim())
}

fn render_synopsis(
    text: &str,
    width: f32,
    expanded: bool,
    catalog: Option<String>,
    cx: &mut Context<CinlumApp>,
) -> impl IntoElement {
    let preview = synopsis_preview(text);
    let visible = if expanded {
        text
    } else {
        preview.unwrap_or(text)
    };
    // Let the action row use extra space without stretching the reading column.
    div()
        .w(px(width))
        .flex_none()
        .flex()
        .flex_col()
        .items_start()
        .text_size(px(13.5))
        .line_height(px(22.0))
        .text_color(rgb(0xD7DCE6))
        .child(div().w_full().child(SharedString::from(visible.to_owned())))
        .when(preview.is_some(), |el| {
            el.child(
                div()
                    .id("detail-toggle-synopsis")
                    .py(px(4.0))
                    .text_color(rgb(0xF5BB39))
                    .cursor_pointer()
                    .hover(|style| style.underline())
                    .child(if expanded { "Read less" } else { "Read more" })
                    .on_activate(rgb(0xFFFFFF), cx, move |app, _, cx| {
                        if let Some(key) = &catalog {
                            if let Some(view) = app.catalog_views.get_mut(key) {
                                view.synopsis_expanded = !expanded;
                            }
                        } else {
                            app.detail_view.synopsis_expanded = !expanded;
                        }
                        cx.notify();
                    }),
            )
        })
}

struct EpisodeParent<'a> {
    control: &'static str,
    label: String,
    id: Option<&'a str>,
}

fn episode_parents(item: &MediaItem) -> Vec<EpisodeParent<'_>> {
    if item.media_type != MediaType::Episode {
        return vec![];
    }
    let target = |id: &str| !id.trim().is_empty() && id != item.id && !item.server_id.is_empty();
    let series_id = item.grandparent_id.as_deref().filter(|id| target(id));
    let season_id = item.parent_id.as_deref().filter(|id| target(id));
    let mut parents = Vec::new();
    if let Some(label) = item
        .grandparent_title
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or(series_id.map(|_| "Series"))
    {
        parents.push(EpisodeParent {
            control: "detail-series",
            label: label.to_owned(),
            id: series_id,
        });
    }
    let season = item
        .parent_index_number
        .map(|n| format!("S{n}"))
        .or_else(|| item.parent_title.clone().filter(|s| !s.trim().is_empty()))
        .or_else(|| season_id.map(|_| "Season".to_owned()));
    let episode = item.index_number.map(|n| format!("E{n}"));
    let label = [season, episode]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" – ");
    if !label.is_empty() {
        parents.push(EpisodeParent {
            control: "detail-season",
            label,
            id: season_id,
        });
    }
    parents
}

fn render_episode_parents(
    item: &MediaItem,
    parents: Vec<EpisodeParent<'_>>,
    cx: &mut Context<CinlumApp>,
) -> impl IntoElement {
    let mut row = div()
        .w_full()
        .flex()
        .flex_wrap()
        .gap_3()
        .text_size(px(15.0))
        .text_color(rgb(0xFFFFFF));
    for parent in parents {
        let label = div().child(SharedString::from(parent.label));
        if let Some(id) = parent.id {
            let server = item.server_id.clone();
            let id = id.to_owned();
            row = row.child(
                label
                    .id(parent.control)
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(icon_svg("icons/chevron-right.svg", 13.0, rgb(0xFFFFFF)))
                    .cursor_pointer()
                    .hover(|style| style.underline())
                    .on_activate(rgb(0xFFFFFF), cx, move |app, _, cx| {
                        app.open_detail(server.clone(), id.clone(), cx)
                    }),
            );
        } else {
            row = row.child(label);
        }
    }
    row
}

#[test]
fn episode_links_use_distinct_parents_and_never_reopen_the_episode() {
    let mut episode: MediaItem = serde_json::from_value(serde_json::json!({
        "id":"ep","server_id":"s","server_name":"s","server_type":"Plex","media_type":"Episode",
        "title":"Neue Jünger","duration_ms":1000,"view_offset_ms":0,"is_watched":false,"is_favorite":false,
        "genres":[],"badges":{"is_hdr":false,"is_dolby_vision":false,"is_atmos":false},
        "external_ids":{},"alternate_copies":[],
        "grandparent_title":"Dexter","grandparent_id":"show","parent_id":"season",
        "parent_index_number":6,"index_number":10
    }))
    .unwrap();
    let parents = episode_parents(&episode);
    assert_eq!(parents.len(), 2);
    assert_eq!(parents[0].label, "Dexter");
    assert_eq!(parents[0].id, Some("show"));
    assert_eq!(parents[1].label, "S6 – E10");
    assert_eq!(parents[1].id, Some("season"));
    episode.parent_id = Some(episode.id.clone());
    episode.grandparent_id = None;
    assert!(episode_parents(&episode).iter().all(|p| p.id.is_none()));
}

#[test]
fn synopsis_keeps_the_first_two_complete_sentences() {
    assert_eq!(synopsis_preview("Er kommt. Sie geht!   "), None);
    assert_eq!(
        synopsis_preview("Er kommt. Sie geht! Was nun?"),
        Some("Er kommt. Sie geht!")
    );
    assert_eq!(synopsis_preview("One? Two.\nThree."), Some("One? Two."));
}

pub(crate) fn related_row_id(server: &str, item: &str) -> String {
    format!("{RELATED_ROW_PREFIX}{server:?}-{item:?}")
}

#[test]
fn related_scroll_is_stable_and_scoped_to_the_current_title_and_server() {
    assert_eq!(related_row_id("a", "1"), related_row_id("a", "1"));
    assert_ne!(related_row_id("a", "1"), related_row_id("a", "2"));
    assert_ne!(related_row_id("a", "1"), related_row_id("b", "1"));
}

fn render_version_picker(
    this: &CinlumApp,
    dv: &crate::state::DetailViewState,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let Some(selected) = &dv.selected_playback else {
        return div().into_any_element();
    };
    let expanded = dv.version_menu_open;
    let trigger_bounds = std::rc::Rc::new(std::cell::Cell::new(None));
    let measured = trigger_bounds.clone();
    div()
        .relative()
        .flex_none()
        .child(
            div()
                .id("detail-version-picker")
                .track_focus(&this.version_picker_focus)
                .relative()
                .h(px(36.0))
                .px(px(12.0))
                .rounded(px(8.0))
                .bg(p.surface)
                .hover(|s| s.bg(p.surface_hover))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(12.0))
                .text_color(p.text)
                .child(
                    gpui::canvas(
                        move |bounds, _, _| measured.set(Some(bounds)),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(icon_svg("icons/layers.svg", 14.0, p.text_muted))
                .child(SharedString::from(selected.label()))
                .child(icon_svg("icons/chevron-down.svg", 13.0, p.text_muted))
                .on_activate(p.text, cx, |app, window, cx| {
                    app.detail_view.version_menu_open = !app.detail_view.version_menu_open;
                    if app.detail_view.version_menu_open
                        && !app.detail_view.playback_choices.is_empty()
                    {
                        window.focus(&app.first_version_focus, cx);
                    } else {
                        window.focus(&app.version_picker_focus, cx);
                    }
                    cx.notify();
                }),
        )
        .when(expanded, |el| {
            el.child(
                gpui::deferred(
                    velorra::dropdown_anchor().child(
                        div()
                            .id("detail-version-options")
                            .w(px(300.0))
                            .max_h(px(320.0))
                            .overflow_y_scroll()
                            .p(px(6.0))
                            .rounded(px(10.0))
                            .bg(p.sidebar)
                            .shadow_lg()
                            .occlude()
                            .on_mouse_down_out(cx.listener(
                                move |app, event: &gpui::MouseDownEvent, _, cx| {
                                    if trigger_bounds
                                        .get()
                                        .is_some_and(|bounds| bounds.contains(&event.position))
                                    {
                                        return;
                                    }
                                    app.detail_view.version_menu_open = false;
                                    cx.notify();
                                },
                            ))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .px(px(10.0))
                                    .py(px(8.0))
                                    .text_size(px(11.0))
                                    .text_color(p.text_muted)
                                    .child("Library & version"),
                            )
                            .children(dv.playback_choices.iter().enumerate().map(
                                |(index, choice)| {
                                    let active = selected.same_choice(choice);
                                    let choice = choice.clone();
                                    div()
                                        .id(SharedString::from(format!("detail-version-{index}")))
                                        .when(index == 0, |row| {
                                            row.track_focus(&this.first_version_focus)
                                        })
                                        .flex_none()
                                        .px(px(10.0))
                                        .py(px(10.0))
                                        .rounded(px(6.0))
                                        .hover(|s| s.bg(p.surface_hover))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(10.0))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(3.0))
                                                .child(
                                                    div()
                                                        .text_size(px(12.5))
                                                        .text_color(if active {
                                                            crate::theme::accent_ink(p)
                                                        } else {
                                                            p.text
                                                        })
                                                        .child(SharedString::from(choice.label())),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(p.text_muted)
                                                        .child(SharedString::from(
                                                            if choice.format.is_empty() {
                                                                choice.copy.server_name.clone()
                                                            } else {
                                                                format!(
                                                                    "{} · {}",
                                                                    choice.copy.server_name,
                                                                    choice.format
                                                                )
                                                            },
                                                        )),
                                                ),
                                        )
                                        .when(active, |el| {
                                            el.child(icon_svg("icons/check.svg", 14.0, p.accent))
                                        })
                                        .on_activate(p.text, cx, move |app, window, cx| {
                                            cx.stop_propagation();
                                            window.focus(&app.version_picker_focus, cx);
                                            if app.detail_view.detail.as_ref().is_some_and(|d| {
                                                d.item.media_type == MediaType::Show
                                            }) && (app.detail_view.server_id
                                                != choice.copy.server_id
                                                || app.detail_view.item_id != choice.copy.item_id)
                                            {
                                                app.open_detail_copy(
                                                    choice.copy.server_id.clone(),
                                                    choice.copy.item_id.clone(),
                                                    cx,
                                                );
                                                return;
                                            }
                                            app.detail_view.selected_playback =
                                                Some(choice.clone());
                                            app.detail_view.playback_chosen_by_user = true;
                                            app.detail_view.version_menu_open = false;
                                            app.resolve_album_copy(cx);
                                            cx.notify();
                                        })
                                        .into_any_element()
                                },
                            )),
                    ),
                )
                .with_priority(2),
            )
        })
        .into_any_element()
}

pub fn render_catalog_detail(
    this: &CinlumApp,
    key: &str,
    p: Palette,
    window: &gpui::Window,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let Some(view) = this.catalog_views.get(key) else {
        return div().into_any_element();
    };
    let catalog = &view.detail.item;
    let item = MediaItem {
        library_title: None,
        sort_title: None,
        id: catalog.id.clone(),
        server_id: String::new(),
        server_name: String::new(),
        server_type: cinlum_core::ServerType::Plex,
        media_type: catalog.media_type,
        title: catalog.title.clone(),
        subtitle: None,
        summary: catalog.summary.clone(),
        tagline: None,
        year: catalog.year,
        content_rating: None,
        rating: catalog.rating,
        audience_rating: None,
        duration_ms: 0,
        view_offset_ms: 0,
        is_watched: false,
        is_favorite: false,
        thumb_url: catalog.poster_url.clone(),
        art_url: catalog.backdrop_url.clone(),
        square_art_url: None,
        clear_logo_url: None,
        parent_id: None,
        parent_title: None,
        grandparent_id: None,
        grandparent_title: None,
        index_number: None,
        parent_index_number: None,
        child_count: None,
        leaf_count: None,
        viewed_leaf_count: None,
        studio: None,
        genres: view.detail.genres.clone(),
        external_ids: catalog.external_ids.clone(),
        added_at: None,
        alternate_copies: vec![],
        badges: cinlum_core::MediaBadges {
            resolution: None,
            audio_codec: None,
            audio_channels: None,
            is_hdr: false,
            is_dolby_vision: false,
            is_atmos: false,
        },
    };
    let dv = crate::state::DetailViewState {
        catalog_key: Some(key.to_string()),
        synopsis_expanded: view.synopsis_expanded,
        error: view.error.clone(),
        detail: Some(cinlum_core::MediaDetail {
            item,
            versions: vec![],
            chapters: vec![],
            markers: vec![],
            cast: view.detail.cast.clone(),
            directors: vec![],
            extras: vec![],
            related: vec![],
            children: vec![],
            tracker_scores: vec![],
        }),
        ..Default::default()
    };
    render_detail_view(this, &dv, p, window, cx)
}

fn detail_row_id(index: usize, server: &str, item: &str) -> SharedString {
    format!("ep-row-{index}-{server}-{item}").into()
}

#[test]
fn repeated_playlist_entries_have_distinct_interaction_state() {
    assert_ne!(detail_row_id(0, "A", "7"), detail_row_id(2, "A", "7"));
    assert_ne!(detail_row_id(0, "A", "7"), detail_row_id(0, "A", "8"));
}

fn render_episode_row(
    this: &CinlumApp,
    index: usize,
    ep: &MediaItem,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let ep_clone = ep.clone();
    let thumb = ep
        .thumb_url
        .as_deref()
        .or(ep.art_url.as_deref())
        .map(|url| this.images.visible_image(url, 640, this.tokio.clone(), 9.0));
    let ep_code = match (ep.parent_index_number, ep.index_number) {
        (Some(s), Some(e)) => format!("S{s:02} E{e:02}"),
        (None, Some(e)) => format!("E{e:02}"),
        _ => String::new(),
    };
    let runtime = format_runtime_short(ep.duration_ms);
    let progress = if ep.duration_ms > 0 && ep.view_offset_ms > 0 {
        Some((ep.view_offset_ms as f32 / ep.duration_ms as f32).clamp(0.02, 1.0))
    } else {
        None
    };

    div()
        .id(detail_row_id(index, &ep.server_id, &ep.id))
        .on_mouse_down(
            gpui::MouseButton::Right,
            super::media_menu::for_item(ep, cx),
        )
        .w_full()
        .flex_none()
        .p(px(12.0))
        .rounded(px(12.0))
        .bg(p.surface)
        .hover(|s| s.bg(p.surface_hover))
        .border_1()
        .border_color(p.border)
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(14.0))
        .on_activate(p.text, cx, move |app, window, cx| {
            if ep_clone.media_type == MediaType::Track {
                app.play_item(ep_clone.clone(), None, window, cx);
            } else {
                app.select_media(&ep_clone, window, cx);
            }
        })
        .child(
            div()
                .relative()
                .w(px(152.0))
                .h(px(86.0))
                .flex_none()
                .rounded(px(9.0))
                .overflow_hidden()
                .bg(p.elevated)
                .child(match thumb {
                    Some(image) => image,
                    None => div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon_svg("icons/play.svg", 18.0, p.text_subtle))
                        .into_any_element(),
                })
                .when_some(progress, |el, ratio| {
                    el.child(super::card_progress(ratio, 9., p))
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(!ep_code.is_empty(), |el| {
                            el.child(badge_pill(ep_code, p.elevated, p.accent))
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_size(px(14.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(SharedString::from(ep.title.clone())),
                        ),
                )
                .when_some(
                    ep.summary
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty()),
                    |el, sum| {
                        el.child(
                            div()
                                .w_full()
                                .max_w(px(840.0))
                                .text_size(px(12.0))
                                .line_height(px(18.0))
                                .text_color(p.text_muted)
                                .text_ellipsis()
                                .line_clamp(2)
                                .child(SharedString::from(sum.to_owned())),
                        )
                    },
                ),
        )
        .when(ep.is_watched || !runtime.is_empty(), |el| {
            el.child(
                div()
                    .min_w(px(124.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(10.0))
                    .when(ep.is_watched, |col| {
                        col.child(badge_pill("WATCHED", rgba(0x22C55E26), p.success))
                    })
                    .when(!runtime.is_empty(), |col| {
                        col.child(
                            div()
                                .flex_none()
                                .whitespace_nowrap()
                                .text_size(px(12.0))
                                .text_color(p.text_subtle)
                                .child(SharedString::from(runtime)),
                        )
                    }),
            )
        })
        .into_any_element()
}

fn hero_can_play(kind: MediaType) -> bool {
    kind != MediaType::Artist
}

#[test]
fn hero_plays_album_queues_but_does_not_reopen_artists() {
    assert!(!hero_can_play(MediaType::Artist));
    assert!(hero_can_play(MediaType::Album));
    assert!(hero_can_play(MediaType::Track));
}
