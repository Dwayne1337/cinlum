use gpui::{AnyElement, Context, SharedString, div, prelude::*, px, rgba};

use crate::app::CinlumApp;
use crate::theme::Palette;
use crate::views::{badge_pill, danger_icon_button, icon_only_button, secondary_button};

fn suggestion_message(
    failed: bool,
    home_failed: bool,
    has_suggestions: bool,
    has_servers: bool,
) -> Option<&'static str> {
    if failed || home_failed {
        Some("Could not refresh suggestions. Try Refresh again.")
    } else if has_suggestions {
        None
    } else if has_servers {
        Some("No suggestions available.")
    } else {
        Some("Connect a media server to browse suggestions and search your libraries.")
    }
}

#[test]
fn suggestion_failure_remains_visible_alongside_other_results() {
    for has_suggestions in [true, false] {
        assert!(
            suggestion_message(true, false, has_suggestions, true)
                .unwrap()
                .contains("Could not refresh")
        );
    }
    assert!(suggestion_message(false, false, true, true).is_none());
    assert!(
        suggestion_message(false, true, false, true)
            .unwrap()
            .starts_with("Could not")
    );
    assert_eq!(
        suggestion_message(false, false, false, true),
        Some("No suggestions available.")
    );
    assert!(
        suggestion_message(false, false, false, false)
            .unwrap()
            .starts_with("Connect")
    );
}

pub fn render_search(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    let mut page = div()
        .size_full()
        .min_h(px(0.0))
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .flex_none()
                .px(px(super::PAGE_INSET))
                .pt(px(super::PAGE_TOP_PADDING))
                .pb(px(20.0))
                .flex()
                .flex_col()
                .gap(px(18.0))
                .child(super::page_title("Search", p))
                .child(this.search_input.clone()),
        );
    let mut content = div()
        .w_full()
        .flex_none()
        .px(px(super::PAGE_INSET))
        .pb(px(36.0))
        .flex()
        .flex_col()
        .gap(px(32.0));
    if this.secondary.search_query.is_empty() {
        let hubs = crate::state::discover_hubs(&this.all_hubs);
        content = content.child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(20.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child("Discover"),
                        )
                        .child(
                            div()
                                .text_size(px(13.0))
                                .text_color(p.text_muted)
                                .child("Find something to watch, or search your libraries."),
                        ),
                )
                .child(icon_only_button(
                    "search-refresh",
                    "icons/refresh-cw.svg",
                    p,
                    |app, _, cx| {
                        app.refresh_all(cx);
                        app.load_explore(cx);
                    },
                    cx,
                )),
        );
        let mut suggestions = !hubs.is_empty();
        for hub in &hubs {
            content = content.child(super::browse::media_grid(
                this,
                &format!("suggest-{}", hub.id),
                &hub.title,
                &hub.items,
                p,
                cx,
            ));
        }
        if hubs.is_empty() {
            let recent = crate::state::visible_home_hubs(&this.all_hubs, &this.settings);
            let items = cinlum_core::services::dedup::deduplicate_continue_watching(
                recent
                    .iter()
                    .flat_map(|h| h.items.iter().cloned())
                    .collect(),
            );
            if !items.is_empty() {
                suggestions = true;
                content = content.child(super::browse::media_grid(
                    this,
                    "suggest-library",
                    "From your libraries",
                    &items.into_iter().take(24).collect::<Vec<_>>(),
                    p,
                    cx,
                ));
            }
        }
        for row in &this.secondary.explore_rows {
            if row.id != "plex-watchlist" && !row.items.is_empty() {
                suggestions = true;
                content = content.child(super::browse::catalog_grid(
                    this,
                    &format!("suggest-catalog-{}", row.id),
                    &row.title,
                    &row.items,
                    p,
                    cx,
                ));
            }
        }
        if this.secondary.explore_loading || this.home_refresh.loading() {
            content = content.child(
                div()
                    .text_size(px(12.0))
                    .text_color(p.text_subtle)
                    .child("Loading more suggestions…"),
            );
        } else if let Some(message) = suggestion_message(
            this.secondary.suggestions_failed,
            this.home_refresh.error.is_some()
                || this.server_statuses.iter().any(|s| s.error.is_some()),
            suggestions,
            !this.servers.is_empty(),
        ) {
            content = content.child(
                div()
                    .text_size(px(13.0))
                    .text_color(p.text_muted)
                    .child(message),
            );
        }
    } else if this.secondary.search_loading && this.secondary.search_results.is_none() {
        content = content.child(div().text_size(px(13.0)).text_color(p.text_muted).child(
            SharedString::from(format!("Searching for “{}”…", this.secondary.search_query)),
        ));
    } else if let Some(error) = &this.secondary.search_error {
        content = content
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(p.text_muted)
                    .child(SharedString::from(error.clone())),
            )
            .child(div().flex().child(secondary_button(
                "search-retry",
                "Try again",
                p,
                |app, _, cx| app.run_search(cx),
                cx,
            )));
    } else if let Some(results) = &this.secondary.search_results {
        if !results.failed_servers.is_empty() {
            content = content.child(div().text_size(px(13.0)).text_color(p.warning).child(
                SharedString::from(format!(
                    "Partial results. Could not search {}.",
                    results.failed_servers.join(", ")
                )),
            ));
        }
        let total = results.movies.len()
            + results.shows.len()
            + results.episodes.len()
            + results.music.len()
            + results.people.len();
        content = content.child(div().text_size(px(13.0)).text_color(p.text_muted).child(
            SharedString::from(format!(
                "{total} result{} for “{}”",
                if total == 1 { "" } else { "s" },
                this.secondary.search_query
            )),
        ));
        for (id, title, items) in [
            ("search-movies", "Movies", &results.movies),
            ("search-shows", "TV shows", &results.shows),
            ("search-episodes", "Episodes", &results.episodes),
            ("search-music", "Music & audiobooks", &results.music),
        ] {
            if !items.is_empty() {
                content = content.child(super::browse::media_grid(this, id, title, items, p, cx));
            }
        }
        if !results.people.is_empty() {
            content = content.child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(18.0))
                    .child(
                        div()
                            .text_size(px(18.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("People"),
                    )
                    .child(
                        div().flex().flex_wrap().gap(px(20.0)).children(
                            results
                                .people
                                .iter()
                                .enumerate()
                                .map(|(i, (server, person))| {
                                    super::browse::person_card(
                                        this,
                                        person,
                                        Some(server.clone()),
                                        format!("search-person-{server}-{}-{i}", person.id),
                                        p,
                                        cx,
                                    )
                                }),
                        ),
                    ),
            );
        }
        if this.secondary.search_loading {
            content = content.child(
                div()
                    .text_size(px(12.0))
                    .text_color(p.text_subtle)
                    .child("Searching remaining servers…"),
            );
        }
        if total == 0 && !this.secondary.search_loading && results.failed_servers.is_empty() {
            content = content.child(
                div()
                    .text_size(px(15.0))
                    .text_color(p.text_muted)
                    .child("No matches. Try another title, actor, or artist."),
            );
        }
    }
    if !this.secondary.search_query.is_empty()
        && this
            .settings
            .seerr_url
            .as_ref()
            .is_some_and(|url| !url.is_empty())
        && this
            .settings
            .seerr_api_key
            .as_ref()
            .is_some_and(|key| !key.is_empty())
    {
        content = content.child(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(18.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(18.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child("Beyond your libraries"),
                        )
                        .child(secondary_button(
                            "search-catalog",
                            if this.secondary.catalog_search_loading {
                                "Searching…"
                            } else {
                                "Search catalog & request"
                            },
                            p,
                            |app, _, cx| app.search_explore_catalog(cx),
                            cx,
                        )),
                )
                .when_some(this.secondary.catalog_search_error.clone(), |el, error| {
                    el.child(
                        div()
                            .text_color(p.text_muted)
                            .child(SharedString::from(error)),
                    )
                })
                .child(
                    div().w_full().flex().flex_wrap().gap(px(20.0)).children(
                        this.secondary
                            .catalog_search
                            .iter()
                            .enumerate()
                            .map(|(i, item)| {
                                super::browse::catalog_card(
                                    this,
                                    item,
                                    format!("catalog-search-{i}"),
                                    p,
                                    cx,
                                )
                            }),
                    ),
                ),
        );
    }
    page = page.child(velorra::scroll_area(
        "search-scroll",
        &this.search_scroll,
        &this.search_scrollbar,
        content.into_any_element(),
        p,
        cx,
    ));
    page.into_any_element()
}

pub fn render_explore(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    let mut items = this
        .secondary
        .explore_rows
        .iter()
        .filter(|row| row.id == "plex-watchlist")
        .flat_map(|row| row.items.iter())
        .collect::<Vec<_>>();
    let total = items.len();
    items.retain(|i| {
        this.watchlist_filter
            .is_none_or(|kind| i.media_type == kind)
    });
    let mut page = div()
        .w_full()
        .p(px(super::PAGE_INSET))
        .pt(px(super::PAGE_TOP_PADDING))
        .flex()
        .flex_col()
        .gap(px(24.0))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(super::page_title("Watchlist", p))
                        .when(
                            this.secondary.explore_error.is_none() || !items.is_empty(),
                            |header| {
                                header.child(
                                    div().text_size(px(13.0)).text_color(p.text_muted).child(
                                        SharedString::from(format!(
                                            "{} saved {} · Plex",
                                            total,
                                            if total == 1 { "title" } else { "titles" }
                                        )),
                                    ),
                                )
                            },
                        ),
                )
                .child(icon_only_button(
                    "refresh-watchlist",
                    "icons/refresh-cw.svg",
                    p,
                    |app, _, cx| app.load_explore(cx),
                    cx,
                )),
        );
    if let Some(error) = &this.secondary.explore_error {
        page = page.child(super::retry_banner(
            error.clone(),
            CinlumApp::load_explore,
            p,
            cx,
        ));
    }
    if total > 0 {
        page = page.child(
            div().flex_none().flex().gap_2().children(
                [
                    ("all-saved", "All", None),
                    ("saved-films", "Movies", Some(cinlum_core::MediaType::Movie)),
                    (
                        "saved-shows",
                        "TV Shows",
                        Some(cinlum_core::MediaType::Show),
                    ),
                ]
                .into_iter()
                .map(|(id, label, kind)| {
                    super::library::toggle_chip(
                        id,
                        label,
                        this.watchlist_filter == kind,
                        p,
                        move |app, _, cx| {
                            app.watchlist_filter = kind;
                            cx.notify();
                        },
                        cx,
                    )
                    .into_any_element()
                }),
            ),
        );
    }
    if items.is_empty() && this.secondary.explore_error.is_none() {
        let has_plex = this
            .servers
            .iter()
            .any(|s| s.server_type == cinlum_core::ServerType::Plex);
        let message = if this.secondary.explore_loading {
            "Loading your watchlist…"
        } else if total > 0 {
            "No saved titles in this category."
        } else if !has_plex {
            "Connect Plex to sync your watchlist."
        } else {
            "Right-click a movie or show and choose Add to Watchlist."
        };
        page = page.child(
            div()
                .flex_none()
                .py(px(56.))
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .child(super::icon_svg("icons/bookmark.svg", 32., p.accent))
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(p.text_muted)
                        .child(message),
                )
                .when(!this.secondary.explore_loading && total == 0, |el| {
                    el.child(secondary_button(
                        "watchlist-find",
                        if has_plex {
                            "Find titles"
                        } else {
                            "Connect a server"
                        },
                        p,
                        move |app, _, cx| {
                            if has_plex {
                                app.navigate(crate::state::Destination::Search, cx)
                            } else {
                                app.open_add_server(cx)
                            }
                        },
                        cx,
                    ))
                }),
        );
    } else if !items.is_empty() {
        page = page.child(
            div()
                .flex_none()
                .w_full()
                .flex()
                .flex_wrap()
                .gap(px(20.0))
                .children(items.into_iter().enumerate().map(|(i, item)| {
                    super::browse::catalog_card(this, item, format!("watchlist-{i}"), p, cx)
                })),
        );
    }
    super::scroll_page(this, "watchlist-scroll", page, p, cx)
}

fn channel_row_id(channel: &cinlum_core::LiveTvChannel) -> SharedString {
    format!(
        "ch-{:?}-{:?}-{:?}-{}",
        channel.server_id, channel.lineup_id, channel.dvr_key, channel.id
    )
    .into()
}

#[test]
fn keyless_tuners_with_the_same_channel_have_distinct_rows() {
    let mut channel: cinlum_core::LiveTvChannel = serde_json::from_value(serde_json::json!({
        "id":"same","server_id":"server","server_name":"server","lineup_id":"A",
        "number":"1","call_sign":"ONE","name":"One","is_favorite":false
    }))
    .unwrap();
    let first = channel_row_id(&channel);
    channel.lineup_id = Some("B".into());
    assert_ne!(first, channel_row_id(&channel));
    assert!(crate::state::channel_unavailable(true, &channel).is_some());
    assert!(crate::state::channel_unavailable(false, &channel).is_none());
    channel.dvr_key = Some(5);
    assert!(crate::state::channel_unavailable(true, &channel).is_none());
}

pub fn render_live_tv(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    let mut page = div()
        .w_full()
        .p(px(super::PAGE_INSET))
        .pt(px(super::PAGE_TOP_PADDING))
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(super::page_title("Live TV & DVR", p))
                .child(icon_only_button(
                    "refresh-livetv",
                    "icons/refresh-cw.svg",
                    p,
                    |app, _, cx| app.load_live_tv(cx),
                    cx,
                )),
        );

    if let Some(error) = &this.secondary.live_refresh.error {
        page = page.child(div().text_color(p.warning).child(format!(
            "Could not refresh channels. Try Refresh again. {error}"
        )));
    } else if this.secondary.live_refresh.loading() {
        page = page.child(div().text_color(p.text_muted).child("Loading channels…"));
    }
    if this.secondary.live_channels.is_empty()
        && !this.secondary.live_refresh.loading()
        && this.secondary.live_refresh.error.is_none()
    {
        page = page.child(
            div()
                .p(px(36.0))
                .rounded(px(12.0))
                .bg(p.surface)
                .text_color(p.text_muted)
                .child("No Live TV tuners or channels available on your connected servers."),
        );
    } else {
        let rows: Vec<AnyElement> = this
            .secondary
            .live_channels
            .iter()
            .map(|ch| {
                let unavailable = this.channel_unavailable(ch);
                let channel = ch.clone();
                div()
                    .id(channel_row_id(ch))
                    .p(px(14.0))
                    .rounded(px(12.0))
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .when(unavailable.is_none(), |el| {
                        el.hover(|s| s.bg(p.surface_hover))
                            .cursor_pointer()
                            .on_click(cx.listener(move |app, _, window, cx| {
                                app.play_channel(channel.clone(), window, cx);
                            }))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(badge_pill(ch.number.clone(), p.elevated, p.accent))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(p.text)
                                            .child(SharedString::from(ch.name.clone())),
                                    )
                                    .when_some(ch.current_program.as_ref(), |el, prog| {
                                        el.child(
                                            div()
                                                .text_size(px(12.0))
                                                .text_color(p.text_muted)
                                                .child(SharedString::from(prog.title.clone())),
                                        )
                                    }),
                            ),
                    )
                    .when(unavailable.is_none(), |el| {
                        el.child(badge_pill("LIVE", rgba(0xEF444430), p.danger))
                    })
                    .when_some(unavailable, |el, reason| {
                        el.child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.text_muted)
                                .child(reason),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        page = page.child(div().flex().flex_col().gap(px(10.0)).children(rows));
    }

    if this.secondary.dvr_unavailable || !this.secondary.dvr.failed_server_ids.is_empty() {
        page = page.child(
            div()
                .text_color(p.warning)
                .child("Some recording schedules could not be refreshed. Try Refresh again."),
        );
    }
    if !this.secondary.dvr.recordings.is_empty() {
        let recs: Vec<AnyElement> = this
            .secondary
            .dvr
            .recordings
            .iter()
            .map(|r| {
                div()
                    .p(px(12.0))
                    .rounded(px(10.0))
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.border)
                    .flex()
                    .justify_between()
                    .child(div().text_color(p.text).child(SharedString::from(format!(
                        "{} • {}",
                        r.title, r.channel_name
                    ))))
                    .when(this.secondary.dvr_stale(r), |el| {
                        el.child(badge_pill("STALE", p.elevated, p.warning))
                    })
                    .child(badge_pill(r.status.clone(), p.elevated, p.text_muted))
                    .into_any_element()
            })
            .collect();
        page = page.child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(px(17.0))
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(p.text)
                        .child("DVR Recordings"),
                )
                .children(recs),
        );
    }

    super::scroll_page(this, "livetv-scroll", page, p, cx)
}

pub fn render_downloads(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    let mut page = div()
        .w_full()
        .p(px(super::PAGE_INSET))
        .pt(px(super::PAGE_TOP_PADDING))
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(super::page_title("Downloads", p))
                .child(icon_only_button(
                    "refresh-downloads",
                    "icons/refresh-cw.svg",
                    p,
                    |app, _, cx| app.load_downloads(cx),
                    cx,
                )),
        );

    if let Some(error) = &this.secondary.download_error {
        page = page.child(
            div()
                .flex()
                .gap_3()
                .items_center()
                .text_color(p.text)
                .child(SharedString::from(error.clone()))
                .child(secondary_button(
                    "retry-downloads",
                    "Retry",
                    p,
                    |app, _, cx| app.load_downloads(cx),
                    cx,
                )),
        );
    }
    if this.secondary.downloads.is_empty() && this.secondary.download_error.is_none() {
        page = page.child(
            div()
                .p(px(36.0))
                .rounded(px(12.0))
                .bg(p.surface)
                .text_color(p.text_muted)
                .child("No offline downloads yet. Open any movie or episode and click Download."),
        );
    } else {
        let rows: Vec<AnyElement> = this
            .secondary
            .downloads
            .iter()
            .map(|d| {
                let did = d.id.clone();
                let artwork = d.thumb_url.as_deref().map(|url| {
                    this.images
                        .visible_image(url, 256, this.tokio.clone(), 10.0)
                });
                let pct = (d.progress * 100.0).clamp(0.0, 100.0);
                div()
                    .p(px(14.0))
                    .rounded(px(12.0))
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .w(px(72.0))
                            .h(px(108.0))
                            .flex_none()
                            .rounded(px(8.0))
                            .overflow_hidden()
                            .bg(p.bg)
                            .child(match artwork {
                                Some(image) => image,
                                None => div()
                                    .size_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(super::icon_svg("icons/film.svg", 20.0, p.text_subtle))
                                    .into_any_element(),
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child(SharedString::from(d.title.clone())),
                            )
                            .when_some(
                                this.secondary.download_removal_errors.get(&d.id),
                                |el, error| {
                                    el.child(
                                        div()
                                            .text_color(p.text_muted)
                                            .child(SharedString::from(error.clone())),
                                    )
                                },
                            )
                            .child(div().text_size(px(12.0)).text_color(p.text_muted).child(
                                SharedString::from(format!("{:?} • {:.0}%", d.status, pct)),
                            )),
                    )
                    .when(d.status == cinlum_core::DownloadStatus::Completed, |el| {
                        let id = d.id.clone();
                        el.child(super::primary_icon_button(
                            SharedString::from(format!("play-dl-{id}")),
                            Some("icons/play.svg"),
                            "Play",
                            p,
                            move |app, window, cx| app.play_download(&id, window, cx),
                            cx,
                        ))
                    })
                    .child(danger_icon_button(
                        SharedString::from(format!("del-dl-{}", d.id)),
                        Some("icons/trash.svg"),
                        "Remove",
                        p,
                        move |app, _, cx| app.delete_download(did.clone(), cx),
                        cx,
                    ))
                    .into_any_element()
            })
            .collect();
        page = page.child(div().flex().flex_col().gap(px(10.0)).children(rows));
    }

    super::scroll_page(this, "downloads-scroll", page, p, cx)
}
