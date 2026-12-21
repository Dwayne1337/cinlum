#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(all(target_os = "macos", not(target_arch = "aarch64")))]
compile_error!("Cinlum for macOS requires Apple silicon (arm64).");

mod app;
mod assets;
mod build_info;
mod companion;
mod library_artwork;
mod library_cache;
mod lifecycle;
mod links;
mod mpv;
#[cfg(target_os = "macos")]
mod mpv_gl;
#[cfg(target_os = "macos")]
mod mpv_surface;
mod playback;
mod player_actions;
mod state;
mod theme;
mod updates;
mod views;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};

use cinlum_core::CinlumEngine;
use gpui::{App, KeyBinding, Menu, MenuItem, SystemMenuType, actions};

use crate::lifecycle::DesktopWindows;

actions!(
    cinlum,
    [
        Quit,
        NavigateHome,
        NavigateDiscover,
        NavigateSearch,
        NavigateAdmin,
        NavigateSettings
    ]
);

static PENDING_DEEP_LINKS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();

pub fn push_deep_link(url: String) {
    PENDING_DEEP_LINKS
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap()
        .push(url);
}

pub fn drain_deep_links() -> Vec<String> {
    PENDING_DEEP_LINKS
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap()
        .drain(..)
        .collect()
}

fn user_data_dir(path: Option<PathBuf>) -> Option<PathBuf> {
    path.filter(|path| path.is_absolute())
}

#[test]
fn missing_user_data_dir_has_no_shared_fallback() {
    assert_eq!(user_data_dir(None), None);
    assert_eq!(user_data_dir(Some("relative".into())), None);
    let absolute = std::env::current_dir().unwrap();
    assert_eq!(user_data_dir(Some(absolute.clone())), Some(absolute));
}

pub fn resolve_data_dir() -> Option<PathBuf> {
    if let Some(override_dir) = std::env::var_os("CINLUM_DATA_DIR")
        && !override_dir.to_str().is_some_and(|s| s.trim().is_empty())
    {
        return Some(PathBuf::from(override_dir));
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = user_data_dir(std::env::var_os("HOME").map(PathBuf::from)) {
            let support = home.join("Library/Application Support");
            return Some(cinlum_core::storage::apple_data_directory(&support));
        }
    }
    user_data_dir(
        directories::ProjectDirs::from("com", "cinlum", "Cinlum")
            .map(|proj| proj.data_local_dir().to_path_buf()),
    )
}

fn cinlum_link(raw: &str) -> Option<reqwest::Url> {
    let url = reqwest::Url::parse(raw).ok()?;
    (url.scheme() == "cinlum").then_some(url)
}

#[test]
fn launcher_accepts_mixed_case_schemes_and_preserves_arguments() {
    let url = cinlum_link("CINLUM://play/Path?server=PlEx&id=AbC").unwrap();
    assert_eq!(url.as_str(), "cinlum://play/Path?server=PlEx&id=AbC");
    assert!(cinlum_link("https://stop").is_none());
    assert_ne!(
        cinlum_link("cinlum://stopping").unwrap().host_str(),
        Some("stop")
    );
}

fn main() {
    velopack::VelopackApp::build()
        .set_auto_apply_on_startup(false)
        .run();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.iter().any(|arg| arg == "--version") {
        build_info::print(args.iter().any(|arg| arg == "--json"));
        return;
    }
    // Capture any `cinlum://...` passed on the CLI
    for arg in args {
        if let Ok(arg) = arg.into_string()
            && cinlum_link(&arg).is_some()
        {
            push_deep_link(arg);
        }
    }

    // Background launches allow native visual checks without changing the user's focus
    // (only compiled when the opt-in `debug-bridge` feature is enabled).
    #[cfg(feature = "debug-bridge")]
    let background = velorra::is_background_launch();
    #[cfg(not(feature = "debug-bridge"))]
    let background = false;

    let tokio_rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("failed to initialize tokio runtime"),
    );

    let Some(data_dir) = resolve_data_dir() else {
        eprintln!(
            "Cinlum could not find a per-user data directory. Set CINLUM_DATA_DIR to a private directory."
        );
        std::process::exit(1);
    };
    let Some(directory) = data_dir.to_str() else {
        eprintln!("Cinlum requires a UTF-8 data directory. Check CINLUM_DATA_DIR.");
        std::process::exit(1);
    };
    let _ = std::fs::create_dir_all(&data_dir);
    let engine =
        CinlumEngine::new(directory.to_owned()).expect("failed to initialize CinlumEngine");
    let image_cache = velorra::ImageCache::new(data_dir.join("image_cache"));
    let artwork_engine = engine.clone();
    image_cache.set_fallback_resolver(move |url| {
        let engine = artwork_engine.clone();
        async move { engine.resolve_image_fallback(url).await.ok().flatten() }
    });

    let windows = DesktopWindows::new(engine, image_cache, tokio_rt.handle().clone());
    let platform = gpui_platform::current_platform(false);
    let app =
        gpui::Application::with_platform(platform.clone()).with_assets(assets::cinlum_assets());
    let url_context: Rc<RefCell<Option<gpui::AsyncApp>>> = Rc::new(RefCell::new(None));
    let url_windows = windows.clone();
    let urls_cx = Rc::clone(&url_context);
    app.on_open_urls(move |urls| {
        for url in urls {
            push_deep_link(url);
        }
        // Restore the main window when opening a URL in an already running instance.
        if let Some(cx) = urls_cx.borrow().clone() {
            cx.update(|cx| {
                url_windows.show(!background, cx);
            });
        }
    });
    let reopen_windows = windows.clone();
    app.on_reopen(move |cx| {
        reopen_windows.show(!background, cx);
    });

    app.run(move |cx: &mut App| {
        cx.set_global(lifecycle::PlayerCursor(platform));
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        theme::register_inter(cx);

        *url_context.borrow_mut() = Some(cx.to_async());
        if !background {
            cx.activate(true);
        }

        cx.on_action(|_: &Quit, cx| {
            cx.quit();
        });

        let settings_windows = windows.clone();
        cx.on_action(move |_: &NavigateSettings, cx| {
            let opening = settings_windows.open(false, cx);
            cx.spawn(async move |cx| {
                if let Ok(handle) = opening.await {
                    let _ = handle.update(cx, |app, window, cx| {
                        window.focus(&app.focus_handle, cx);
                        app.navigate(crate::state::Destination::Settings, cx);
                    });
                }
            })
            .detach();
        });

        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("ctrl-q", Quit, None),
            KeyBinding::new("cmd-,", NavigateSettings, None),
            KeyBinding::new("ctrl-,", NavigateSettings, None),
        ]);

        cx.set_menus(vec![Menu {
            name: "Cinlum".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Settings…", NavigateSettings),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Quit Cinlum", Quit),
            ],
        }]);

        #[cfg(feature = "debug-bridge")]
        let startup_opens = std::env::var("CINLUM_DEBUG_STARTUP_OPENS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(1)
            .clamp(1, 8);
        #[cfg(not(feature = "debug-bridge"))]
        let startup_opens = 1;
        for _ in 0..startup_opens {
            windows.show(!background, cx);
        }
        #[cfg(feature = "debug-bridge")]
        attach_debug_bridge(cx);
    });
}

#[cfg(feature = "debug-bridge")]
fn attach_debug_bridge(cx: &mut App) {
    use gpui::{point, px};
    use serde_json::{Value, json};

    velorra::attach_debug_bridge(
        cx,
        velorra::DebugHooks::<app::CinlumApp>::new()
            .on_state(|app, window, cx| {
                let playback = app.active_video.as_ref().map(|video| json!({
                        "item_id": video.item.id,
                        "server_id": video.item.server_id,
                        "next_item_id": video.session.next_item.as_ref().map(|i| &i.id),
                        "renderer": video.player.as_ref().map(|p| Arc::as_ptr(p) as usize),
                        "native_stream_matches": video.player.as_ref().is_some_and(|p|
                            p.get_string("path").as_deref() == Some(video.session.stream_url.as_str())),
                        "transitioning": video.transitioning,
                        "has_frame": video.has_frame(),
                        "menu_trigger": video.menu_trigger,
                        "show_controls": video.show_controls,
                        "seek_preview_ms": video.seek_preview_ms,
                        "menu_open": video.panel.is_some() || video.show_audio_menu || video.show_sub_menu || video.show_chapters_menu,
                        "volume_bounds": video.volume_bounds.lock().unwrap().map(|b| [
                            f32::from(b.origin.x), f32::from(b.origin.y),
                            f32::from(b.size.width), f32::from(b.size.height),
                        ]),
                        "volume_dragging": video.volume_dragging,
                        "mpv_volume": video.player.as_ref().and_then(|p| p.get_double("volume")),
                        "mpv_muted": video.player.as_ref().and_then(|p| p.get_flag("mute")),
                        "timeline_bounds": video.scrub_bounds.lock().unwrap().map(|b| [
                            f32::from(b.origin.x), f32::from(b.origin.y),
                            f32::from(b.size.width), f32::from(b.size.height),
                        ]),
                        "position_ms": video.current_time_ms,
                        "confirmed_position_ms": video.player.as_ref()
                            .filter(|_| !video.transitioning && video.error.is_none())
                            .and_then(|player| player.confirmed_position_ms()),
                        "is_playing": video.is_playing, "is_buffering": video.is_buffering,
                        "zoom": video.zoom, "fit": format!("{:?}", video.fit_mode),
                        "speed": video.speed, "volume": video.volume,
                        "audio_delay_ms": video.audio_delay_ms,
                        "subtitle_delay_ms": video.subtitle_delay_ms,
                        "subtitle_position": video.subtitle_position,
                        "error": video.error,
                    }));
                json!({
                    "selection": format!("{:?}", app.selection),
                    "settings_tab": format!("{:?}", app.settings_tab),
                    "theme_mode": format!("{:?}", app.settings.theme_mode),
                    "modal": app.modal.as_ref().map(|m| format!("{m:?}")),
                    "deferred_plex_metadata": app.has_deferred_plex_metadata(),
                    "profile_id": app.active_profile.as_ref().map(|p| &p.id),
                    "server_count": app.servers.len(),
                    "library_count": app.libraries.len(),
                    "libraries": app.libraries.iter().map(|library| json!({
                        "server_id": library.server_id, "id": library.id, "title": library.title,
                    })).collect::<Vec<_>>(),
                    "library": {
                        "loaded": app.library_view.items.len(), "total": app.library_view.total_count,
                        "first_metadata_pending": app.library_view.items.get(0).is_some_and(|item| app.plex_metadata_pending(item)),
                        "cache_scope": app.library_cache_scope.as_ref().map(|scope| &scope.key),
                        "loading": app.library_view.is_loading,
                        "refreshing": app.library_view.is_refreshing,
                        "from_cache": app.library_view.from_cache,
                        "pending_update": app.pending_library_snapshot.is_some(),
                        "refresh_error": app.library_view.refresh_error,
                        "ready": !app.library_view.is_loading && app.library_view.error.is_none(),
                        "filter_letter": app.library_view.letter,
                        "visible_letter": views::library::visible_library_letter(app),
                        "columns": app.library_grid.columns(156.0, 16.0),
                        "first_visible": app.library_grid.first_visible_item(156.0, 16.0),
                        "visible_range": {
                            "start": app.library_grid.visible_range(156.0, 16.0).start,
                            "end": app.library_grid.visible_range(156.0, 16.0).end,
                        },
                        "scroll_forward": app.library_scroll_forward,
                        "active_title": app.library_view.items.get(views::library::active_library_item_index(app)).map(|item| &item.title),
                        "visible_items": app.library_grid.visible_range(156.0, 16.0).filter_map(|index| app.library_view.items.get(index)).map(|item| json!({
                            "title": item.title, "sort_title": item.sort_title,
                        })).collect::<Vec<_>>(),
                        "first_title": app.library_view.items.get(app.library_grid.first_visible_item(156.0, 16.0)).map(|item| &item.title),
                        "offset_y": f32::from(app.library_scroll.offset().y),
                        "max_offset_y": f32::from(app.library_scroll.max_offset().y),
                        "error": app.library_view.error,
                    },
                    "image_cache": app.images.debug_stats(),
                    "search": {
                        "sample_episodes": app.secondary.search_results.as_ref().map(|r| r.episodes.iter().take(6).map(|i| json!({"id":i.id,"server_id":i.server_id,"title":i.title})).collect::<Vec<_>>()),
                        "loading": app.secondary.search_loading,
                        "offset_y": f32::from(app.search_scroll.offset().y),
                        "max_offset_y": f32::from(app.search_scroll.max_offset().y),
                        "viewport_height": f32::from(app.search_scroll.bounds().size.height),
                        "counts": app.secondary.search_results.as_ref().map(|r| [r.movies.len(),r.shows.len(),r.episodes.len(),r.music.len(),r.people.len()]),
                    },
                    "detail": {
                        "title": app.detail_view.detail.as_ref().map(|d| &d.item.title),
                        "catalog_id": app.detail_view.catalog_key.as_ref()
                            .and_then(|key| app.catalog_views.get(key)).map(|view| &view.detail.item.id),
                        "loading": app.detail_view.is_loading,
                        "cast_count": app.detail_view.detail.as_ref().map(|d| d.cast.len()),
                        "version_menu_open": app.detail_view.version_menu_open,
                    },
                    "search_input": {
                        "value": app.search_input.read(cx).text(),
                        "selected_range": app.search_input.read(cx).selected_range(),
                        "focused": app.search_input.read(cx).focus_handle.is_focused(window),
                        "caret_visible": app.search_input.read(cx).caret_visible(),
                    },
                    "continue_watching": crate::state::visible_home_hubs(&app.all_hubs, &app.settings).iter()
                        .filter(|hub|crate::state::home_section_id(hub)==crate::state::HOME_CONTINUE_WATCHING_ID)
                        .flat_map(|hub|hub.items.iter()).take(6)
                        .map(|item|json!({"id":item.id,"server_id":item.server_id,"title":item.title})).collect::<Vec<_>>(),
                    "home_scroll": {
                        "y": f32::from(app.home_scroll.offset().y),
                        "max_y": f32::from(app.home_scroll.max_offset().y),
                        "rows": app.row_scrolls.borrow().iter().map(|(id, scroll)|
                            (id.clone(), f32::from(scroll.offset().x))).collect::<std::collections::BTreeMap<_,_>>(),
                    },
                    "hub_count": app.all_hubs.len(),
                    "hovered_media_card": app.hovered_media_card,
                    "media_menu": app.media_menu.as_ref().map(|menu| menu.debug_state(app)),
                    "queued_videos": app.video_queue.entries().len(),
                    "watchlist_filter": app.watchlist_filter,
                    "watch_together": app.secondary.wt_state,
                    "watch_together_name": app.wt_display_name_input.read(cx).text(),
                    "main_window_count": cx.windows().iter().filter(|w|w.downcast::<app::CinlumApp>().is_some()).count(),
                    "mpv_players": crate::mpv::MpvPlayer::debug_players(),
                    "has_active_audio": app.active_audio.is_some(),
                    "has_active_video": app.active_video.is_some(),
                    "has_mini_player": app.mini_player.is_some(),
                    "has_pip": app.pip_window.is_some(),
                    "playback_defaults": app.settings.playback_defaults,
                    "playback": playback,
                    "mini_player": app.mini_player.as_ref().map(|mini| json!({
                        "x": mini.bounds.x, "y": mini.bounds.y,
                        "width": mini.bounds.width, "height": mini.bounds.height(),
                    })),
                    "toast": app.toast,
                    "error_banner": app.visible_error(),
                })
            })
            .on_command(|action, cmd, app, window, cx| {
                match action {
                    // AppKit's synthetic NSEvent may report buttonNumber 0 even
                    // for rightMouseDown. Exercise GPUI's secondary button directly.
                    "secondary_click" => {
                        let position = point(
                            px(cmd["x"].as_f64().ok_or("Missing x")? as f32),
                            px(cmd["y"].as_f64().ok_or("Missing y")? as f32),
                        );
                        window.defer(cx, move |window, cx| {
                            let button = gpui::MouseButton::Right;
                            let modifiers = gpui::Modifiers::default();
                            window.dispatch_event(gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                                button, position, modifiers, click_count: 1, first_mouse: false,
                            }), cx);
                            window.dispatch_event(gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                                button, position, modifiers, click_count: 1,
                            }), cx);
                        });
                    }
                    "fixture_watchlist" => {
                        let items: Vec<cinlum_core::CatalogItem> = serde_json::from_value(cmd["items"].clone())
                            .map_err(|error| error.to_string())?;
                        app.secondary.explore_loaded = cmd["failed"] != true;
                        app.secondary.explore_error = (cmd["failed"] == true).then(|| "Fixture read failed".into());
                        for item in items {
                            app.secondary.update_watchlist(item);
                        }
                        if cmd["show"] == true {
                            app.selection = state::Destination::Explore;
                        }
                        cx.notify();
                    }
                    "fixture_server" => {
                        let server: cinlum_core::ServerConnection = serde_json::from_value(cmd.get("server").cloned().ok_or("Missing server")?).map_err(|e|e.to_string())?;
                        app.engine.add_manual_server(server).map_err(|e|e.to_string())?;
                        app.refresh_all(cx);
                    }
                    "fixture_disconnect" => {
                        let fixture = app.servers.iter().find(|s| {
                            s.id == "menu" && s.machine_id == "menu-fixture"
                                && s.base_url.starts_with("http://127.0.0.1:")
                        }).ok_or("Missing local menu fixture")?;
                        app.remove_server(fixture.id.clone(), cx);
                    }
                    "home" => app.navigate(state::Destination::Home, cx),
                    "discover" => {
                        app.search_input
                            .update(cx, |input, cx| input.set_value("", cx));
                        app.schedule_search(String::new(), false, cx);
                        app.navigate(state::Destination::Search, cx);
                    }
                    "explore" | "watchlist" => app.navigate(state::Destination::Explore, cx),
                    "playlists" => app.navigate(state::Destination::Playlists, cx),
                    "live_tv" => app.navigate(state::Destination::LiveTv, cx),
                    "downloads" => app.navigate(state::Destination::Downloads, cx),
                    "watch_together" => app.navigate(state::Destination::WatchTogether, cx),
                    "wt_join" => app.wt_join_room(Some(cmd.get("code").and_then(Value::as_str).unwrap_or("ABCDEF").into()), window, cx),
                    "wt_create" => app.wt_create_room(cx),
                    "wt_configure" => {
                        if let Some(relay) = cmd.get("relay").and_then(Value::as_str) {
                            app.settings.watch_together_relay_url = relay.into();
                            app.persist_settings(cx);
                        }
                        if let Some(name) = cmd.get("name").and_then(Value::as_str) {
                            app.wt_display_name_input.update(cx, |input, cx| input.set_value(name, cx));
                        }
                        if let Some(shared) = cmd.get("shared_control").and_then(Value::as_bool) {
                            app.wt_allow_everyone = shared;
                            if app.secondary.wt_state.as_ref().is_some_and(|room| room.is_connected) {
                                app.engine.wt_set_shared_control(shared);
                            }
                        }
                    }
                    "wt_leave" => {
                        app.leave_room(false,cx);
                    }
                    "wt_end" => {
                        app.leave_room(true,cx);
                    }
                    "admin" => {
                        let id = cmd.get("server_id").and_then(Value::as_str).ok_or("Missing server_id")?;
                        if !app.can_manage_server(id) { return Err("Controls unavailable".into()); }
                        app.navigate(state::Destination::ServerControls { server_id: id.into() }, cx);
                    }
                    "back" => app.navigate_back(cx),
                    "theme" => {
                        let mode = match cmd.get("mode").and_then(Value::as_str).unwrap_or("dark") {
                            "light" => cinlum_core::ThemeMode::Light,
                            "oled" => cinlum_core::ThemeMode::Oled,
                            "system" => cinlum_core::ThemeMode::System,
                            _ => cinlum_core::ThemeMode::Dark,
                        };
                        if let Some(accent) = cmd.get("accent").and_then(Value::as_str) {
                            if crate::theme::parse_hex_color(accent).is_none() { return Err("Invalid accent color".into()); }
                            app.settings.accent_hex = accent.into();
                        }
                        app.settings.theme_mode = mode;
                        app.persist_settings(cx);
                    }
                    "mini_player" => app.video_toggle_mini_player(window, cx),
                    "player_controls" => {
                        let visible = cmd.get("visible").and_then(Value::as_bool).unwrap_or(true);
                        if visible {
                            app.video_touch_hud(cx);
                        } else if let Some(v) = &mut app.active_video {
                            v.hide_controls();
                            v.last_interaction =
                                std::time::Instant::now() - std::time::Duration::from_secs(10);
                        }
                    }
                    "settings" => {
                        if let Some(tab) = cmd.get("tab").and_then(Value::as_str) {
                            app.settings_tab = match tab {
                                "layout" => state::SettingsTab::Layout,
                                "servers" => state::SettingsTab::Servers,
                                "playback" => state::SettingsTab::Playback,
                                "services" => state::SettingsTab::Services,
                                "hotkeys" | "shortcuts" => state::SettingsTab::Hotkeys,
                                "data" => state::SettingsTab::Data,
                                _ => state::SettingsTab::General,
                            };
                        }
                        app.navigate(state::Destination::Settings, cx);
                    }
                    "search" => {
                        let query = cmd
                            .get("query")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        app.navigate(state::Destination::Search, cx);
                        app.search_input
                            .update(cx, |input, cx| input.set_value(query.clone(), cx));
                        app.schedule_search(query, false, cx);
                    }
                    "detail" => {
                        let server_id = cmd
                            .get("server_id")
                            .and_then(Value::as_str)
                            .ok_or_else(|| "Missing `server_id`".to_string())?
                            .to_string();
                        let item_id = cmd
                            .get("item_id")
                            .and_then(Value::as_str)
                            .ok_or_else(|| "Missing `item_id`".to_string())?
                            .to_string();
                        app.open_detail(server_id, item_id, cx);
                    }
                    "library_letter" => {
                        let started = std::time::Instant::now();
                        let generation = app.library_generation;
                        app.set_library_letter(cmd.get("letter").and_then(Value::as_str).map(str::to_string), cx);
                        return Ok(json!({"elapsed_us":started.elapsed().as_micros(),"count":app.library_view.items.len(),"requested_metadata":app.library_generation != generation}));
                    },
                    "library" => {
                        let server_id = cmd
                            .get("server_id")
                            .and_then(Value::as_str)
                            .ok_or_else(|| "Missing `server_id`".to_string())?
                            .to_string();
                        let library_id = cmd
                            .get("library_id")
                            .and_then(Value::as_str)
                            .ok_or_else(|| "Missing `library_id`".to_string())?
                            .to_string();
                        app.navigate(state::Destination::Library { server_id, library_id }, cx);
                    }
                    "open_modal" => match cmd.get("name").and_then(Value::as_str).unwrap_or("") {
                        "add_server" => {
                            app.open_add_server(cx);
                        }
                        "profile" => app.open_profile_chooser(cx),
                        other => return Err(format!("Unknown modal: `{other}`")),
                    },
                    "fixture_switch_profile" => {
                        app.open_profile_chooser(cx);
                        let id = if cmd["original"] == true {
                            "default".to_owned()
                        } else if let Some(profile) = app.profiles.iter().find(|p| p.name == "Menu Fixture Guest") {
                            profile.id.clone()
                        } else {
                            app.engine.create_profile("Menu Fixture Guest".into(), None, None, None)
                                .map_err(|e| e.to_string())?.id
                        };
                        app.switch_profile(id, None, cx);
                    }
                    "fixture_hold_profile_switch" => {
                        app.open_profile_chooser(cx);
                        app.profile_loading = true;
                        cx.notify();
                    }
                    "fixture_reject_profile_switch" => {
                        app.profile_switch_failed("Fixture switch rejected".into(), cx);
                        cx.notify();
                    }
                    "close_modal" => {
                        app.close_modal(cx);
                    }
                    "fixture_queue_next" => {
                        let video = app.active_video.as_mut().ok_or("No active video")?;
                        let copy = |id: &str| {
                            let mut item = video.item.clone();
                            item.id = id.into();
                            item.alternate_copies.clear();
                            item
                        };
                        app.video_queue.enqueue(copy(cmd["queued"].as_str().ok_or("Missing queued item")?), true);
                        video.session.next_item = cmd["successor"].as_str().map(copy);
                        app.settings.auto_play_next = true;
                    }
                    "remove_queued" => {
                        let id = app.video_queue.entries().front().ok_or("Empty queue")?.id;
                        app.video_queue.remove(id);
                    }
                    "clear_queue" => app.video_queue.clear(),
                    "play_queued" => {
                        let entry = app.video_queue.entries().front().ok_or("Empty queue")?;
                        app.play_queued(entry.id, false, window, cx);
                    }
                    "play" => {
                        let server = cmd.get("server_id").and_then(Value::as_str).ok_or("Missing server_id")?;
                        let item = cmd.get("item_id").and_then(Value::as_str).ok_or("Missing item_id")?;
                        app.play_by_id(server.into(), item.into(), "Test playback".into(), window, cx);
                    }
                    "switch_media" => {
                        let id = cmd.get("item_id").and_then(Value::as_str).ok_or("Missing item_id")?;
                        let mut item = app.active_video.as_ref().ok_or("No active video")?.item.clone();
                        item.id = id.into();
                        item.alternate_copies.clear();
                        app.play_item(item, None, window, cx);
                    }
                    "player_action" => {
                        let action = cmd.get("name").and_then(Value::as_str).ok_or("Missing name")?;
                        if !app.run_player_action(action, window, cx) {
                            return Err(format!("Unknown player action: `{action}`"));
                        }
                    }
                    "audio_fixture" => {
                        let path = cmd.get("path").and_then(Value::as_str).ok_or("Missing path")?;
                        app.close_video_player(window, cx);
                        app.stop_audio(cx);
                        let session = cinlum_core::PlaybackSessionInfo {
            progress_owner: None,
                            stream_url:path.into(),hls_stream_url:None,container:None,is_direct_play:true,is_offline:true,
                            headers:vec![],version_id:"audio-qa".into(),audio_streams:vec![],subtitle_streams:vec![],
                            chapters:vec![],markers:vec![],resume_position_ms:0,next_item:None,scrub_bif_url:None,
                        };
                        let player = crate::mpv::MpvPlayer::start_audio(&session,&app.settings).map_err(|e|e.to_string())?;
                        app.active_audio = Some(crate::state::ActiveAudioState {offline_session:None, progress_owner:None,
                            queue:vec![],current_index:0,player:Some(player),current_time_ms:0,duration_ms:0,is_playing:true,
                            lyrics:vec![],show_lyrics:false,confirmed_ms:None,last_reported_ms:0,error:None,
                        });
                    }
                    "close_video" => app.close_video_player(window, cx),
                    "seek" => {
                        let position = cmd.get("position_ms").and_then(Value::as_i64)
                            .ok_or_else(|| "Missing integer `position_ms`".to_string())?;
                        app.video_seek_to_ms(position, cx);
                    }
                    "deep_link" => {
                        let url = cmd
                            .get("url")
                            .and_then(Value::as_str)
                            .ok_or_else(|| "Missing `url`".to_string())?;
                        app.handle_deep_link(url, window, cx);
                    }
                    "scroll_settings" => {
                        let y = cmd.get("y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                        app.settings_scroll.set_offset(point(px(0.0), px(y)));
                    }
                    "library_test_update" => {
                        let items = app.library_view.items.source().clone();
                        let generation = app.library_generation;
                        let worker = app.tokio.clone();
                        cx.spawn(async move |weak, cx| {
                            let snapshot = worker.spawn_blocking(move || {
                                let mut items = items.as_ref().clone();
                                if items.len() > 1 { items.swap(0, 1); }
                                if let Some(mut item) = items.last().cloned() { item.id.push_str("-cache-qa"); items.push(item); }
                                crate::library_cache::Snapshot {revision:0,total_count:Some(items.len() as i32),bytes:items.len()*2048,items:Arc::new(items),saved_at:cinlum_core::services::library_cache::now_seconds()}
                            }).await;
                            if let Ok(snapshot) = snapshot { let _=weak.update(cx, |app,cx| {
                                if app.library_generation==generation { app.receive_library_snapshot(snapshot);cx.notify(); }
                            }); }
                        }).detach();
                    }
                    "library_test_refresh_failure" => app.receive_library_refresh_error("Simulated unavailable server".into()),
                    "refresh_library" => app.refresh_library(cx),
                    "apply_library_update" => app.apply_library_update(cx),
                    "scroll_library" => {
                        let y = cmd.get("y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                        app.library_scroll.set_offset(point(px(0.0), px(y)));
                    }
                    other => return Err(format!("Unknown cinlum debug action: `{other}`")),
                }
                Ok(json!({
                    "selection": format!("{:?}", app.selection),
                    "settings_tab": format!("{:?}", app.settings_tab),
                }))
            }),
    );
}
