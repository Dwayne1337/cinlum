use super::{detail_poster_card, icon_svg, primary_icon_button, secondary_icon_button};
use crate::{app::CinlumApp, theme::Palette};
use cinlum_core::{
    CatalogItem, CatalogSource, MediaItem, MediaType, PersonCredit, SeerrRequestPayload,
};
use gpui::{AnyElement, Context, ObjectFit, SharedString, div, img, prelude::*, px};

pub fn media_grid(
    this: &CinlumApp,
    id: &str,
    title: &str,
    items: &[MediaItem],
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    div()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(section_title(title, items.len(), p))
        .child(
            div()
                .w_full()
                .flex_none()
                .flex()
                .flex_wrap()
                .gap(px(20.0))
                .children(items.iter().map(|item| {
                    let mut resolutions: Vec<String> =
                        std::iter::once(item.badges.resolution.as_deref())
                            .chain(
                                item.alternate_copies
                                    .iter()
                                    .map(|c| c.resolution.as_deref()),
                            )
                            .flatten()
                            .map(|r| match r.to_lowercase().as_str() {
                                "4k" | "2160" => "4K".into(),
                                "1080" => "1080p".into(),
                                "720" => "720p".into(),
                                _ => r.to_uppercase(),
                            })
                            .collect();
                    resolutions.sort();
                    resolutions.dedup();
                    div()
                        .w(px(156.0))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(detail_poster_card(this, item, id, 156.0, p, cx))
                        .when(!item.alternate_copies.is_empty(), |el| {
                            el.child(div().text_size(px(11.0)).text_color(p.text_muted).child(
                                SharedString::from(if resolutions.len() > 1 {
                                    resolutions.join(" · ")
                                } else {
                                    format!("{} versions", item.alternate_copies.len() + 1)
                                }),
                            ))
                        })
                        .into_any_element()
                })),
        )
        .into_any_element()
}

fn section_title(title: &str, count: usize, p: Palette) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .text_size(px(18.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(p.text)
                .child(SharedString::from(title.to_string())),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(p.text_subtle)
                .child(count.to_string()),
        )
}

pub fn person_card(
    this: &CinlumApp,
    person: &PersonCredit,
    source: Option<String>,
    id: String,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let portrait = person.thumb_url.as_ref().map(|url| {
        this.images
            .visible_image(url.clone(), 256, this.tokio.clone(), 52.0)
    });
    let target = person.clone();
    div()
        .id(SharedString::from(id))
        .w(px(112.0))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .cursor_pointer()
        .hover(|s| s.opacity(0.78))
        .on_click(
            cx.listener(move |app, _, _, cx| app.open_person(source.clone(), target.clone(), cx)),
        )
        .child(
            div()
                .size(px(104.0))
                .flex_none()
                .rounded_full()
                .overflow_hidden()
                .bg(p.surface)
                .child(match portrait {
                    Some(image) => image,
                    None => div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon_svg("icons/user.svg", 32.0, p.text_subtle))
                        .into_any_element(),
                }),
        )
        .child(
            div()
                .w(px(110.0))
                .line_height(px(18.0))
                .text_size(px(12.5))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(p.text)
                .line_clamp(2)
                .child(SharedString::from(person.name.clone())),
        )
        .when_some(person.role.clone(), |el, role| {
            el.child(
                div()
                    .w(px(110.0))
                    .line_height(px(16.0))
                    .text_size(px(11.5))
                    .text_color(p.text_muted)
                    .line_clamp(2)
                    .child(SharedString::from(role)),
            )
        })
        .into_any_element()
}

pub fn catalog_card(
    this: &CinlumApp,
    item: &CatalogItem,
    id: String,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let poster = item
        .poster_url
        .as_deref()
        .and_then(|u| this.image_for_url(u, cx));
    let target = item.clone();
    div()
        .id(SharedString::from(id))
        .w(px(156.0))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .cursor_pointer()
        .on_click(cx.listener(move |app, _, _, cx| app.open_catalog(target.clone(), cx)))
        .child(
            div()
                .w(px(156.0))
                .h(px(234.0))
                .rounded(px(10.0))
                .overflow_hidden()
                .bg(p.surface)
                .border_1()
                .border_color(gpui::rgba(0x00000000))
                .hover(|s| s.border_color(p.accent))
                .child(match poster {
                    Some(image) => img(image)
                        .size_full()
                        .rounded(px(10.0))
                        .object_fit(ObjectFit::Cover)
                        .into_any_element(),
                    None => div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon_svg("icons/film.svg", 28.0, p.text_subtle))
                        .into_any_element(),
                }),
        )
        .child(
            div()
                .w(px(156.0))
                .text_size(px(13.0))
                .line_height(px(19.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(p.text)
                .line_clamp(2)
                .child(SharedString::from(item.title.clone())),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(p.text_muted)
                .child(SharedString::from(format!(
                    "{}{}",
                    if item.media_type == MediaType::Show {
                        "TV show"
                    } else {
                        "Movie"
                    },
                    item.year.map(|y| format!(" · {y}")).unwrap_or_default()
                ))),
        )
        .into_any_element()
}

pub fn catalog_grid(
    this: &CinlumApp,
    id: &str,
    title: &str,
    items: &[CatalogItem],
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    div()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(section_title(title, items.len(), p))
        .child(
            div()
                .w_full()
                .flex_none()
                .flex()
                .flex_wrap()
                .gap(px(20.0))
                .children(
                    items
                        .iter()
                        .enumerate()
                        .map(|(i, item)| catalog_card(this, item, format!("{id}-{i}"), p, cx)),
                ),
        )
        .into_any_element()
}

pub fn render_person(
    this: &CinlumApp,
    key: &str,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let Some(view) = this.person_views.get(key) else {
        return div().into_any_element();
    };
    let detail = &view.detail;
    let person = &detail.person;
    let portrait = person
        .thumb_url
        .as_deref()
        .and_then(|u| this.image_for_url(u, cx));
    let mut page = div()
        .id("person-scroll")
        .size_full()
        .overflow_y_scroll()
        .restrict_scroll_to_axis()
        .p(px(28.0))
        .pt(px(super::PAGE_TOP_PADDING))
        .flex()
        .flex_col()
        .gap(px(28.0))
        .child(div().flex_none().flex().child(secondary_icon_button(
            "person-back",
            Some("icons/chevron-left.svg"),
            "Back",
            p,
            |app, _, cx| app.navigate_back(cx),
            cx,
        )))
        .child(
            div()
                .flex_none()
                .flex()
                .gap(px(28.0))
                .items_start()
                .child(
                    div()
                        .size(px(156.0))
                        .flex_none()
                        .rounded_full()
                        .overflow_hidden()
                        .bg(p.surface)
                        .child(match portrait {
                            Some(image) => img(image)
                                .size_full()
                                .rounded_full()
                                .object_fit(ObjectFit::Cover)
                                .into_any_element(),
                            None => div()
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon_svg("icons/user.svg", 48.0, p.text_subtle))
                                .into_any_element(),
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .gap(px(14.0))
                        .child(
                            div()
                                .text_size(px(30.0))
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(p.text)
                                .child(SharedString::from(person.name.clone())),
                        )
                        .when(!view.loading, |el| {
                            el.child(div().text_size(px(13.0)).text_color(p.text_muted).child(
                                SharedString::from(format!(
                                    "{} movies · {} TV shows in your libraries",
                                    detail.movies.len(),
                                    detail.shows.len()
                                )),
                            ))
                        })
                        .when_some(detail.birthday.clone(), |el, date| {
                            el.child(div().text_size(px(13.0)).text_color(p.text_muted).child(
                                SharedString::from(format!(
                                        "Born {date}{}",
                                        detail
                                            .birthplace
                                            .as_ref()
                                            .map(|p| format!(" · {p}"))
                                            .unwrap_or_default()
                                    )),
                            ))
                        })
                        .when_some(detail.biography.clone(), |el, bio| {
                            el.child(
                                div()
                                    .max_w(px(850.0))
                                    .text_size(px(13.5))
                                    .line_height(px(21.0))
                                    .text_color(p.text_muted)
                                    .child(SharedString::from(bio)),
                            )
                        })
                        .when(view.loading, |el| {
                            el.child(
                                div()
                                    .text_size(px(13.0))
                                    .text_color(p.text_muted)
                                    .child("Finding movies and shows…"),
                            )
                        }),
                ),
        );
    if let Some(error) = &view.error {
        let source = view.source_server.clone();
        let target = person.clone();
        page = page.child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(p.text_muted)
                        .child(SharedString::from(error.clone())),
                )
                .child(secondary_icon_button(
                    "person-retry",
                    Some("icons/refresh-cw.svg"),
                    "Retry",
                    p,
                    move |app, _, cx| app.open_person(source.clone(), target.clone(), cx),
                    cx,
                )),
        );
    }
    if !detail.movies.is_empty() {
        page = page.child(media_grid(
            this,
            "person-movies",
            "Movies in your libraries",
            &detail.movies,
            p,
            cx,
        ));
    }
    if !detail.shows.is_empty() {
        page = page.child(media_grid(
            this,
            "person-shows",
            "TV shows in your libraries",
            &detail.shows,
            p,
            cx,
        ));
    }
    if !detail.known_for.is_empty() {
        page = page.child(catalog_grid(
            this,
            "person-known-for",
            "Filmography",
            &detail.known_for,
            p,
            cx,
        ));
    }
    if !view.loading
        && view.error.is_none()
        && detail.movies.is_empty()
        && detail.shows.is_empty()
        && detail.known_for.is_empty()
    {
        page = page.child(
            div()
                .text_size(px(13.0))
                .text_color(p.text_muted)
                .child("No matching titles in your connected libraries."),
        );
    }
    page.into_any_element()
}

pub fn render_catalog_detail(
    this: &CinlumApp,
    key: &str,
    p: Palette,
    window: &gpui::Window,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    super::detail::render_catalog_detail(this, key, p, window, cx)
}

pub fn catalog_actions(
    this: &CinlumApp,
    key: &str,
    allow_request: bool,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let Some(view) = this.catalog_views.get(key) else {
        return div().into_any_element();
    };
    let detail = &view.detail;
    let item = &detail.item;
    let mut actions = div().flex().flex_wrap().gap(px(10.0));
    if item.source == CatalogSource::PlexDiscover
        && let Some(profile) = this.active_profile.as_ref().map(|p| p.id.clone())
    {
        let key = key.to_string();
        actions = actions.child(secondary_icon_button(
            "catalog-watchlist",
            Some(if item.in_watchlist {
                "icons/check.svg"
            } else {
                "icons/plus.svg"
            }),
            if view.watchlist_busy {
                "Updating…"
            } else if item.in_watchlist {
                "In Watchlist"
            } else {
                "Add to Watchlist"
            },
            p,
            move |app, _, cx| app.toggle_catalog_watchlist(key.clone(), profile.clone(), cx),
            cx,
        ));
    }
    let seerr = this
        .settings
        .seerr_url
        .as_ref()
        .is_some_and(|s| !s.is_empty())
        && this
            .settings
            .seerr_api_key
            .as_ref()
            .is_some_and(|s| !s.is_empty());
    if allow_request
        && seerr
        && view.lookup_complete
        && !view.loading
        && detail.local_items.is_empty()
        && !matches!(
            item.seerr_status.as_deref(),
            Some("Available" | "Pending" | "Processing")
        )
        && let Some(id) = item
            .external_ids
            .tmdb
            .as_ref()
            .and_then(|s| s.parse::<i64>().ok())
        && (item.media_type != MediaType::Show || !detail.seasons.is_empty())
    {
        let lookup_id = view.lookup_id;
        let key = key.to_owned();
        let payload = SeerrRequestPayload {
            tmdb_id: id,
            media_type: item.media_type,
            is_4k: false,
            seasons: detail.seasons.clone(),
            server_id: None,
            profile_id: None,
            root_folder: None,
        };
        let title = item.title.clone();
        actions = actions.child(primary_icon_button(
            "catalog-request",
            Some("icons/plus.svg"),
            if this.secondary.catalog_request_busy {
                "Requesting…"
            } else {
                "Request"
            },
            p,
            move |app, _, cx| {
                app.request_seerr(&key, lookup_id, payload.clone(), title.clone(), cx)
            },
            cx,
        ));
    }
    actions.into_any_element()
}
