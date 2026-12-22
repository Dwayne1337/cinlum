use gpui::{AnyElement, Context, SharedString, div, prelude::*, px, rgba};

use crate::app::CinlumApp;
use crate::library_cache::title_letter;
use crate::theme::Palette;
use crate::views::{
    ActionControl, icon_only_button, icon_svg, poster_card, primary_icon_button, retry_banner,
    secondary_icon_button,
};

const ALPHABET: &[&str] = &[
    "•", "#", "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q",
    "R", "S", "T", "U", "V", "W", "X", "Y", "Z",
];

fn rail_state(letter: &str, filter: Option<&str>, visible: Option<&str>) -> (bool, bool) {
    (filter.unwrap_or("•") == letter, visible == Some(letter))
}

#[test]
fn clearing_filter_keeps_scroll_marker_without_selecting_d() {
    assert_eq!(rail_state("D", Some("D"), Some("D")), (true, true));
    assert_eq!(rail_state("D", None, Some("D")), (false, true));
    assert_eq!(rail_state("•", None, Some("D")), (true, false));
}

pub fn render_library(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    let lv = &this.library_view;

    let sort_label = match lv.sort_by.as_str() {
        "addedAt" => "Added",
        "year" => "Year",
        "rating" => "Rating",
        _ => "Title",
    };

    let visible_letter = visible_library_letter(this);
    // A cached view can have a server warning before its first item refresh.
    // Once fresh items arrive, an old Home failure no longer applies here.
    let warning = lv.error.as_ref().or(lv.refresh_error.as_ref()).or_else(|| {
        if !lv.from_cache || lv.is_refreshing {
            return None;
        }
        this.server_statuses
            .iter()
            .find(|status| status.server_id == lv.server_id)
            .and_then(|status| status.error.as_ref())
    });

    let letter_pills: Vec<AnyElement> = ALPHABET
        .iter()
        .map(|&ch| {
            let is_all = ch == "•";
            let (is_active, is_visible) =
                rail_state(ch, lv.letter.as_deref(), visible_letter.as_deref());
            let target = if is_all { None } else { Some(ch.to_string()) };
            div()
                .id(SharedString::from(format!("az-{ch}")))
                .w(px(24.0))
                .h(px(20.0))
                .min_h(px(16.0))
                .flex_initial()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(if is_active {
                    p.accent
                } else {
                    rgba(0x00000000)
                })
                .hover(|s| if is_active { s } else { s.bg(p.surface_hover) })
                .text_size(px(11.0))
                .font_weight(if is_active {
                    gpui::FontWeight::BOLD
                } else {
                    gpui::FontWeight::MEDIUM
                })
                .text_color(if is_active {
                    p.accent_text
                } else {
                    p.text_muted
                })
                .relative()
                .when(is_visible, |el| {
                    el.child(
                        div()
                            .absolute()
                            .left(px(-5.))
                            .w(px(3.))
                            .h(px(12.))
                            .rounded_full()
                            .bg(p.accent),
                    )
                })
                .child(ch)
                .on_activate(
                    crate::theme::focus_ring(p, is_active),
                    cx,
                    move |app, _, cx| {
                        app.set_library_letter(target.clone(), cx);
                    },
                )
                .into_any_element()
        })
        .collect();

    div()
        .size_full()
        .flex()
        .flex_col()
        // Header bar
        .child(
            div()
                .w_full()
                .flex_none()
                .px(px(super::PAGE_INSET))
                .pt(px(super::PAGE_TOP_PADDING))
                .pb(px(18.0))
                .border_b_1()
                .border_color(p.border)
                .flex()
                .items_center()
                .justify_between()
                .when(!lv.folder_path.is_empty(), |row| {
                    row.child(secondary_icon_button(
                        "lib-parent",
                        Some("icons/chevron-left.svg"),
                        "Back",
                        p,
                        |app, _, cx| app.navigate_back(cx),
                        cx,
                    ))
                })
                .flex_wrap()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(super::page_title(SharedString::from(lv.title.clone()), p))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(p.text_muted)
                                .child(SharedString::from(library_count_label(lv))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(secondary_icon_button(
                            "lib-sort-cycle",
                            Some("icons/sliders.svg"),
                            format!("Sort: {sort_label}"),
                            p,
                            |app, _, cx| app.cycle_library_sort(cx),
                            cx,
                        ))
                        .child(icon_only_button(
                            "lib-sort-dir",
                            if lv.sort_desc {
                                "icons/chevron-down.svg"
                            } else {
                                "icons/chevron-up.svg"
                            },
                            p,
                            |app, _, cx| app.toggle_library_sort_dir(cx),
                            cx,
                        ))
                        .child(toggle_chip(
                            "lib-unwatched",
                            "Unwatched",
                            lv.unwatched_only,
                            p,
                            |app, _, cx| app.toggle_library_unwatched(cx),
                            cx,
                        ))
                        .child(toggle_chip(
                            "lib-collections",
                            "Collections",
                            lv.collections_mode,
                            p,
                            |app, _, cx| app.toggle_library_collections(cx),
                            cx,
                        ))
                        .child(toggle_chip(
                            "lib-folders",
                            "Folders",
                            lv.folder_mode,
                            p,
                            |app, _, cx| app.toggle_library_folders(cx),
                            cx,
                        ))
                        // Reserve this width so refresh results cannot move the header or grid.
                        .child(div().w(px(136.0)).flex_none().child(secondary_icon_button(
                            "lib-refresh",
                            Some("icons/refresh-cw.svg"),
                            if this.pending_library_snapshot.is_some() {
                                "Show updates"
                            } else if lv.is_refreshing {
                                "Updating…"
                            } else if lv.refresh_error.is_some() {
                                "Retry update"
                            } else {
                                "Refresh"
                            },
                            p,
                            |app, _, cx| {
                                if app.pending_library_snapshot.is_some() {
                                    app.apply_library_update(cx);
                                } else {
                                    app.refresh_library(cx);
                                }
                            },
                            cx,
                        )))
                        .child(primary_icon_button(
                            "lib-shuffle",
                            Some("icons/shuffle.svg"),
                            "Shuffle",
                            p,
                            |app, window, cx| app.shuffle_library_selection(window, cx),
                            cx,
                        )),
                ),
        )
        // Main grid + dedicated A-Z right rail
        .child(
            div()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .flex()
                .child(
                    div()
                        .id("library-grid-scroll")
                        .flex_1()
                        .min_w(px(0.0))
                        .h_full()
                        .p(px(24.0))
                        .flex()
                        .flex_col()
                        .gap(px(18.0))
                        .when_some(warning, |el, err| {
                            el.child(retry_banner(
                                format!("Could not refresh {}: {err}", lv.title),
                                if lv.has_snapshot {
                                    CinlumApp::refresh_library
                                } else {
                                    CinlumApp::reload_library
                                },
                                p,
                                cx,
                            ))
                        })
                        .when(lv.is_loading && lv.items.is_empty(), |el| {
                            el.child(
                                div()
                                    .py(px(64.0))
                                    .w_full()
                                    .flex()
                                    .justify_center()
                                    .items_center()
                                    .gap_2()
                                    .text_color(p.text_muted)
                                    .child(velorra::Spinner::new())
                                    .child("Loading library…"),
                            )
                        })
                        .when(
                            !lv.is_loading && lv.items.is_empty() && lv.error.is_none(),
                            |el| {
                                el.child(
                                    div()
                                        .py(px(64.0))
                                        .w_full()
                                        .flex()
                                        .justify_center()
                                        .text_color(p.text_muted)
                                        .child("No items match the current filter."),
                                )
                            },
                        )
                        // Measure the empty grid while metadata loads so its final
                        // column count is ready before the first posters appear.
                        .child(div().flex_1().min_h(px(0.0)).w_full().child(
                            velorra::virtual_grid(
                                "library-grid",
                                lv.items.len(),
                                &this.library_grid,
                                crate::library_artwork::GRID_CARD_WIDTH,
                                299.0,
                                16.0,
                                cx,
                                move |app, index, _, cx| {
                                    poster_card(
                                        app,
                                        &app.library_view.items[index],
                                        "lib-grid",
                                        crate::library_artwork::GRID_CARD_WIDTH,
                                        p,
                                        cx,
                                    )
                                },
                            ),
                        )),
                )
                .child(if !lv.items.is_empty() {
                    velorra::vertical_scrollbar(
                        "library-scrollbar",
                        &this.library_scroll,
                        &this.library_scrollbar,
                        p,
                        cx,
                    )
                } else {
                    // Reserve the track width while loading without showing a
                    // thumb based on the previous library's dimensions.
                    div().w(px(14.0)).h_full().flex_none().into_any_element()
                })
                .when(
                    !lv.collections_mode && !lv.folder_mode && lv.sort_by == "title",
                    |el| {
                        el.child(
                            div()
                                .id("library-letter-rail")
                                .w(px(40.0))
                                .min_w(px(40.0))
                                .max_w(px(40.0))
                                .flex_none()
                                .h_full()
                                .py(px(12.0))
                                .border_l_1()
                                .border_color(p.border)
                                .bg(p.bg)
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(1.5))
                                .overflow_y_scroll()
                                // Center short lists without pushing the first letter
                                // above the scroll origin when the header wraps.
                                .child(div().flex_1())
                                .children(letter_pills)
                                .child(div().flex_1()),
                        )
                    },
                ),
        )
        .into_any_element()
}

/// Keep the current scroll position separate from the server-side letter filter.
pub fn visible_library_letter(this: &CinlumApp) -> Option<String> {
    let lv = &this.library_view;
    if lv.sort_by != "title" || lv.collections_mode || lv.folder_mode {
        return None;
    }
    let index = active_library_item_index(this);
    lv.items
        .get(index)
        .map(|item| title_letter(&item.title, item.sort_title.as_deref()))
}

/// Follow the edge where new titles enter while scrolling. A mixed-letter row
/// switches immediately when any title in the new section becomes visible.
pub fn active_library_item_index(this: &CinlumApp) -> usize {
    let range = this
        .library_grid
        .visible_range(crate::library_artwork::GRID_CARD_WIDTH, 16.0);
    entering_item_index(range, this.library_scroll_forward)
}

fn entering_item_index(visible: std::ops::Range<usize>, forward: bool) -> usize {
    if forward {
        visible.end.saturating_sub(1)
    } else {
        visible.start
    }
}

pub fn library_count_label(lv: &crate::state::LibraryViewState) -> String {
    let count = if lv.is_loading {
        "Loading…".into()
    } else {
        format!("{} items", lv.items.len())
    };
    match &lv.letter {
        Some(letter) => format!("{count} · Letter {letter}"),
        None => count,
    }
}

pub fn render_playlists(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    let cards: Vec<AnyElement> = this
        .secondary
        .playlists
        .iter()
        .map(|it| poster_card(this, it, "pl", 160.0, p, cx))
        .collect();

    let page = div()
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
                .child(super::page_title("Playlists", p))
                .child(icon_only_button(
                    "refresh-playlists",
                    "icons/refresh-cw.svg",
                    p,
                    |app, _, cx| app.load_playlists(cx),
                    cx,
                )),
        )
        .when(!this.video_queue.entries().is_empty(), |el| {
            el.child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .p_3()
                    .gap_2()
                    .bg(p.surface)
                    .rounded_lg()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div().font_weight(gpui::FontWeight::SEMIBOLD).child(format!(
                                    "Up Next · {}",
                                    this.video_queue.entries().len()
                                )),
                            )
                            .child(secondary_icon_button(
                                "clear-queue",
                                Some("icons/x.svg"),
                                "Clear",
                                p,
                                |app, _, cx| {
                                    app.video_queue.clear();
                                    cx.notify()
                                },
                                cx,
                            )),
                    )
                    .children(this.video_queue.entries().iter().map(|entry| {
                        let id = entry.id;
                        let item = &entry.item;
                        div()
                            .flex_none()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .id(SharedString::from(format!("queued-{id}")))
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .gap_2()
                                    .items_center()
                                    .rounded_md()
                                    .p_2()
                                    .cursor_pointer()
                                    .hover(|d| d.bg(p.surface_hover))
                                    .child(icon_svg("icons/play.svg", 16., p.accent))
                                    .when(entry.failed, |el| {
                                        el.child(
                                            div().text_sm().text_color(p.warning).child("Retry"),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child(SharedString::from(item.title.clone())),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(p.text_muted)
                                            .child(SharedString::from(item.server_name.clone())),
                                    )
                                    .on_activate(p.text, cx, move |app, window, cx| {
                                        app.play_queued(id, false, window, cx);
                                    }),
                            )
                            .child(icon_only_button(
                                SharedString::from(format!("unqueue-{id}")),
                                "icons/x.svg",
                                p,
                                move |app, _, cx| {
                                    app.video_queue.remove(id);
                                    cx.notify()
                                },
                                cx,
                            ))
                    })),
            )
        })
        .when_some(this.secondary.playlist_refresh.error.clone(), |el, err| {
            el.child(div().text_color(p.warning).child(format!(
                "Could not refresh playlists. Try Refresh again. {err}"
            )))
        })
        .when(this.secondary.playlist_refresh.loading(), |el| {
            el.child(div().text_color(p.text_muted).child("Loading playlists…"))
        })
        .child(
            if cards.is_empty()
                && !this.secondary.playlist_refresh.loading()
                && this.secondary.playlist_refresh.error.is_none()
            {
                div()
                    .p(px(40.0))
                    .rounded(px(14.0))
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.border)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(icon_svg("icons/list-music.svg", 28.0, p.text_subtle))
                    .child(
                        div()
                            .text_color(p.text_muted)
                            .child("No playlists found on your connected servers."),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(16.0))
                    .children(cards)
                    .into_any_element()
            },
        );
    super::scroll_page(this, "playlists-scroll", page, p, cx)
}

pub(super) fn toggle_chip(
    id: &'static str,
    label: &'static str,
    active: bool,
    p: Palette,
    on_click: impl Fn(&mut CinlumApp, &mut gpui::Window, &mut Context<CinlumApp>) + 'static,
    cx: &mut Context<CinlumApp>,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(34.0))
        .px(px(12.0))
        .rounded(px(9.0))
        .cursor_pointer()
        .bg(if active { p.accent } else { p.surface })
        .hover(|s| if active { s } else { s.bg(p.surface_hover) })
        .border_1()
        .border_color(if active { p.accent } else { p.border_strong })
        .flex()
        .items_center()
        .text_size(px(12.5))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(if active { p.accent_text } else { p.text })
        .child(label)
        .on_activate(crate::theme::focus_ring(p, active), cx, on_click)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_letter_uses_server_sort_title_with_display_title_fallback() {
        assert_eq!(title_letter("The Decameron", Some("Decameron")), "D");
        assert_eq!(title_letter("Die Falle", None), "D");
        assert_eq!(title_letter("  dexter", Some("")), "D");
        assert_eq!(title_letter("3 Body Problem", None), "#");
        assert_eq!(title_letter("", None), "#");
    }

    #[test]
    fn current_letter_follows_newly_entering_titles_in_both_directions() {
        assert_eq!(entering_item_index(0..12, true), 11);
        assert_eq!(entering_item_index(6..18, true), 17);
        assert_eq!(entering_item_index(6..18, false), 6);
        assert_eq!(entering_item_index(0..0, true), 0);
    }

    #[test]
    fn count_label_reports_complete_snapshot_without_partial_load_counts() {
        let mut state = crate::state::LibraryViewState {
            total_count: Some(1600),
            ..crate::state::LibraryViewState::default()
        };
        assert_eq!(library_count_label(&state), "0 items");
        state.letter = Some("D".into());
        assert_eq!(library_count_label(&state), "0 items · Letter D");
    }
}
