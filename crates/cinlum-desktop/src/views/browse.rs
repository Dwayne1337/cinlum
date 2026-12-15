use super::{
    ActionControl, detail_poster_card, icon_svg, primary_icon_button, secondary_icon_button,
};
use crate::{app::CinlumApp, theme::Palette};
use cinlum_core::{CatalogItem, CatalogSource, MediaItem, MediaType, PersonCredit};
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
        .on_activate(p, cx, move |app, _, cx| {
            app.open_person(source.clone(), target.clone(), cx)
        })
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
        .on_mouse_down(
            gpui::MouseButton::Right,
            super::media_menu::for_catalog(item, cx),
        )
        .w(px(156.0))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .cursor_pointer()
        .on_activate(p, cx, move |app, _, cx| {
            app.open_catalog(target.clone(), cx)
        })
        .child(
            div()
                .relative()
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
                })
                .when(
                    this.secondary.watchlist_membership(item) == Some(true),
                    |poster| {
                        poster.child(
                            div()
                                .absolute()
                                .top(px(8.))
                                .left(px(8.))
                                .size(px(26.))
                                .rounded_full()
                                .bg(p.accent)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon_svg("icons/bookmark.svg", 14., p.accent_text)),
                        )
                    },
                ),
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
    if let Some(error) = view.lookup_warning() {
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
                        .child(SharedString::from(error.to_owned())),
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
    if view.no_local_titles() {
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
        let busy = view.watchlist_busy;
        // A standalone Discover card is independent of the last local detail.
        let association = if allow_request {
            None
        } else {
            this.detail_view.watchlist_association.clone()
        };
        let target = if association.is_some() {
            this.detail_view
                .watchlist_target
                .as_ref()
                .filter(|t| t.id == item.id && t.media_type == item.media_type)
        } else {
            Some(item)
        }
        .cloned();
        let member = association.as_ref().map(|a| a.member());
        let generation = this.secondary.member_generation;
        let membership = this.secondary.watchlist_membership_for(item, member);
        actions = actions.child(secondary_icon_button(
            "catalog-watchlist",
            Some(if membership == Some(true) {
                "icons/check.svg"
            } else {
                "icons/bookmark.svg"
            }),
            match membership {
                _ if busy => "Updating…",
                Some(true) => "In Watchlist",
                Some(false) => "Add to Watchlist",
                None if this.secondary.watchlist_loading_for(member) => "Checking Watchlist…",
                None => "Retry Watchlist",
            },
            p,
            move |app, _, cx| {
                if busy
                    || app.secondary.member_generation != generation
                    || (!allow_request && app.detail_view.catalog_key.as_ref() != Some(&key))
                {
                    return;
                }
                if let Some(saved) = membership {
                    let Some(target) = target.clone() else { return };
                    app.toggle_catalog_watchlist(
                        target,
                        profile.clone(),
                        saved,
                        association.clone(),
                        cx,
                    )
                } else {
                    app.load_watchlist(association.clone(), cx);
                    cx.notify();
                }
            },
            cx,
        ));
    }
    if allow_request
        && let Some(lookup_id) = view.lookup_id
        && let Some(id) = this.requestable_id(key, lookup_id)
    {
        let key = key.to_owned();
        actions = actions.child(primary_icon_button(
            "catalog-request",
            Some("icons/plus.svg"),
            if this.requesting_seerr(item.media_type, id) {
                "Requesting…"
            } else {
                "Request"
            },
            p,
            move |app, _, cx| app.request_seerr(&key, lookup_id, cx),
            cx,
        ));
    }
    actions.into_any_element()
}
