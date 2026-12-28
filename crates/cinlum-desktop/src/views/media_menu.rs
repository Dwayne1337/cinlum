//! Window-level card actions. Keeping the popover out of the card's scroll
//! container lets the same menu work on a rail, the library grid and search.
use crate::{
    app::CinlumApp,
    state::{CatalogViewState, Destination, mutation_owner, same_video_item},
    theme::Palette,
};
use cinlum_core::{
    CatalogItem, CatalogSource, MediaItem, MediaType, ProgressOwner, ServerType,
    clients::plex::{
        item_actions::{Action as Plex, Outcome, WatchlistAssociation},
        urlencoding,
    },
};
use gpui::{
    AnyElement, App, ClipboardItem, Context, MouseButton, MouseDownEvent, Pixels, Point,
    ScrollHandle, SharedString, Window, div, prelude::*, px,
};
use std::rc::Rc;

#[derive(Clone, PartialEq, Eq)]
enum Action {
    Details,
    Play,
    Watchlist(bool),
    RetryWatchlist,
    Together,
    Share,
    Queue(bool),
    Watched(bool),
    Favorite,
    More,
    Info,
    Download,
    Copy(String),
    Open(String),
    WebStep(&'static str, String),
    ViewQueue,
    Version(String),
    Library(String, String),
    Plex(Plex),
    Confirm(Plex),
    Back,
    Note,
}
#[derive(Clone)]
struct Row {
    icon: &'static str,
    text: String,
    action: Action,
    divider: bool,
}
impl Row {
    fn new(icon: &'static str, text: impl Into<String>, action: Action) -> Self {
        Self {
            icon,
            text: text.into(),
            action,
            divider: false,
        }
    }
    fn section(mut self) -> Self {
        self.divider = true;
        self
    }
    fn note(text: impl Into<String>) -> Self {
        Self::new("", text, Action::Note)
    }
}

struct PlaybackActions {
    video: bool,
    queue: bool,
    playable: bool,
}

fn playback_actions(kind: MediaType, active_audio: bool) -> PlaybackActions {
    let video = matches!(
        kind,
        MediaType::Movie | MediaType::Episode | MediaType::Clip
    );
    let track = kind == MediaType::Track;
    PlaybackActions {
        video,
        queue: video || (track && active_audio),
        playable: video || track,
    }
}

pub struct Menu {
    item: Option<MediaItem>,
    catalog: Option<CatalogItem>,
    association: Option<WatchlistAssociation>,
    owner: Option<ProgressOwner>,
    position: Point<Pixels>,
    panel: Option<Vec<Row>>,
    selected: Option<(usize, Action)>,
    scroll: ScrollHandle,
    scrollbar: velorra::ScrollbarState,
    request: Rc<()>,
    catalog_lookup: Option<Rc<()>>,
    overview: Option<MediaItem>,
}

pub fn for_item(
    item: &MediaItem,
    cx: &Context<CinlumApp>,
) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    let item = item.clone();
    cx.listener(move |app, event: &MouseDownEvent, window, cx| {
        cx.stop_propagation();
        open(app, Some(item.clone()), None, event.position, window, cx);
    })
}

pub fn for_catalog(
    item: &CatalogItem,
    cx: &Context<CinlumApp>,
) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    let item = item.clone();
    cx.listener(move |app, event: &MouseDownEvent, window, cx| {
        cx.stop_propagation();
        open(app, None, Some(item.clone()), event.position, window, cx);
    })
}

fn watchlist_item_id(item: &MediaItem) -> Option<&str> {
    match item.media_type {
        MediaType::Show | MediaType::Movie => Some(&item.id),
        MediaType::Episode => item.grandparent_id.as_deref(),
        MediaType::Season => item.parent_id.as_deref(),
        _ => None,
    }
}

fn open(
    app: &mut CinlumApp,
    item: Option<MediaItem>,
    catalog: Option<CatalogItem>,
    position: Point<Pixels>,
    window: &mut Window,
    cx: &mut Context<CinlumApp>,
) {
    if app.profile_loading || app.modal.is_some() {
        return;
    }
    let owner = item
        .as_ref()
        .and_then(|i| mutation_owner(&app.servers, &app.active_profile.as_ref()?.id, &i.server_id));
    // Capture the journal before resolving the card or requesting the
    // series overview. Episodes and seasons use their show's rating key.
    let target = item.as_ref().and_then(watchlist_item_id);
    let association = item
        .as_ref()
        .and_then(|i| app.watchlist_association(&i.server_id, target?));
    let catalog =
        catalog.or_else(|| app.menu_catalog_for_media(item.as_ref()?, association.as_ref()));
    let lookup = item
        .as_ref()
        .filter(|i| {
            i.server_type == ServerType::Plex && !app.plex_metadata_pending(i) && catalog.is_none()
        })
        .and(target)
        .map(str::to_owned);
    let request = Rc::new(());
    app.media_menu = Some(Menu {
        item,
        catalog,
        association: association.clone(),
        owner: owner.clone(),
        position,
        panel: None,
        scroll: Default::default(),
        scrollbar: Default::default(),
        selected: None,
        request: Rc::new(()),
        overview: None,
        catalog_lookup: lookup.as_ref().and(owner.as_ref()).map(|_| request.clone()),
    });
    app.hovered_media_card = None;
    app.detail_view.version_menu_open = false;
    window.focus(&app.focus_handle, cx);
    if (lookup.is_some() || app.media_menu.as_ref().is_some_and(|m| m.catalog.is_some()))
        && app
            .servers
            .iter()
            .any(|s| s.server_type == ServerType::Plex)
    {
        app.load_watchlist(association.clone(), cx);
    }
    // A season/episode belongs on Watchlist through its series, never its
    // server-local rating key. Sparse Home rows can also omit the Plex GUID.
    if let (Some(id), Some(owner)) = (lookup, owner) {
        let engine = app.engine.clone();
        let tk = app.tokio.clone();
        cx.spawn(async move |weak, cx| {
            let sid = owner.server_id.clone();
            let detail = tk
                .spawn(async move { engine.get_media_overview(sid, id).await })
                .await;
            let _ = weak.update(cx, |app, cx| {
                let overview = detail.ok().and_then(Result::ok).map(|detail| detail.item);
                let resolved = overview
                    .as_ref()
                    .and_then(|item| app.catalog_for_media(item, association.as_ref()));
                if let Some(menu) = app.media_menu.as_mut().filter(|m| {
                    m.catalog_lookup
                        .as_ref()
                        .is_some_and(|id| Rc::ptr_eq(&request, id))
                }) {
                    menu.overview = overview;
                    menu.catalog = resolved;
                    menu.catalog_lookup = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }
    cx.notify();
}

fn web_link(machine: &str, id: &str) -> Option<String> {
    if machine.is_empty()
        || !machine
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        || id.is_empty()
        || !id.bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    Some(format!(
        "https://app.plex.tv/desktop/#!/server/{machine}/details?key=%2Flibrary%2Fmetadata%2F{id}"
    ))
}
fn selected_index(selected: &Option<(usize, Action)>, rows: &[Row]) -> Option<usize> {
    let (index, action) = selected.as_ref()?;
    (rows.get(*index)?.action == *action).then_some(*index)
}

pub(crate) fn catalog_key(c: &CatalogItem) -> String {
    format!("{:?}:{:?}:{}", c.source, c.media_type, c.id)
}
impl Menu {
    pub(crate) fn resolve_member(&mut self, app: &CinlumApp, member: &str) {
        if self.catalog.is_none()
            && self
                .association
                .as_ref()
                .is_some_and(|a| a.member() == member)
            && let Some(item) = &self.overview
        {
            self.catalog = app.catalog_for_media(item, self.association.as_ref());
        }
    }

    pub(crate) fn depends_on(&self, server_id: &str, id: &str) -> bool {
        self.item.as_ref().is_some_and(|item| {
            item.server_id == server_id
                && (item.id == id
                    || item.parent_id.as_deref() == Some(id)
                    || item.grandparent_id.as_deref() == Some(id))
        })
    }

    #[cfg(feature = "debug-bridge")]
    pub(crate) fn debug_state(&self, app: &CinlumApp) -> serde_json::Value {
        let bounds = self.scroll.bounds();
        let actions = self
            .rows(app)
            .into_iter()
            .filter(|row| !matches!(row.action, Action::Note))
            .map(|row| row.text)
            .collect::<Vec<_>>();
        serde_json::json!({
            "actions": actions,
            "catalog_loading": self.catalog_lookup.is_some(),
            "catalog_id": self.catalog.as_ref().map(|item| &item.id),
            "x": f32::from(bounds.origin.x), "y": f32::from(bounds.origin.y),
            "height": f32::from(bounds.size.height), "overflow": f32::from(self.scroll.max_offset().y)
        })
    }

    fn web(&self, app: &CinlumApp) -> Option<String> {
        let i = self.item.as_ref()?;
        let s = app
            .servers
            .iter()
            .find(|s| s.id == i.server_id && s.server_type == ServerType::Plex)?;
        web_link(&s.machine_id, &i.id)
    }
    fn title(&self) -> &str {
        self.item
            .as_ref()
            .map(|i| i.title.as_str())
            .or_else(|| self.catalog.as_ref().map(|c| c.title.as_str()))
            .unwrap_or("Media")
    }
    fn rows(&self, app: &CinlumApp) -> Vec<Row> {
        if let Some(panel) = &self.panel {
            return panel.clone();
        }
        let mut rows = vec![Row::new("icons/info.svg", "View Details", Action::Details)];
        // Reserve one row while resolving a series so the other commands
        // stay under the pointer when the result arrives.
        let updating = self
            .item
            .as_ref()
            .is_some_and(|i| app.plex_metadata_pending(i));
        let member = self.association.as_ref().map(WatchlistAssociation::member);
        if updating {
            rows.push(Row::note("Updating Plex metadata…"));
        } else if self.catalog_lookup.is_some()
            || (self.catalog.is_some() && app.secondary.watchlist_loading_for(member))
        {
            rows.push(Row::note("Checking Watchlist…"));
        } else if let Some(c) = self
            .catalog
            .as_ref()
            .filter(|c| c.source == CatalogSource::PlexDiscover && !c.id.is_empty())
        {
            if app
                .catalog_views
                .get(&catalog_key(c))
                .is_some_and(|view| view.watchlist_busy)
            {
                rows.push(Row::note("Updating Watchlist…"));
            } else if let Some(exists) = app.secondary.watchlist_membership_for(c, member) {
                let series = self.item.as_ref().is_some_and(|i| {
                    matches!(i.media_type, MediaType::Episode | MediaType::Season)
                });
                let label = match (exists, series) {
                    (true, true) => "Remove Series from Watchlist",
                    (false, true) => "Add Series to Watchlist",
                    (true, false) => "Remove from Watchlist",
                    (false, false) => "Add to Watchlist",
                };
                rows.push(Row::new(
                    "icons/bookmark.svg",
                    label,
                    Action::Watchlist(!exists),
                ));
            } else {
                rows.push(Row::new(
                    "icons/bookmark.svg",
                    "Retry Watchlist",
                    Action::RetryWatchlist,
                ));
            }
        } else if self.item.as_ref().is_some_and(|i| {
            i.server_type == ServerType::Plex
                && matches!(
                    i.media_type,
                    MediaType::Movie | MediaType::Show | MediaType::Season | MediaType::Episode
                )
        }) {
            rows.push(Row::note("Watchlist unavailable for this title"));
        }
        let Some(i) = &self.item else {
            if let Some(c) = &self.catalog {
                for copy in &c.matched_local_items {
                    rows.push(Row::new(
                        "icons/server.svg",
                        format!("View on {}", copy.server_name),
                        Action::Library(copy.server_id.clone(), copy.item_id.clone()),
                    ));
                }
            }
            return rows;
        };
        let plex = i.server_type == ServerType::Plex;
        let manage = app.can_manage_server(&i.server_id);
        let PlaybackActions {
            video,
            queue,
            playable,
        } = playback_actions(i.media_type, app.active_audio.is_some());
        let show = i.media_type == MediaType::Show;
        if playable || show || i.media_type == MediaType::Album {
            rows.push(Row::new(
                "icons/play.svg",
                if i.view_offset_ms > 0 {
                    "Resume"
                } else {
                    "Play"
                },
                Action::Play,
            ));
        }
        if video || show {
            rows.push(Row::new(
                "icons/users.svg",
                "Watch Together…",
                Action::Together,
            ));
        }
        rows.push(Row::new("icons/copy.svg", "Share…", Action::Share));
        if queue {
            rows.push(
                Row::new("icons/skip-forward.svg", "Play Next", Action::Queue(true)).section(),
            );
            rows.push(Row::new(
                "icons/plus.svg",
                "Add to Queue",
                Action::Queue(false),
            ));
        }
        if video && !app.video_queue.entries().is_empty() {
            rows.push(Row::new(
                "icons/list-music.svg",
                format!("View Queue ({})", app.video_queue.entries().len()),
                Action::ViewQueue,
            ));
        }
        if plex && (video || show) {
            rows.push(Row::new(
                "icons/list-music.svg",
                "Add to…",
                Action::Plex(Plex::Lists),
            ));
        }
        if video || show {
            rows.push(Row::new(
                "icons/layers.svg",
                "More Ways to Watch",
                Action::More,
            ));
        }
        if video || show || i.media_type == MediaType::Season {
            rows.push(
                Row::new(
                    "icons/check-circle.svg",
                    "Mark as Watched",
                    Action::Watched(true),
                )
                .section(),
            );
            rows.push(Row::new(
                "icons/eye-off.svg",
                "Mark as Unwatched",
                Action::Watched(false),
            ));
        }
        if !plex {
            rows.push(Row::new(
                "icons/heart.svg",
                if i.is_favorite {
                    "Remove from Favorites"
                } else {
                    "Add to Favorites"
                },
                Action::Favorite,
            ));
        }
        if plex
            && app.all_hubs.iter().any(|h| {
                crate::state::home_section_id(h) == crate::state::HOME_CONTINUE_WATCHING_ID
                    && h.items.iter().any(|m| same_video_item(m, i))
            })
        {
            rows.push(Row::new(
                "icons/minus.svg",
                "Remove from Continue Watching",
                Action::Plex(Plex::Dismiss),
            ));
        }
        if playable {
            rows.push(Row::new(
                "icons/download.svg",
                "Save File",
                Action::Download,
            ));
        }
        if manage && !updating && !matches!(i.media_type, MediaType::Folder | MediaType::Playlist) {
            rows.push(
                Row::new(
                    "icons/refresh-cw.svg",
                    "Refresh Metadata",
                    Action::Plex(Plex::Refresh),
                )
                .section(),
            );
            rows.push(Row::new(
                "icons/gauge.svg",
                "Analyze",
                Action::Plex(Plex::Analyze),
            ));
            if show || i.media_type == MediaType::Movie {
                rows.push(Row::new(
                    "icons/search.svg",
                    "Fix Match…",
                    Action::Plex(Plex::Matches),
                ));
                rows.push(Row::new(
                    "icons/x.svg",
                    "Unmatch…",
                    Action::Confirm(Plex::Unmatch),
                ));
            }
            if playable {
                rows.push(Row::new(
                    "icons/rotate-ccw.svg",
                    "View Play History",
                    Action::Plex(Plex::History),
                ));
            }
        }
        if manage && (show || matches!(i.media_type, MediaType::Movie | MediaType::Episode)) {
            rows.push(
                Row::new(
                    "icons/sliders.svg",
                    "Optimize…",
                    Action::Plex(Plex::OptimizationProfiles),
                )
                .section(),
            );
        }
        if let Some(web) = self.web(app) {
            if manage && (video || show) {
                rows.push(Row::new(
                    "icons/external-link.svg",
                    "Grant Access…",
                    Action::WebStep(
                        "In Plex Web, open the title’s ••• menu and choose Grant Access. Select a recipient and confirm in Plex.",
                        web.clone(),
                    ),
                ));
            }
            rows.push(Row::new(
                "icons/external-link.svg",
                "Report Issue…",
                Action::WebStep(
                    "In Plex Web, choose Report Issue from the title’s ••• menu. Describe the problem for the server owner.",
                    web,
                ),
            ));
        }
        rows.push(Row::new("icons/database.svg", "Get Info", Action::Info));
        rows
    }
    fn show(&mut self, mut rows: Vec<Row>) {
        rows.insert(0, Row::new("icons/chevron-left.svg", "Back", Action::Back));
        self.panel = Some(rows);
        self.selected = None;
        self.scroll = Default::default();
        self.request = Rc::new(());
    }
}

fn choose(app: &mut CinlumApp, action: Action, window: &mut Window, cx: &mut Context<CinlumApp>) {
    let Some(mut menu) = app.media_menu.take() else {
        return;
    };
    cx.notify();
    if app.profile_loading || app.modal.is_some() {
        return;
    }
    let Some(profile) = app.active_profile.as_ref().map(|p| p.id.clone()) else {
        return;
    };
    if let Some(i) = &menu.item
        && (menu.owner.is_none()
            || mutation_owner(&app.servers, &profile, &i.server_id) != menu.owner)
    {
        app.error_banner = Some("The connected account changed. Open the menu again.".into());
        return;
    }
    match action {
        Action::Back => {
            menu.panel = None;
            menu.selected = None;
            menu.scroll = Default::default();
            menu.request = Rc::new(());
            app.media_menu = Some(menu)
        }
        Action::Note => app.media_menu = Some(menu),
        Action::Details => {
            if let Some(i) = menu.item {
                if i.media_type == MediaType::Folder {
                    app.open_library_folder(&i, cx)
                } else {
                    app.open_detail(i.server_id, i.id, cx)
                }
            } else if let Some(c) = menu.catalog {
                app.open_catalog(c, cx)
            }
        }
        Action::Library(server, id) => app.open_detail(server, id, cx),
        Action::RetryWatchlist => {
            app.load_watchlist(menu.association.clone(), cx);
            app.media_menu = Some(menu);
        }
        Action::Watchlist(add) => {
            if menu
                .item
                .as_ref()
                .is_some_and(|i| app.plex_metadata_pending(i))
            {
                return;
            }
            let Some(catalog) = menu.catalog else {
                return;
            };
            let member = menu.association.as_ref().map(WatchlistAssociation::member);
            if app.secondary.watchlist_membership_for(&catalog, member) != Some(!add) {
                return;
            }
            let key = catalog_key(&catalog);
            let view = app
                .catalog_views
                .entry(key.clone())
                .or_insert_with(|| CatalogViewState::new(catalog.clone()));
            if !view.watchlist_busy {
                app.toggle_catalog_watchlist(catalog, profile, !add, menu.association, cx);
            }
        }
        Action::Copy(link) => {
            cx.write_to_clipboard(ClipboardItem::new_string(link));
            app.toast = Some("Link copied".into());
        }
        Action::Open(link) => cx.open_url(&link),
        Action::ViewQueue => app.navigate(Destination::Playlists, cx),
        Action::WebStep(hint, link) => {
            menu.show(vec![
                Row::note(hint),
                Row::new(
                    "icons/external-link.svg",
                    "Open Title in Plex Web",
                    Action::Open(link),
                ),
            ]);
            app.media_menu = Some(menu);
        }
        Action::Confirm(command) => {
            let text = match &command {
                Plex::Optimize {
                    profile,
                    title,
                    section,
                    ..
                } => format!(
                    "Create {profile} for {title}{}? This uses storage on your Plex server.",
                    if section.is_empty() {
                        " and all its episodes"
                    } else {
                        ""
                    }
                ),
                Plex::Match { name, .. } => format!("Replace the server metadata with {name}?"),
                _ => "Remove the current metadata match for everyone on this server?".into(),
            };
            let mut rows = vec![Row::note(text)];
            if matches!(command, Plex::Match { .. } | Plex::Unmatch) {
                rows.push(Row::note(
                    "Older Cinlum versions can edit the wrong Watchlist title while Plex updates the match. Use this version until you verify the change.",
                ));
            }
            rows.push(Row::new(
                "icons/check.svg",
                "Confirm",
                Action::Plex(command),
            ));
            menu.show(rows);
            app.media_menu = Some(menu);
        }
        Action::Share => {
            let Some(i) = &menu.item else { return };
            let mut rows = vec![Row::new(
                "icons/copy.svg",
                "Copy Cinlum Link",
                Action::Copy(cinlum_core::services::deep_links::build_item_link(
                    &i.server_id,
                    &i.id,
                    None,
                )),
            )];
            if let Some(web) = menu.web(app) {
                rows.push(Row::new(
                    "icons/copy.svg",
                    "Copy Plex Link",
                    Action::Copy(web),
                ))
            }
            rows.push(Row::note("Recipients need access to this server."));
            menu.show(rows);
            app.media_menu = Some(menu);
        }
        Action::Info | Action::More => load_info(app, menu, matches!(action, Action::More), cx),
        Action::Plex(command) => run_plex(app, menu, command, cx),
        other => {
            let Some(mut i) = menu.item else { return };
            match other {
                Action::Play => app.play_item(i, None, window, cx),
                Action::Version(id) => app.play_item(i, Some(id), window, cx),
                Action::Download => app.enqueue_download_version(i, None, cx),
                Action::Favorite => app.toggle_favorite(i, cx),
                Action::Watched(value) => app.set_watched(i, value, cx),
                Action::Together => {
                    app.party_selection = Some(i);
                    app.navigate(Destination::WatchTogether, cx)
                }
                Action::Queue(next) => {
                    if i.media_type == MediaType::Track {
                        if let Some(audio) = app.active_audio.as_mut() {
                            let position = if next {
                                audio.current_index + 1
                            } else {
                                audio.queue.len()
                            };
                            audio.queue.insert(position, i);
                        } else {
                            return;
                        }
                    } else {
                        i.alternate_copies.clear();
                        app.video_queue.enqueue(i, next);
                    }
                    app.toast = Some(
                        if next {
                            "Queued next"
                        } else {
                            "Added to queue"
                        }
                        .into(),
                    );
                }
                _ => unreachable!(),
            }
        }
    }
}

fn load_info(app: &mut CinlumApp, mut menu: Menu, ways: bool, cx: &mut Context<CinlumApp>) {
    let Some(item) = menu.item.clone() else {
        return;
    };
    menu.show(vec![Row::note("Loading media details…")]);
    let request = menu.request.clone();
    app.media_menu = Some(menu);
    let engine = app.engine.clone();
    let tk = app.tokio.clone();
    cx.spawn(async move |weak, cx| {
        let sid = item.server_id.clone();
        let iid = item.id.clone();
        let detail = tk
            .spawn(async move { engine.get_media_overview(sid, iid).await })
            .await;
        let _ = weak.update(cx, |app, cx| {
            let Some(menu) = app
                .media_menu
                .as_mut()
                .filter(|m| Rc::ptr_eq(&request, &m.request))
            else {
                return;
            };
            let mut rows = if ways {
                watch_options(&item, menu.catalog.as_ref())
            } else {
                item_summary(&item)
            };
            match detail {
                Ok(Ok(d)) if same_video_item(&d.item, &item) => {
                    for version in d.versions {
                        if ways {
                            rows.push(Row::new(
                                "icons/play.svg",
                                format!("Play · {}", version.title),
                                Action::Version(version.id),
                            ));
                        } else {
                            rows.extend(version_info(version));
                        }
                    }
                }
                _ => rows.push(Row::note("Could not load additional media information.")),
            }
            menu.show(rows);
            cx.notify();
        });
    })
    .detach();
}

fn watch_options(item: &MediaItem, catalog: Option<&CatalogItem>) -> Vec<Row> {
    let mut rows = vec![Row::new(
        "icons/server.svg",
        format!("{} · Details", item.server_name),
        Action::Details,
    )];
    for copy in &item.alternate_copies {
        if copy.server_id == item.server_id && copy.item_id == item.id {
            continue;
        }
        let label = format!(
            "{} · {}",
            copy.server_name,
            copy.resolution.as_deref().unwrap_or("Details")
        );
        rows.push(Row::new(
            "icons/server.svg",
            label,
            Action::Library(copy.server_id.clone(), copy.item_id.clone()),
        ));
    }
    if let Some(c) = catalog
        && c.source == CatalogSource::PlexDiscover
    {
        let link = format!(
            "https://app.plex.tv/desktop/#!/provider/tv.plex.provider.discover/details?key=%2Flibrary%2Fmetadata%2F{}",
            urlencoding(&c.id)
        );
        rows.push(Row::new(
            "icons/external-link.svg",
            "Streaming services · Plex Discover",
            Action::Open(link),
        ));
    }
    rows
}

fn item_summary(item: &MediaItem) -> Vec<Row> {
    let mut rows = vec![Row::note(format!(
        "{} · {:?}  #{}",
        item.server_name, item.media_type, item.id
    ))];
    if let Some(library) = &item.library_title {
        rows.push(Row::note(library.clone()));
    }
    if item.duration_ms > 0 {
        rows.push(Row::note(crate::theme::format_runtime_short(
            item.duration_ms,
        )));
    }
    rows
}

fn version_info(v: cinlum_core::MediaVersion) -> Vec<Row> {
    let mut rows = vec![Row::note(v.title).section()];
    let fields = [
        v.container,
        v.video_resolution,
        v.video_codec,
        v.audio_codec,
        v.size_bytes.map(|n| format!("{:.2} GB", n as f64 / 1e9)),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    if !fields.is_empty() {
        rows.push(Row::note(fields.join(" · ")))
    }
    if let Some(path) = v.file_path {
        rows.push(Row::note(path))
    }
    rows
}

fn run_plex(app: &mut CinlumApp, mut menu: Menu, command: Plex, cx: &mut Context<CinlumApp>) {
    let (Some(item), Some(owner)) = (menu.item.clone(), menu.owner.clone()) else {
        return;
    };
    let read = matches!(
        command,
        Plex::Lists | Plex::Matches | Plex::History | Plex::OptimizationProfiles
    );
    menu.show(vec![Row::note("Loading from Plex…")]);
    let request = menu.request.clone();
    let web = menu.web(app);
    let metadata_changed = command.changes_metadata();
    if metadata_changed && !app.begin_plex_metadata(&item, &owner, request.clone()) {
        return;
    }
    if read {
        app.media_menu = Some(menu)
    }
    let engine = app.engine.clone();
    let tk = app.tokio.clone();
    cx.spawn(async move |weak, cx| {
        let id = item.id.clone();
        let submitted = owner.clone();
        let op = command.clone();
        let result = tk
            .spawn(async move { engine.plex_item_action(submitted, id, op).await })
            .await;
        let _ = weak.update(cx, |app, cx| {
            if metadata_changed && !app.finish_plex_metadata(&item, &owner, &request, cx) {
                return;
            }
            if app.profile_loading
                || app
                    .active_profile
                    .as_ref()
                    .and_then(|p| mutation_owner(&app.servers, &p.id, &item.server_id))
                    .as_ref()
                    != Some(&owner)
            {
                return;
            }
            let current = app
                .media_menu
                .as_mut()
                .filter(|m| Rc::ptr_eq(&request, &m.request));
            if read && current.is_none() {
                return;
            }
            let mut rows = vec![];
            match result {
                Ok(Ok(Outcome::MatchRejected(status))) => {
                    app.error_banner = Some(format!(
                        "Plex rejected the metadata change (HTTP {status})."
                    ));
                }
                Ok(Ok(Outcome::Updated)) => {
                    app.toast = Some(
                        match command {
                            Plex::Dismiss => "Removed from Continue Watching",
                            Plex::Optimize { .. } => "Optimization requested",
                            Plex::Analyze => "Analysis requested",
                            Plex::Refresh => "Metadata refresh requested",
                            Plex::AddToPlaylist(_) => "Added to playlist",
                            Plex::AddToCollection(_) => "Added to collection",
                            Plex::Unmatch => "Metadata unmatched",
                            _ => "Metadata match updated",
                        }
                        .into(),
                    );
                    if command == Plex::Dismiss {
                        for hub in &mut app.all_hubs {
                            if crate::state::home_section_id(hub)
                                == crate::state::HOME_CONTINUE_WATCHING_ID
                            {
                                hub.items.retain(|entry| !same_video_item(entry, &item));
                            }
                        }
                    }
                    if !metadata_changed {
                        app.plex_item_updated(&item, cx);
                    }
                }
                Ok(Ok(Outcome::Choices {
                    items: choices,
                    collections_unavailable,
                })) => {
                    for (title, action) in choices {
                        let target = if matches!(action, Plex::Match { .. } | Plex::Optimize { .. })
                        {
                            Action::Confirm(action)
                        } else {
                            Action::Plex(action)
                        };
                        rows.push(Row::new("icons/plus.svg", title, target));
                    }
                    if collections_unavailable {
                        rows.push(Row::note(
                            "Collections unavailable. Try opening this menu again.",
                        ));
                    } else if rows.is_empty() {
                        rows.push(Row::note(if command == Plex::Lists {
                            "No compatible playlists or collections."
                        } else if command == Plex::OptimizationProfiles {
                            "Plex did not offer any optimization profiles."
                        } else {
                            "No matching titles found."
                        }))
                    }
                    if let Some(link) = web {
                        rows.push(
                            Row::new(
                                "icons/external-link.svg",
                                "Continue in Plex Web",
                                Action::Open(link),
                            )
                            .section(),
                        );
                    }
                }
                Ok(Ok(Outcome::History(history))) => {
                    if history.is_empty() {
                        rows.push(Row::note("No plays recorded."))
                    }
                    for (time, user) in history {
                        if let Ok(date) = jiff::Timestamp::from_second(time) {
                            rows.push(Row::note(format!(
                                "{} · {}",
                                date.to_zoned_datetime(jiff::tz::TimeZone::system())
                                    .strftime("%b %d, %Y %H:%M"),
                                user
                            )));
                        }
                    }
                }
                _ if read => {
                    rows.push(Row::note(
                        "Plex could not load these options. Please try again.",
                    ));
                    if let Some(link) = web {
                        rows.push(Row::new(
                            "icons/external-link.svg",
                            "Open Title in Plex Web",
                            Action::Open(link),
                        ));
                    }
                }
                Ok(Err(cinlum_core::CinlumError::InvalidInput { message }))
                    if matches!(command, Plex::Match { .. } | Plex::Unmatch) =>
                {
                    app.error_banner = Some(message);
                }
                _ if matches!(command, Plex::Match { .. } | Plex::Unmatch) => {
                    app.error_banner = Some(
                        "Plex did not confirm the change. Verify the match in Plex before editing your Watchlist in an older version.".into(),
                    );
                }
                _ => {
                    app.error_banner = Some(
                        "Plex did not confirm the update. Check your server and permissions."
                            .into(),
                    )
                }
            }
            if !rows.is_empty()
                && let Some(menu) = app
                    .media_menu
                    .as_mut()
                    .filter(|m| Rc::ptr_eq(&request, &m.request))
            {
                menu.show(rows)
            }
            cx.notify();
        });
    })
    .detach();
}

pub fn handle_key(
    app: &mut CinlumApp,
    key: &str,
    window: &mut Window,
    cx: &mut Context<CinlumApp>,
) {
    let Some(menu) = app.media_menu.as_ref() else {
        return;
    };
    let rows = menu.rows(app);
    let selected = selected_index(&menu.selected, &rows);
    match key {
        "escape" => app.media_menu = None,
        "left" if menu.panel.is_some() => choose(app, Action::Back, window, cx),
        "up" | "down" | "tab" => {
            let count = rows.len();
            let up = key == "up";
            let start = selected.unwrap_or(if up { 0 } else { count - 1 });
            if let Some(index) = (1..=count)
                .map(|d| {
                    if up {
                        (start + count - d) % count
                    } else {
                        (start + d) % count
                    }
                })
                .find(|i| !matches!(rows[*i].action, Action::Note))
            {
                let menu = app.media_menu.as_mut().unwrap();
                menu.selected = Some((index, rows[index].action.clone()));
                menu.scroll.scroll_to_item(index);
            }
        }
        "enter" | "space" => {
            if let Some(row) = selected.and_then(|i| rows.get(i)) {
                choose(app, row.action.clone(), window, cx)
            }
        }
        _ => {}
    }
    cx.notify();
}

fn fit(cursor: f32, extent: f32, available: f32) -> (f32, f32) {
    let length = extent.min((available - 16.).max(1.));
    (cursor.clamp(8., (available - length - 8.).max(8.)), length)
}

fn fit_vertical(cursor: Pixels, height: f32, content: gpui::Bounds<Pixels>) -> (f32, f32) {
    // Mouse events use window coordinates, while the panel is positioned inside cinlum-root.
    fit(
        (cursor - content.origin.y).into(),
        height.min(624.),
        content.size.height.into(),
    )
}

pub fn render(
    app: &mut CinlumApp,
    p: Palette,
    window: &Window,
    cx: &mut Context<CinlumApp>,
) -> Option<AnyElement> {
    let menu = app.media_menu.as_ref()?;
    if app.modal.is_some() || app.profile_loading {
        return None;
    }
    let rows = menu.rows(app);
    let selected_index = selected_index(&menu.selected, &rows);
    let menu = app.media_menu.as_mut()?;
    if selected_index.is_none() {
        menu.selected = None;
    }
    let content = super::content_bounds(window);
    let (x, w) = fit(
        menu.position.x.into(),
        if menu.panel.is_some() { 350. } else { 302. },
        content.size.width.into(),
    );
    let height = rows
        .iter()
        .map(|row| {
            let line = if menu.panel.is_some() && matches!(row.action, Action::Note) {
                68.
            } else {
                34.
            };
            line + if row.divider { 9. } else { 0. }
        })
        .sum::<f32>()
        + 58.;
    let (y, h) = fit_vertical(menu.position.y, height, content);
    let list = div()
        .id("card-menu-scroll")
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&menu.scroll)
        .flex()
        .flex_col()
        .children(rows.into_iter().enumerate().map(|(index, row)| {
            let selected = selected_index == Some(index);
            let block = div().flex_none().when(row.divider, |d| {
                d.mt(px(4.)).pt(px(4.)).border_t_1().border_color(p.border)
            });
            if matches!(row.action, Action::Note) {
                return block.child(
                    div()
                        .px_3()
                        .when(menu.panel.is_none(), |el| {
                            el.h(px(34.)).flex().items_center()
                        })
                        .when(menu.panel.is_some(), |el| el.py_2())
                        .text_size(px(12.))
                        .text_color(p.text_muted)
                        .child(SharedString::from(row.text)),
                );
            }
            let sub = matches!(
                row.action,
                Action::More
                    | Action::Plex(Plex::Lists)
                    | Action::Share
                    | Action::Info
                    | Action::Plex(Plex::Matches | Plex::History | Plex::OptimizationProfiles)
            );
            block.child(
                div()
                    .id(SharedString::from(format!("menu-{index}")))
                    .h(px(34.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(p.surface_hover))
                    .hover(|d| d.bg(p.surface_hover))
                    .child(super::icon_svg(
                        row.icon,
                        15.,
                        if selected { p.accent } else { p.text_muted },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .child(SharedString::from(row.text)),
                    )
                    .when(sub, |d| {
                        d.child(super::icon_svg(
                            "icons/chevron-right.svg",
                            13.,
                            p.text_subtle,
                        ))
                    })
                    .on_click(cx.listener(move |app, _, window, cx| {
                        cx.stop_propagation();
                        choose(app, row.action.clone(), window, cx)
                    })),
            )
        }));
    let panel = div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w))
        .max_h(px(h))
        .p(px(6.))
        .rounded(px(13.))
        .border_1()
        .border_color(p.border_strong)
        .shadow_lg()
        .bg(p.elevated)
        .flex()
        .flex_col()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .h(px(41.))
                .flex_none()
                .flex()
                .items_center()
                .px(px(10.))
                .gap_2()
                .mb(px(3.))
                .border_b_1()
                .border_color(p.border)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(SharedString::from(menu.title().to_string())),
                )
                .child(
                    div()
                        .id("close-card-menu")
                        .cursor_pointer()
                        .child(super::icon_svg("icons/x.svg", 14., p.text_muted))
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.media_menu = None;
                            cx.notify()
                        })),
                ),
        )
        .child(if height > h {
            div()
                .h(px((h - 58.).max(1.)))
                .w_full()
                .flex()
                .child(list.flex_1().min_w_0())
                .child(velorra::vertical_scrollbar(
                    "media-options-bar",
                    &menu.scroll,
                    &menu.scrollbar,
                    p,
                    cx,
                ))
                .into_any_element()
        } else {
            list.into_any_element()
        });
    Some(
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, _, _, cx| {
                    cx.stop_propagation();
                    app.media_menu = None;
                    cx.notify()
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|app, _, _, cx| {
                    cx.stop_propagation();
                    app.media_menu = None;
                    cx.notify()
                }),
            )
            .child(panel)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saving_a_track_is_independent_of_the_audio_queue() {
        for active in [true, false] {
            let track = playback_actions(MediaType::Track, active);
            assert_eq!(track.queue, active);
            assert!(track.playable);
            for kind in [MediaType::Movie, MediaType::Episode, MediaType::Clip] {
                let video = playback_actions(kind, active);
                assert!(video.queue && video.playable);
            }
            for kind in [MediaType::Show, MediaType::Album, MediaType::Folder] {
                let container = playback_actions(kind, active);
                assert!(!container.queue && !container.playable);
            }
        }
    }

    #[test]
    fn watchlist_tracks_the_series_match_for_seasons_and_episodes() {
        let mut item: MediaItem = serde_json::from_value(serde_json::json!({
            "id":"episode","server_id":"s","server_name":"s","server_type":"Plex",
            "media_type":"Episode","parent_id":"season","grandparent_id":"series",
            "title":"Episode","duration_ms":0,"view_offset_ms":0,"is_watched":false,
            "is_favorite":false,"genres":[],"external_ids":{},"alternate_copies":[],
            "badges":{"is_hdr":false,"is_dolby_vision":false,"is_atmos":false}
        }))
        .unwrap();
        assert_eq!(watchlist_item_id(&item), Some("series"));
        item.grandparent_id = None;
        assert_eq!(watchlist_item_id(&item), None);
        item.media_type = MediaType::Season;
        item.id = "season".into();
        item.parent_id = Some("series".into());
        assert_eq!(watchlist_item_id(&item), Some("series"));
        item.media_type = MediaType::Show;
        item.id = "series".into();
        assert_eq!(watchlist_item_id(&item), Some("series"));
    }

    #[test]
    fn selection_expires_when_arguments_change_or_the_row_disappears() {
        let selection = Some((0, Action::Watchlist(false)));
        let row = |action| Row::new("", "Watchlist", action);
        assert_eq!(
            selected_index(&selection, &[row(Action::Watchlist(false))]),
            Some(0)
        );
        assert_eq!(
            selected_index(&selection, &[row(Action::Watchlist(true))]),
            None
        );
        assert_eq!(selected_index(&selection, &[Row::note("Updating")]), None);
        assert_eq!(selected_index(&selection, &[]), None);
    }

    #[test]
    fn menu_tracks_the_window_pointer_and_stays_above_the_bottom_edge() {
        let viewport = gpui::size(px(1080.), px(760.));
        let content = super::super::layout_content(viewport, true);
        assert_eq!(fit_vertical(px(150.), 300., content), (118., 300.));
        assert_eq!(fit_vertical(px(750.), 300., content), (420., 300.));
        let fullscreen = super::super::layout_content(viewport, false);
        assert_eq!(fit_vertical(px(150.), 300., fullscreen), (150., 300.));
    }

    #[test]
    fn menu_stays_inside_short_and_narrow_viewports() {
        for (cursor, extent, available) in [
            (0., 302., 800.),
            (799., 302., 800.),
            (396., 624., 400.),
            (64., 350., 240.),
        ] {
            let (origin, size) = fit(cursor, extent, available);
            assert!(origin >= 8. && origin + size <= available - 8.);
        }
    }

    #[test]
    fn plex_web_opens_only_the_chosen_server_item() {
        assert_eq!(
            web_link("machine-1", "27").unwrap(),
            "https://app.plex.tv/desktop/#!/server/machine-1/details?key=%2Flibrary%2Fmetadata%2F27"
        );
        assert!(web_link("", "27").is_none());
        assert!(web_link("machine-1", "27?extra").is_none());
        assert!(web_link("another/host", "27").is_none());
    }
}
