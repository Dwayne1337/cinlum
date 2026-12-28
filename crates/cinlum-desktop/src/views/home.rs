use std::time::Duration;

use gpui::{AnyElement, Context, TimedTransformation, div, prelude::*, px, svg};

use crate::app::CinlumApp;
use crate::state::visible_home_hubs;
use crate::theme::Palette;
use crate::views::{
    horizontal_media_row, icon_only_button, icon_svg, primary_icon_button, retry_banner,
};

const REFRESH_TURN: Duration = Duration::from_millis(700);

fn refreshing(refresh: &crate::state::Refresh, feedback: bool) -> bool {
    refresh.loading() || feedback
}

fn refresh_home(app: &mut CinlumApp, cx: &mut Context<CinlumApp>) {
    if refreshing(&app.home_refresh, app.home_refresh_feedback) {
        return;
    }
    // Give fast responses one visible turn without delaying the new rows.
    app.home_refresh_feedback = true;
    app.refresh_all(cx);
    cx.spawn(async move |weak, cx| {
        cx.background_executor().timer(REFRESH_TURN).await;
        let _ = weak.update(cx, |app, cx| {
            app.home_refresh_feedback = false;
            cx.notify();
        });
    })
    .detach();
}

fn refresh_button(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    let icon = "icons/refresh-cw.svg";
    if refreshing(&this.home_refresh, this.home_refresh_feedback) {
        return div()
            .size(px(34.0))
            .flex_none()
            .rounded(px(9.0))
            .bg(p.accent_soft())
            .flex()
            .items_center()
            .justify_center()
            .child(
                svg()
                    .path(icon)
                    .size(px(15.0))
                    .text_color(p.accent)
                    .with_timed_transformation(TimedTransformation::rotation(
                        REFRESH_TURN,
                        Default::default(),
                    )),
            )
            .into_any_element();
    }
    icon_only_button(
        "refresh-home-btn",
        icon,
        p,
        |app, _, cx| refresh_home(app, cx),
        cx,
    )
    .into_any_element()
}

#[test]
fn refresh_feedback_covers_fast_responses_and_waits_for_slow_servers() {
    let mut refresh = crate::state::Refresh::default();
    let request = refresh.start(2);
    assert!(refreshing(&refresh, true));
    assert!(refresh.finish(request));
    assert!(refreshing(&refresh, false));
    assert!(refresh.finish(request));
    assert!(refreshing(&refresh, true));
    assert!(!refreshing(&refresh, false));
}

#[derive(Debug, PartialEq, Eq)]
enum HomeFeedback {
    Loading,
    Retry,
    Idle,
}

fn home_feedback(refresh: &crate::state::Refresh, feedback: bool, failed: bool) -> HomeFeedback {
    if refreshing(refresh, feedback) {
        HomeFeedback::Loading
    } else if failed {
        HomeFeedback::Retry
    } else {
        HomeFeedback::Idle
    }
}

#[test]
fn failed_refresh_keeps_home_content_until_the_retry_banner_is_visible() {
    let mut refresh = crate::state::Refresh::default();
    let request = refresh.start(1);
    assert!(refresh.finish(request));
    assert_eq!(home_feedback(&refresh, true, true), HomeFeedback::Loading);
    assert_eq!(home_feedback(&refresh, false, true), HomeFeedback::Retry);
}

#[test]
fn partial_home_failure_keeps_loading_until_the_last_server_finishes() {
    let mut refresh = crate::state::Refresh::default();
    let request = refresh.start(2);
    assert!(refresh.finish(request));
    assert_eq!(home_feedback(&refresh, false, true), HomeFeedback::Loading);
    assert!(refresh.finish(request));
    assert_eq!(home_feedback(&refresh, false, true), HomeFeedback::Retry);
    assert_eq!(home_feedback(&refresh, false, false), HomeFeedback::Idle);
}

pub fn render_home(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    let content = home_content(this, p, cx);
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(super::axis_scroll_area(
            "home-scroll",
            &this.home_scroll,
            &this.home_scrollbar,
            content,
            p,
            cx,
        ))
        .into_any_element()
}

fn home_content(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    let hubs = visible_home_hubs(&this.all_hubs, &this.settings);
    let mut content = div()
        .w_full()
        .px(px(super::PAGE_INSET))
        .pt(px(super::PAGE_TOP_PADDING))
        .pb(px(36.0))
        .flex()
        .flex_col()
        .gap(px(24.0));

    content = content.child(
        div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .child(super::page_title("Home", p))
            .child(refresh_button(this, p, cx)),
    );

    let errors = this
        .server_statuses
        .iter()
        .filter_map(|s| {
            s.error
                .as_ref()
                .map(|error| format!("{} ({error})", s.server_name))
        })
        .chain(this.home_refresh.error.iter().cloned())
        .collect::<Vec<_>>();
    let feedback = home_feedback(
        &this.home_refresh,
        this.home_refresh_feedback,
        !errors.is_empty(),
    );
    if feedback == HomeFeedback::Retry {
        content = content.child(retry_banner(
            format!("Could not refresh Home: {}", errors.join(" • ")),
            refresh_home,
            p,
            cx,
        ));
    }

    if this.servers.is_empty() {
        return content.child(empty_connect_card(p, cx)).into_any_element();
    }

    if hubs.is_empty() {
        let hidden = !crate::state::ordered_home_hubs(&this.all_hubs, &this.settings).is_empty();
        if feedback == HomeFeedback::Retry && !hidden {
            return content.into_any_element();
        }
        let loading = feedback == HomeFeedback::Loading;
        content = content.child(
            div()
                .w_full()
                .p(px(44.0))
                .rounded(px(14.0))
                .bg(p.surface)
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .child(icon_svg("icons/home.svg", 28.0, p.text_subtle))
                .child(
                    div()
                        .text_size(px(16.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child(if loading {
                            "Loading your libraries..."
                        } else if hidden {
                            "No Home Sections Visible"
                        } else {
                            "No items in your home libraries yet"
                        }),
                )
                .when(hidden && !loading, |el| {
                    el.child(
                        div()
                            .text_size(px(13.0))
                            .text_color(p.text_muted)
                            .child("Choose your Home sections in Settings → Layout."),
                    )
                }),
        );
    } else {
        for hub in &hubs {
            content = content.child(horizontal_media_row(
                this,
                &format!("home-{}", hub.id),
                &hub.title,
                &hub.items,
                p,
                cx,
            ));
        }
    }

    content.into_any_element()
}

fn empty_connect_card(p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    div()
        .w_full()
        .p(px(52.0))
        .rounded(px(18.0))
        .bg(p.surface)
        .flex()
        .flex_col()
        .items_center()
        .gap(px(14.0))
        .child(
            div()
                .w(px(56.0))
                .h(px(56.0))
                .rounded(px(16.0))
                .bg(p.accent_soft())
                .flex()
                .items_center()
                .justify_center()
                .child(icon_svg("icons/cinlum.svg", 26.0, p.accent)),
        )
        .child(
            div()
                .text_size(px(22.0))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(p.text)
                .child("Welcome to Cinlum"),
        )
        .child(
            div()
                .max_w(px(460.0))
                .text_center()
                .text_size(px(13.5))
                .text_color(p.text_muted)
                .child("Connect your Plex, Jellyfin, or Emby server to stream 4K HDR, Dolby Vision, Anime, Live TV, and Watch Together natively."),
        )
        .child(primary_icon_button(
            "welcome-connect-btn",
            Some("icons/plus.svg"),
            "Connect Media Server",
            p,
            |app, _, cx| {
                app.open_add_server(cx);
            },
            cx,
        ))
        .into_any_element()
}
