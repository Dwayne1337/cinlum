use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cinlum_core::clients::plex::item_actions::{
    MetadataScope as PlexMetadataScope, WatchlistAssociation, matches_watchlist_target,
};
use cinlum_core::engine::{WatchedChoice, WatchedDelivery, WatchedReplay};
use cinlum_core::{
    AdminUserAccessUpdate, AppSettings, CinlumEngine, DeepLinkAction, Hub, LibraryKind,
    LibrarySection, MediaItem, MediaStream, MediaType, ProgressOwner, SeerrRequestPayload,
    ServerConnection, ServerType, SkipMode, UserProfile, WatchTogetherRoomState,
};
use gpui::{
    AnyElement, Context, Entity, FocusHandle, Focusable, KeyDownEvent, RenderImage, SharedString,
    Window, div, prelude::*, px, rgba,
};

use crate::mpv::MpvPlayer;
use crate::state::{
    ActiveAudioState, ActiveModal, ActiveVideoState, AdminTab, Destination, DetailViewState,
    LibraryViewState, MAIN_SIDEBAR_SHORTCUTS, MORE_SIDEBAR_SHORTCUTS, PLAYLISTS_SIDEBAR_SHORTCUT,
    PlexAuthFlow, RoomMedia, SecondaryData, ServerConnectKind, ServerStatus, SettingsTab,
    VideoLaunch, is_sidebar_item_visible, ordered_home_hubs, ordered_libraries,
    resolve_active_skip, visible_sidebar_libraries,
};
use crate::theme::{Palette, palette_for_window};
use crate::views;
use velorra::{
    ImageCache, ScrollbarState, TextInput, error_toast_banner, observe_system_theme, set_palette,
    toast_banner,
};

fn creation_needs_refresh(error: &cinlum_core::CinlumError) -> bool {
    matches!(
        error,
        cinlum_core::CinlumError::ManagedUserCreated { .. }
            | cinlum_core::CinlumError::ManagedUserCreationUncertain { .. }
    )
}

#[test]
fn uncertain_creation_refreshes_but_rejection_keeps_the_form() {
    use cinlum_core::CinlumError;
    assert!(creation_needs_refresh(
        &CinlumError::ManagedUserCreationUncertain {
            message: "unknown".into()
        }
    ));
    assert!(creation_needs_refresh(&CinlumError::ManagedUserCreated {
        user_id: "id".into(),
        recovery: "PIN".into()
    }));
    assert!(!creation_needs_refresh(&CinlumError::InvalidInput {
        message: "invalid".into()
    }));
}

fn update_profile_servers(
    servers: &mut Vec<ServerConnection>,
    profile: Option<&str>,
    loaded: cinlum_core::error::Result<Vec<ServerConnection>>,
) -> bool {
    let belongs = |server: &ServerConnection| Some(server.profile_id.as_str()) == profile;
    if let Ok(rows) = loaded
        && rows.iter().all(belongs)
    {
        *servers = rows;
        true
    } else {
        servers.retain(belongs);
        false
    }
}

#[test]
fn failed_server_refresh_keeps_only_the_current_profiles_records() {
    let server = ServerConnection {
        plex_linked: false,
        server_type: ServerType::Plex,
        id: "shared".into(),
        name: "Private library".into(),
        profile_id: "A".into(),
        machine_id: "fixture".into(),
        user_id: None,
        access_token: String::new(),
        alternate_urls: vec![],
        base_url: String::new(),
        is_owned: false,
        is_online: false,
    };
    let failed = || {
        Err(cinlum_core::CinlumError::Storage {
            message: "busy".into(),
        })
    };
    let mut servers = vec![server.clone()];
    assert!(!update_profile_servers(&mut servers, Some("A"), failed()));
    assert_eq!(servers.len(), 1);
    assert!(!update_profile_servers(&mut servers, Some("B"), failed()));
    assert!(servers.is_empty());
    assert!(!update_profile_servers(
        &mut servers,
        Some("B"),
        Ok(vec![server])
    ));
    assert!(servers.is_empty());
}

fn validate_profile_libraries(
    original: &[cinlum_core::AdminSectionAccess],
    selected: &[i64],
    fresh: &cinlum_core::AdminDashboardSnapshot,
) -> Result<(), String> {
    if !fresh.shareable_sections_loaded {
        return Err(
            "Could not verify shareable libraries. Retry libraries before creating this profile."
                .into(),
        );
    }
    let missing = selected
        .iter()
        .filter(|id| {
            !fresh
                .shareable_sections
                .iter()
                .any(|s| s.section_id == **id)
        })
        .map(|id| {
            original
                .iter()
                .find(|s| s.section_id == *id)
                .map(|s| format!("{} (#{id})", s.title))
                .unwrap_or_else(|| format!("#{id}"))
        })
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        return Err(format!(
            "Replace the unavailable libraries before creating this profile: {}.",
            missing.join(", ")
        ));
    }
    Ok(())
}

#[test]
fn profile_submit_rechecks_every_selected_library_against_the_fresh_catalog() {
    let mut fresh: cinlum_core::AdminDashboardSnapshot = serde_json::from_value(serde_json::json!({
        "server_id":"s","server_name":"test","active_sessions":[],"activities":[],"recent_history":[],
        "libraries":[],"total_history_count":0,"users":[], "shareable_sections_loaded":true
    })).unwrap();
    let original = [1, 2].map(|section_id| cinlum_core::AdminSectionAccess {
        section_id,
        section_key: section_id.to_string(),
        title: format!("Movies {section_id}"),
        kind: "movie".into(),
        is_shared: false,
    });
    fresh.shareable_sections.push(original[0].clone());
    assert!(
        validate_profile_libraries(&original, &[1, 2], &fresh)
            .unwrap_err()
            .contains("Movies 2")
    );
    assert!(validate_profile_libraries(&original, &[1], &fresh).is_ok());
    fresh.shareable_sections_loaded = false;
    assert!(validate_profile_libraries(&original, &[1], &fresh).is_err());
}

impl ActiveVideoState {
    pub(crate) fn select_subtitle(
        &mut self,
        stream: Option<&MediaStream>,
        remember: bool,
    ) -> anyhow::Result<()> {
        let player = self
            .player
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Player unavailable"))?;
        if let Some(track) = stream.filter(|st| st.is_external) {
            let url = track
                .external_url
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow::anyhow!("Subtitle unavailable"))?;
            player.select_subtitle_track(None, Some(url))?;
            self.pending_subtitle = Some((track.id.clone(), remember));
        } else {
            let ordinal = stream
                .map(|st| {
                    self.session
                        .subtitle_streams
                        .iter()
                        .filter(|s| !s.is_external)
                        .position(|s| s.id == st.id)
                        .ok_or_else(|| anyhow::anyhow!("Subtitle unavailable"))
                })
                .transpose()?;
            player.select_subtitle_track(ordinal, None)?;
            self.pending_subtitle = None;
            self.selected_subtitle_id = stream.map(|s| s.id.clone());
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "stall_test.rs"]
mod stall_test;

#[derive(Default)]
pub(crate) struct VideoStall {
    waiting: Option<(Instant, i64)>,
    retried: bool,
}

#[derive(Debug, PartialEq)]
enum StallAction {
    Wait,
    Reconnect,
    Fail,
}

impl VideoStall {
    fn observe(
        &mut self,
        now: Instant,
        loading: bool,
        stats: &crate::mpv::MpvPlaybackStats,
        position: i64,
    ) -> StallAction {
        // Loading stats have no playback clock or pause flag.
        let waiting = loading || (stats.is_buffering && stats.is_playing && !stats.eof_reached);
        let clock = stats.timeline_ms.unwrap_or(position);
        if !self.timed_out(now, (waiting && stats.error.is_none()).then_some(clock)) {
            return StallAction::Wait;
        }
        self.waiting = None;
        if std::mem::replace(&mut self.retried, true) {
            StallAction::Fail
        } else {
            StallAction::Reconnect
        }
    }

    fn timed_out(&mut self, now: Instant, waiting_at: Option<i64>) -> bool {
        let Some(position) = waiting_at else {
            self.waiting = None;
            return false;
        };
        if let Some((since, previous)) = self.waiting
            && previous == position
        {
            return now.duration_since(since) >= Duration::from_secs(25);
        }
        self.waiting = Some((now, position));
        false
    }
}

#[test]
fn buffering_reconnects_once_then_bounds_a_stuck_reload() {
    use StallAction::*;
    let mut stall = VideoStall::default();
    let start = Instant::now();
    let mut stats = crate::mpv::MpvPlaybackStats {
        is_playing: true,
        is_buffering: true,
        timeline_ms: Some(12_000),
        ..Default::default()
    };
    let mut poll = |seconds, loading, stats: &_| {
        stall.observe(start + Duration::from_secs(seconds), loading, stats, 12_000)
    };
    assert_eq!(poll(0, false, &stats), Wait);
    stats.timeline_ms = Some(13_000);
    assert_eq!(poll(24, false, &stats), Wait);
    assert_eq!(poll(48, false, &stats), Wait);
    assert_eq!(poll(49, false, &stats), Reconnect);
    let loading = Default::default();
    assert_eq!(poll(50, true, &loading), Wait);
    assert_eq!(poll(74, true, &loading), Wait);
    assert_eq!(poll(75, true, &loading), Fail);
}

#[test]
fn pause_eof_progress_and_errors_cancel_buffering_timeout() {
    use crate::mpv::MpvPlaybackStats;
    let buffering = MpvPlaybackStats {
        is_playing: true,
        is_buffering: true,
        ..Default::default()
    };
    for reset in [
        MpvPlaybackStats {
            is_playing: false,
            ..buffering.clone()
        },
        MpvPlaybackStats {
            eof_reached: true,
            ..buffering.clone()
        },
        MpvPlaybackStats {
            is_buffering: false,
            ..buffering.clone()
        },
        MpvPlaybackStats {
            error: Some("failed".into()),
            ..buffering.clone()
        },
    ] {
        let mut stall = VideoStall::default();
        let start = Instant::now();
        for (seconds, stats) in [(0, &buffering), (25, &reset), (60, &buffering)] {
            assert_eq!(
                stall.observe(start + Duration::from_secs(seconds), false, stats, 0),
                StallAction::Wait
            );
        }
    }
}

struct OpeningVideo {
    launch: VideoLaunch,
    video: ActiveVideoState,
    restore: Option<crate::player_actions::PlaybackRestore>,
}

fn stage_video_open(video_active: bool, audio_active: bool, launch: &VideoLaunch) -> bool {
    video_active || audio_active || !matches!(launch, VideoLaunch::Direct)
}

#[test]
fn queued_first_open_waits_for_the_same_confirmation_as_audio_and_video_replacements() {
    assert!(stage_video_open(false, true, &VideoLaunch::Direct));
    assert!(stage_video_open(true, false, &VideoLaunch::Direct));
    assert!(stage_video_open(
        false,
        false,
        &VideoLaunch::queued(1, false, None)
    ));
    assert!(!stage_video_open(false, false, &VideoLaunch::Direct));
}

// A queued rollback still owns the previous error until FILE_LOADED.
fn settle_reopen(
    reopening: &mut bool,
    displayed: &mut Option<String>,
    loading: bool,
    failed: bool,
) -> bool {
    if !*reopening || loading {
        return false;
    }
    *reopening = false;
    !failed && displayed.take().is_some()
}

#[test]
fn rollback_only_retires_the_displayed_error_after_successful_open() {
    let mut reopening = true;
    let mut error = Some("previous".to_string());
    assert!(!settle_reopen(&mut reopening, &mut error, true, false));
    assert!(reopening && error.is_some());
    assert!(!settle_reopen(&mut reopening, &mut error, false, true));
    assert!(!reopening && error.is_some());
    assert!(!settle_reopen(&mut reopening, &mut error, false, false));
    reopening = true;
    assert!(settle_reopen(&mut reopening, &mut error, false, false));
    assert!(error.is_none());
}

struct PendingPlexMetadata {
    request: std::rc::Rc<()>,
    scope: PlexMetadataScope,
    deferred: bool,
}

struct Progress {
    owner: cinlum_core::ProgressOwner,
    item: String,
    position: i64,
    duration: i64,
    state: &'static str,
}

fn audio_step_index(current: usize, len: usize, delta: isize) -> Option<usize> {
    current
        .checked_add_signed(delta)
        .filter(|index| *index < len)
}

#[test]
fn audio_steps_require_an_in_bounds_destination_before_finishing() {
    assert_eq!(audio_step_index(0, 1, 1), None);
    assert_eq!(audio_step_index(2, 3, 1), None);
    assert_eq!(audio_step_index(0, 3, -1), None);
    assert_eq!(audio_step_index(1, 3, 1), Some(2));
    assert_eq!(audio_step_index(1, 3, -1), Some(0));
}

// Preparation and optimistic seeks are not observations of the playback clock.
fn observe_timeline(confirmed: &mut Option<i64>, stats: &crate::mpv::MpvPlaybackStats) -> bool {
    let first = confirmed.is_none();
    if stats.error.is_some() || (first && !stats.running && !stats.eof_reached) {
        return false;
    }
    let Some(position) = (stats.eof_reached && stats.duration_ms > 0)
        .then_some(stats.duration_ms)
        .or(stats.timeline_ms)
    else {
        return false;
    };
    *confirmed = Some(position);
    first
}

// mpv keeps EOF set while the final frame is visible. Once the stop has
// consumed the clock, only actual playback can begin a new session.
fn observe_video_clock(
    confirmed: &mut Option<i64>,
    ended: &mut bool,
    stats: &crate::mpv::MpvPlaybackStats,
) -> bool {
    if *ended && !stats.running {
        return false;
    }
    let started = observe_timeline(confirmed, stats);
    if started {
        *ended = false;
    }
    started
}

// Transport commands update the controls optimistically. Publish only
// transitions sampled from mpv, including remote and sleep timer changes.
fn discord_transition(
    published: &mut Option<bool>,
    enabled: bool,
    stats: &crate::mpv::MpvPlaybackStats,
    confirmed: Option<i64>,
    duration: i64,
) -> Option<(bool, Option<i64>)> {
    if !enabled || stats.eof_reached || stats.error.is_some() {
        *published = None;
        return None;
    }
    let position = confirmed?;
    if *published == Some(stats.is_playing)
        || (stats.is_playing && (!stats.running || stats.timeline_ms.is_none()))
    {
        return None;
    }
    *published = Some(stats.is_playing);
    let remaining =
        (stats.is_playing && duration > position).then(|| duration.saturating_sub(position) / 1000);
    Some((stats.is_playing, remaining))
}

#[test]
fn discord_follows_confirmed_pause_and_recomputes_resume_countdown() {
    let mut state = None;
    let mut stats = crate::mpv::MpvPlaybackStats {
        is_playing: true,
        running: true,
        timeline_ms: Some(5_000),
        ..Default::default()
    };
    let mut sample = |enabled, st: &crate::mpv::MpvPlaybackStats| {
        discord_transition(&mut state, enabled, st, st.timeline_ms, 60_000)
    };
    assert_eq!(sample(true, &stats), Some((true, Some(55))));
    stats.running = false;
    assert_eq!(sample(true, &stats), None);
    stats.is_playing = false;
    assert_eq!(sample(true, &stats), Some((false, None)));
    assert_eq!(sample(true, &stats), None);
    stats.timeline_ms = Some(25_000);
    stats.is_playing = true;
    assert_eq!(sample(true, &stats), None);
    stats.running = true;
    assert_eq!(sample(true, &stats), Some((true, Some(35))));
    assert_eq!(sample(false, &stats), None);
    assert_eq!(sample(true, &stats), Some((true, Some(35))));
    stats.eof_reached = true;
    assert_eq!(sample(true, &stats), None);
}

fn consume_video_eof(confirmed: &mut Option<i64>, ended: &mut bool, duration: i64) -> Option<i64> {
    let position = confirmed.take()?;
    *ended = true;
    Some(if duration > 0 { duration } else { position })
}

impl Progress {
    fn video(v: &ActiveVideoState, state: &'static str) -> Option<Self> {
        Self::video_at(v, state, v.confirmed_ms?)
    }

    fn video_at(v: &ActiveVideoState, state: &'static str, position: i64) -> Option<Self> {
        if v.item.media_type == MediaType::Channel
            || (v.duration_ms <= 0 && !matches!(state, "started" | "stopped"))
        {
            return None;
        }
        Some(Self {
            owner: v.session.progress_owner.clone()?,
            item: v.item.id.clone(),
            position,
            duration: v.duration_ms,
            state,
        })
    }

    fn audio(a: &ActiveAudioState, state: &'static str) -> Option<Self> {
        if a.player.is_none() || (a.duration_ms <= 0 && !matches!(state, "started" | "stopped")) {
            return None;
        }
        let track = a.current_track()?;
        if track.media_type == MediaType::Channel {
            return None;
        }
        Some(Self {
            owner: a.progress_owner.clone()?,
            item: track.id.clone(),
            position: a.confirmed_ms?,
            duration: a.duration_ms,
            state,
        })
    }

    // Play Offline prepares the replacement before retiring the player.
    // Preview the Stop that retirement will submit, without staging it early:
    // a failed video transition must leave the previous session running.
    fn download_session(
        engine: &CinlumEngine,
        row: cinlum_core::DownloadItem,
        server: Option<&ServerConnection>,
        audio: Option<Self>,
        video: Option<Self>,
    ) -> Option<(MediaItem, cinlum_core::PlaybackSessionInfo)> {
        let retiring = if row.media_type == MediaType::Track {
            audio
        } else {
            video
        };
        crate::playback::download_session(row, server, |owner, item| {
            if let Some(stop) = retiring
                && stop.owner == owner
                && stop.item == item
                && stop.duration > 0
                && stop.position >= 0
            {
                return if stop.position >= stop.duration {
                    0
                } else {
                    stop.position
                };
            }
            engine.download_resume_position(owner, item)
        })
    }

    async fn deliver(
        self,
        engine: Arc<CinlumEngine>,
        id: Option<cinlum_core::engine::StagedProgress>,
    ) {
        let Some(id) = id else {
            debug_assert!(matches!(self.state, "started" | "stopped"));
            if engine
                .report_playback_progress(
                    self.owner,
                    self.item,
                    self.position,
                    self.duration,
                    self.state.into(),
                )
                .await
                .is_err()
            {
                tracing::warn!("Playback session notification failed");
            }
            return;
        };
        if engine
            .deliver_playback_progress(
                id,
                self.owner,
                self.item,
                self.position,
                self.duration,
                self.state.into(),
            )
            .await
            .is_err()
        {
            tracing::warn!("Playback progress delivery deferred");
        }
    }
}

const WATCH_QUEUED: &str = "Watched status saved locally. Cinlum will retry automatically.";

const WATCH_RECEIPT_FAILED: &str = "The server saved your watched status. Cinlum will retry because it couldn't save the confirmation.";

const WATCHLIST_ADDED: &str = "Added to Watchlist";
const WATCHLIST_REMOVED: &str = "Removed from Watchlist";

fn expire_watchlist_toast(
    toast: &mut Option<String>,
    deadline: &mut Option<Instant>,
    now: Instant,
) -> bool {
    if !deadline.is_some_and(|end| now >= end) {
        return false;
    }
    *deadline = None;
    if matches!(toast.as_deref(), Some(WATCHLIST_ADDED | WATCHLIST_REMOVED)) {
        *toast = None;
        return true;
    }
    false
}

#[test]
fn watchlist_toast_expires_only_after_the_latest_action_and_preserves_other_notices() {
    let now = Instant::now();
    for message in [WATCHLIST_ADDED, WATCHLIST_REMOVED] {
        let mut toast = Some(message.into());
        let mut deadline = Some(now + Duration::from_secs(3));
        assert!(!expire_watchlist_toast(&mut toast, &mut deadline, now));
        assert_eq!(toast.as_deref(), Some(message));
        assert!(expire_watchlist_toast(
            &mut toast,
            &mut deadline,
            now + Duration::from_secs(3)
        ));
        assert!(toast.is_none() && deadline.is_none());
    }
    for replacement in [
        None,
        Some(WATCH_QUEUED.to_owned()),
        Some("Link copied".to_owned()),
    ] {
        let mut toast = replacement.clone();
        let mut deadline = Some(now);
        assert!(!expire_watchlist_toast(&mut toast, &mut deadline, now));
        assert_eq!(toast, replacement);
        assert!(deadline.is_none());
    }
}

fn is_watch_notice(toast: Option<&str>) -> bool {
    matches!(toast, Some(WATCH_QUEUED | WATCH_RECEIPT_FAILED))
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum WatchNoticeCheck {
    ReceiptFailed,
    Queued,
    Lagged,
    Terminal(bool),
}

// Callbacks can arrive out of order. A newer journal entry supersedes
// pending feedback, but only a provider confirmation replaces a confirmation.
#[derive(Default)]
struct WatchSubmissions(Vec<WatchSubmission>);

struct WatchSubmission {
    choice: WatchedChoice,
    check: WatchNoticeCheck,
    replaced_by: Option<String>,
}

impl WatchSubmissions {
    fn start(&mut self, choice: WatchedChoice) {
        self.0.push(WatchSubmission {
            choice,
            check: WatchNoticeCheck::Queued,
            replaced_by: None,
        });
    }

    fn replay(&mut self, choice: &WatchedChoice, check: WatchNoticeCheck) {
        let confirmed = matches!(
            check,
            WatchNoticeCheck::ReceiptFailed | WatchNoticeCheck::Terminal(true)
        );
        if confirmed {
            self.0
                .retain(|entry| entry.replaced_by.as_ref() != Some(&choice.request_id));
        }
        if let Some(index) = self.0.iter().position(|entry| entry.choice == *choice) {
            self.0[index].check = check;
            self.supersede_before(index, choice, confirmed);
        }
    }

    fn supersede_before(&mut self, index: usize, choice: &WatchedChoice, confirmed: bool) {
        for i in (0..index).rev() {
            let other = &mut self.0[i];
            if other.choice.owner == choice.owner && other.choice.item_id == choice.item_id {
                if confirmed {
                    self.0.remove(i);
                } else {
                    other.replaced_by = Some(choice.request_id.clone());
                }
            }
        }
    }

    fn replaced(&self, choice: &WatchedChoice) -> bool {
        self.0
            .iter()
            .any(|entry| entry.choice == *choice && entry.replaced_by.is_some())
    }

    fn finish(&mut self, choice: &WatchedChoice, confirmed: bool) -> Option<WatchNoticeCheck> {
        let index = self.0.iter().position(|entry| entry.choice == *choice)?;
        let entry = self.0.remove(index);
        if confirmed {
            self.supersede_before(index, choice, true);
        } else if entry.replaced_by.is_some() {
            return None;
        }
        Some(entry.check)
    }

    fn queued(&mut self, choice: &WatchedChoice) -> Option<WatchNoticeCheck> {
        let index = self.0.iter().position(|entry| entry.choice == *choice)?;
        if self.0[index].replaced_by.is_none() {
            self.supersede_before(index, choice, false);
        }
        self.finish(choice, false)
    }
}

#[derive(Default)]
struct WatchNotices {
    entries: Vec<WatchNotice>,
    // A journal read may retire the notice before the resend result arrives.
    accepted: Vec<WatchedChoice>,
}

struct WatchNotice {
    choice: WatchedChoice,
    check: Option<WatchNoticeCheck>,
    receipt_failed: bool,
    deferred: bool,
}

impl WatchNotices {
    fn queue(&mut self, choice: WatchedChoice, check: WatchNoticeCheck) {
        if check == WatchNoticeCheck::ReceiptFailed && !self.accepted.contains(&choice) {
            self.accepted.push(choice.clone());
        }
        self.entries
            .retain(|n| n.choice.owner != choice.owner || n.choice.item_id != choice.item_id);
        self.entries.push(WatchNotice {
            choice,
            check: Some(check),
            receipt_failed: false,
            deferred: false,
        });
    }

    fn replay(
        &mut self,
        choice: &WatchedChoice,
        check: WatchNoticeCheck,
        submissions: &mut WatchSubmissions,
        error: &mut Option<String>,
    ) {
        // Rejection is published after the journal removal. A background
        // read may already have retired the notice before this event arrives.
        let accepted = self.accepted.contains(choice);
        if check == WatchNoticeCheck::ReceiptFailed && !accepted {
            self.accepted.push(choice.clone());
        }
        if let WatchNoticeCheck::Terminal(success) = check {
            self.accepted.retain(|known| known != choice);
            if !success {
                *error = Some(if accepted {
                    "The server accepted the watched change earlier but rejected the retry. Check the current watched status on the server."
                } else {
                    "The server rejected a watched change. Cinlum stopped retrying it."
                }.into());
            }
        }
        submissions.replay(choice, check.clone());
        if let Some(notice) = self.entries.iter_mut().find(|n| n.choice == *choice) {
            notice.check = Some(check);
        }
    }

    fn recheck(&mut self) {
        for notice in &mut self.entries {
            notice.check.get_or_insert(WatchNoticeCheck::Lagged);
        }
    }

    fn periodic_recheck(&mut self, now: Instant, next: &mut Instant, detail_pending: bool) -> bool {
        if now < *next || (self.entries.is_empty() && !detail_pending) {
            return false;
        }
        *next = now + Duration::from_secs(5);
        self.recheck();
        detail_pending
    }

    fn pending(&self) -> Vec<(WatchedChoice, WatchNoticeCheck)> {
        self.entries
            .iter()
            .filter_map(|n| Some((n.choice.clone(), n.check.clone()?)))
            .collect()
    }

    fn reconcile(
        &mut self,
        expected: (WatchedChoice, WatchNoticeCheck),
        pending: cinlum_core::error::Result<bool>,
        toast: &mut Option<String>,
    ) {
        // Ignore failed reads and responses overtaken by a newer replay.
        let Ok(pending) = pending else { return };
        let (choice, check) = expected;
        let Some(index) = self
            .entries
            .iter()
            .position(|n| n.choice == choice && n.check.as_ref() == Some(&check))
        else {
            return;
        };
        if pending {
            let notice = &mut self.entries[index];
            notice.check = None;
            if check == WatchNoticeCheck::ReceiptFailed {
                notice.receipt_failed = true;
            }
            if matches!(
                check,
                WatchNoticeCheck::Queued | WatchNoticeCheck::ReceiptFailed
            ) {
                notice.deferred = true;
                self.show_deferred(toast);
            }
            return;
        }
        self.entries.remove(index);
        if is_watch_notice(toast.as_deref()) || toast.is_none() {
            *toast = if !self.entries.is_empty() {
                Some(self.pending_message().into())
            } else if check == WatchNoticeCheck::Terminal(true) {
                Some("Watched status synced.".into())
            } else {
                None
            };
        }
    }

    fn show_deferred(&mut self, toast: &mut Option<String>) {
        if (toast.is_none() || is_watch_notice(toast.as_deref()))
            && self.entries.iter().any(|n| n.deferred)
        {
            *toast = Some(self.pending_message().into());
            for notice in &mut self.entries {
                notice.deferred = false;
            }
        }
    }

    fn pending_message(&self) -> &'static str {
        if self.entries.iter().any(|n| n.receipt_failed) {
            WATCH_RECEIPT_FAILED
        } else {
            WATCH_QUEUED
        }
    }
}

#[test]
fn replay_settles_only_the_matching_watch_notice() {
    let choice = WatchedChoice {
        request_id: "first".into(),
        owner: cinlum_core::ProgressOwner {
            profile_id: "viewer".into(),
            server_id: "server".into(),
            account: "member".into(),
        },
        item_id: "movie".into(),
        watched: true,
    };
    let replacement = WatchedChoice {
        request_id: "replacement".into(),
        watched: false,
        ..choice.clone()
    };
    let mut submissions = WatchSubmissions::default();
    submissions.start(choice.clone());
    submissions.start(replacement.clone());
    submissions.replay(&choice, WatchNoticeCheck::Terminal(false));
    submissions.finish(&replacement, false);
    assert_eq!(
        submissions.finish(&choice, true),
        Some(WatchNoticeCheck::Terminal(false))
    );
    submissions.start(choice.clone());
    submissions.start(replacement.clone());
    assert_eq!(
        submissions.finish(&replacement, true),
        Some(WatchNoticeCheck::Queued)
    );
    assert_eq!(submissions.finish(&choice, true), None);
    submissions.start(choice.clone());
    submissions.start(replacement.clone());
    submissions.replay(&replacement, WatchNoticeCheck::Terminal(true));
    assert_eq!(submissions.finish(&choice, true), None);
    assert_eq!(
        submissions.finish(&replacement, true),
        Some(WatchNoticeCheck::Terminal(true))
    );

    for accepted in [false, true] {
        submissions.start(choice.clone());
        submissions.start(replacement.clone());
        assert_eq!(
            submissions.queued(&replacement),
            Some(WatchNoticeCheck::Queued)
        );
        submissions.replay(&replacement, WatchNoticeCheck::Terminal(accepted));
        assert_eq!(submissions.finish(&choice, true).is_some(), !accepted);
    }
    submissions.start(choice.clone());
    submissions.start(replacement.clone());
    submissions.queued(&replacement);
    assert!(submissions.replaced(&choice));
    assert!(submissions.queued(&choice).is_none());
    let mut notices = WatchNotices::default();
    let mut toast = None;
    let mut error = None;
    notices.queue(choice.clone(), WatchNoticeCheck::Queued);
    let queued = notices.pending().pop().unwrap();
    notices.reconcile(
        queued.clone(),
        Err(cinlum_core::CinlumError::Storage {
            message: "busy".into(),
        }),
        &mut toast,
    );
    assert_eq!(notices.pending(), vec![queued.clone()]);
    notices.reconcile(queued.clone(), Ok(true), &mut toast);
    assert_eq!(toast.as_deref(), Some(WATCH_QUEUED));
    // A second process can retire the journal entry without sending us
    // a local event. Recheck on a timer, never on every frame.
    let now = Instant::now();
    let mut next = now + Duration::from_secs(5);
    notices.periodic_recheck(now, &mut next, false);
    assert!(notices.pending().is_empty());
    let due = next;
    assert!(notices.periodic_recheck(due, &mut next, true));
    notices.reconcile(
        (choice.clone(), WatchNoticeCheck::Lagged),
        Ok(false),
        &mut toast,
    );
    assert!(notices.entries.is_empty() && toast.is_none());
    notices.queue(choice.clone(), WatchNoticeCheck::Queued);
    notices.reconcile(queued.clone(), Ok(true), &mut toast);
    let second = WatchedChoice {
        request_id: "second".into(),
        item_id: "episode".into(),
        ..choice.clone()
    };
    notices.queue(second.clone(), WatchNoticeCheck::ReceiptFailed);
    notices.reconcile(
        (second.clone(), WatchNoticeCheck::ReceiptFailed),
        Ok(true),
        &mut toast,
    );
    assert_eq!(toast.as_deref(), Some(WATCH_RECEIPT_FAILED));
    assert_eq!(notices.entries.len(), 2);
    toast = Some("Screenshot saved".into());
    notices.replay(
        &choice,
        WatchNoticeCheck::Terminal(false),
        &mut submissions,
        &mut error,
    );
    notices.recheck();
    notices.reconcile(queued, Ok(false), &mut toast);
    assert_eq!(notices.entries.len(), 2);
    notices.reconcile(
        (choice.clone(), WatchNoticeCheck::Terminal(false)),
        Ok(false),
        &mut toast,
    );
    assert!(error.unwrap().contains("rejected"));
    assert_eq!(toast.as_deref(), Some("Screenshot saved"));
    assert_eq!(notices.entries.len(), 1);
    assert_eq!(notices.entries[0].choice, second);
    notices.queue(choice.clone(), WatchNoticeCheck::Queued);
    notices.queue(replacement.clone(), WatchNoticeCheck::Terminal(true));
    assert_eq!(notices.entries.len(), 2);
    assert_eq!(notices.entries[1].choice, replacement);
    notices.reconcile(
        (replacement, WatchNoticeCheck::Terminal(true)),
        Ok(false),
        &mut toast,
    );
    notices.queue(choice.clone(), WatchNoticeCheck::Queued);
    notices.reconcile(
        (choice.clone(), WatchNoticeCheck::Queued),
        Ok(true),
        &mut toast,
    );
    assert_eq!(toast.as_deref(), Some("Screenshot saved"));
    toast = None;
    notices.show_deferred(&mut toast);
    assert_eq!(toast.as_deref(), Some(WATCH_RECEIPT_FAILED));
    let mut error = None;
    notices.replay(
        &second,
        WatchNoticeCheck::Terminal(false),
        &mut submissions,
        &mut error,
    );
    assert!(error.unwrap().contains("rejected the retry"));
    toast = Some("Screenshot saved".into());
    notices.replay(
        &choice,
        WatchNoticeCheck::ReceiptFailed,
        &mut submissions,
        &mut None,
    );
    notices.reconcile(
        (choice.clone(), WatchNoticeCheck::ReceiptFailed),
        Ok(true),
        &mut toast,
    );
    let mut error = None;
    notices.replay(
        &choice,
        WatchNoticeCheck::Terminal(false),
        &mut submissions,
        &mut error,
    );
    assert!(error.unwrap().contains("rejected the retry"));
    assert_eq!(toast.as_deref(), Some("Screenshot saved"));
}

#[derive(Debug, PartialEq, Eq)]
enum WatchedOutcome {
    Accepted(Option<String>),
    ReceiptFailed,
    Queued,
    InvalidInput(String),
    Rejected,
}

impl From<Result<WatchedDelivery, cinlum_core::CinlumError>> for WatchedOutcome {
    fn from(result: Result<WatchedDelivery, cinlum_core::CinlumError>) -> Self {
        match result {
            Ok(WatchedDelivery::Accepted) => Self::Accepted(None),
            Ok(WatchedDelivery::Queued(_)) => Self::Queued,
            Ok(WatchedDelivery::ReceiptFailed(_)) => Self::ReceiptFailed,
            Err(cinlum_core::CinlumError::WatchedChangeAccepted { message }) => {
                Self::Accepted(Some(message))
            }
            Err(cinlum_core::CinlumError::InvalidInput { message }) => Self::InvalidInput(message),
            Err(_) => Self::Rejected,
        }
    }
}

#[test]
fn watched_cleanup_failure_still_confirms_the_provider_change() {
    use cinlum_core::CinlumError;
    assert_eq!(
        WatchedOutcome::from(Ok(WatchedDelivery::Accepted)),
        WatchedOutcome::Accepted(None)
    );
    assert_eq!(
        WatchedOutcome::from(Ok(WatchedDelivery::ReceiptFailed(
            CinlumError::WatchedChangeAccepted {
                message: "missing receipt".into()
            }
        ))),
        WatchedOutcome::ReceiptFailed
    );
    let message = "Could not acknowledge local history".to_owned();
    assert_eq!(
        WatchedOutcome::from(Err(CinlumError::WatchedChangeAccepted {
            message: message.clone()
        })),
        WatchedOutcome::Accepted(Some(message.clone()))
    );
    assert_eq!(
        WatchedOutcome::from(Ok(WatchedDelivery::Queued(CinlumError::Network {
            message: message.clone()
        }))),
        WatchedOutcome::Queued
    );
    assert_eq!(
        WatchedOutcome::from(Err(CinlumError::Network { message })),
        WatchedOutcome::Rejected
    );
}

// Commit in callback order. Only network delivery is serialized on Tokio.
// A stalled delivery must never delay the final local write during quit.
enum ProgressWork {
    Heartbeat(Instant, Arc<CinlumEngine>, Progress),
    Report(Option<cinlum_core::engine::StagedProgress>, Progress),
    Watched(
        Arc<CinlumEngine>,
        cinlum_core::engine::WatchedChange,
        tokio::sync::oneshot::Sender<WatchedOutcome>,
    ),
}

const PLEX_HEARTBEAT: Duration = Duration::from_secs(5);

struct ProgressQueue {
    sender: tokio::sync::mpsc::UnboundedSender<ProgressWork>,
}

impl ProgressQueue {
    fn new<F>(
        runtime: &tokio::runtime::Handle,
        mut deliver: impl FnMut(Option<cinlum_core::engine::StagedProgress>, Progress) -> F
        + Send
        + 'static,
    ) -> Self
    where
        F: Future<Output = ()> + Send,
    {
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        runtime.spawn(async move {
            while let Some(work) = receiver.recv().await {
                match work {
                    ProgressWork::Report(id, report) => deliver(id, report).await,
                    ProgressWork::Heartbeat(sent, engine, report) => {
                        // Skip stale ticks behind a slow provider. Preserve FIFO with Stop.
                        if sent.elapsed() < PLEX_HEARTBEAT {
                            let _ = engine
                                .plex_heartbeat(
                                    &report.owner,
                                    &report.item,
                                    report.position,
                                    report.duration,
                                    report.state == "playing",
                                )
                                .await;
                        }
                    }
                    ProgressWork::Watched(engine, change, result) => {
                        let _ =
                            result.send(engine.deliver_watched_change_outcome(change).await.into());
                    }
                }
            }
        });
        Self { sender }
    }

    fn watched(
        &self,
        engine: Arc<CinlumEngine>,
        change: cinlum_core::engine::WatchedChange,
    ) -> tokio::sync::oneshot::Receiver<WatchedOutcome> {
        let (sender, result) = tokio::sync::oneshot::channel();
        // A closed queue drops the sender and reports failure to the UI.
        let _ = self
            .sender
            .send(ProgressWork::Watched(engine, change, sender));
        result
    }

    fn enqueue(&self, engine: &CinlumEngine, report: Progress) {
        let id = if report.state == "started" || (report.state == "stopped" && report.duration <= 0)
        {
            None
        } else {
            match engine.stage_playback_progress(
                report.owner.clone(),
                report.item.clone(),
                report.position,
                report.duration,
            ) {
                Ok(id) => Some(id),
                Err(error) => {
                    tracing::warn!("Could not save playback progress: {error}");
                    return;
                }
            }
        };
        if self.sender.send(ProgressWork::Report(id, report)).is_err() {
            tracing::warn!("Playback progress writer stopped unexpectedly");
        }
    }
}

#[derive(Default)]
struct WatchReplay {
    next: Option<Instant>,
    worker: Option<tokio::task::JoinHandle<()>>,
}

impl WatchReplay {
    fn due(&self, now: Instant) -> bool {
        self.next.is_none_or(|next| now >= next)
            && self
                .worker
                .as_ref()
                .is_none_or(|worker| worker.is_finished())
    }

    fn request(
        &mut self,
        now: Instant,
        runtime: &tokio::runtime::Handle,
        engine: Arc<CinlumEngine>,
        profile_id: String,
    ) {
        self.next = Some(now + Duration::from_secs(60));
        self.worker = Some(runtime.spawn(async move {
            // Core also matches every queued row to its original provider account.
            if engine
                .sync_offline_watch_states_for_profile(profile_id)
                .await
                .is_err()
            {
                tracing::warn!("Could not replay saved watch progress. Will retry.");
            }
        }));
    }
}

fn publish_room_video(
    engine: &CinlumEngine,
    video: &mut ActiveVideoState,
) -> Result<(), cinlum_core::CinlumError> {
    let now = Instant::now();
    if video.duration_ms <= 0
        || !video
            .pending_publication
            .as_ref()
            .is_some_and(|p| p.due(now))
    {
        return Ok(());
    }
    if let Some(pending) = video.pending_publication.take() {
        video.pending_publication = pending.attempt(now, engine.wt_state().as_ref(), |target| {
            let mut item = video.item.clone();
            item.duration_ms = video.duration_ms;
            let version = &video.session.version_id;
            target.publish(
                engine,
                item,
                (!version.is_empty() && version != "offline").then(|| version.clone()),
                video.current_time_ms,
            )
        })?;
    }
    Ok(())
}

fn prepare_join(
    engine: &CinlumEngine,
    code: String,
    relay: Option<String>,
    pending: Option<&crate::state::RoomJoin>,
) -> Result<Option<(crate::state::RoomJoin, u64)>, cinlum_core::CinlumError> {
    if code.is_empty() {
        return Ok(None);
    }
    // A failed save can leave the settings form ahead of the persisted relay.
    // Resolve once so the pending identity and reservation always agree.
    let relay = match relay {
        Some(relay) => relay,
        None => engine.get_settings()?.watch_together_relay_url,
    };
    let join = crate::state::RoomJoin::new(&code, &relay);
    if pending == Some(&join) {
        return Ok(None);
    }
    let reservation = engine.wt_prepare_room(Some(code), Some(relay))?;
    Ok(Some((join, reservation)))
}

#[test]
fn manual_join_reserves_the_saved_relay_and_allows_a_different_recent_room() {
    let dir = tempfile::tempdir().unwrap();
    let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
    let mut settings = engine.get_settings().unwrap();
    settings.watch_together_relay_url = "https://a.invalid/".into();
    engine.save_settings(settings.clone()).unwrap();
    settings.watch_together_relay_url = "https://b.invalid".into();
    let (pending, first) = prepare_join(&engine, "K7M-Q2X".into(), None, None)
        .unwrap()
        .unwrap();
    assert!(
        prepare_join(
            &engine,
            "k7mq2x".into(),
            Some("wss://a.invalid/v1/ws".into()),
            Some(&pending)
        )
        .unwrap()
        .is_none()
    );
    assert!(engine.wt_request_latest(first));
    let (_, second) = prepare_join(
        &engine,
        "K7MQ2X".into(),
        Some(settings.watch_together_relay_url),
        Some(&pending),
    )
    .unwrap()
    .unwrap();
    assert!(!engine.wt_request_latest(first));
    assert!(engine.wt_request_latest(second));
}

#[derive(Clone, PartialEq, Eq)]
struct ServiceForm {
    seerr_url: String,
    seerr_key: String,
    consent: Option<String>,
    trakt: String,
    relay: String,
}

impl ServiceForm {
    fn candidate(&self, current: &AppSettings) -> AppSettings {
        let optional = |value: &str| (!value.is_empty()).then(|| value.to_owned());
        AppSettings {
            seerr_url: optional(&self.seerr_url),
            seerr_api_key: optional(&self.seerr_key),
            seerr_http_allowed_url: crate::state::seerr_permission(
                &self.seerr_url,
                self.consent.as_deref(),
            ),
            trakt_client_id: optional(&self.trakt),
            watch_together_relay_url: self.relay.clone(),
            ..current.clone()
        }
    }

    fn retry(&self, current: &Self, settings: &AppSettings) -> Option<AppSettings> {
        (self == current).then(|| current.candidate(settings))
    }
}

#[test]
fn service_retry_requires_unchanged_inputs_and_preserves_other_settings() {
    let form = || ServiceForm {
        seerr_url: "https://service.invalid".into(),
        seerr_key: "fixture".into(),
        consent: None,
        trakt: "client".into(),
        relay: "https://relay.invalid".into(),
    };
    let failed = form();
    let mut settings = AppSettings::default();
    let candidate = failed.candidate(&settings);
    assert_ne!(settings.seerr_url, candidate.seerr_url);
    settings.language_code = "de".into();
    for changed in [
        ServiceForm {
            seerr_url: String::new(),
            ..form()
        },
        ServiceForm {
            seerr_key: String::new(),
            ..form()
        },
        ServiceForm {
            consent: Some("other".into()),
            ..form()
        },
        ServiceForm {
            trakt: String::new(),
            ..form()
        },
        ServiceForm {
            relay: String::new(),
            ..form()
        },
    ] {
        assert!(failed.retry(&changed, &settings).is_none());
    }
    let retry = failed.retry(&form(), &settings).unwrap();
    assert_eq!(retry.language_code, "de");
    assert_eq!(retry.seerr_url, candidate.seerr_url);
    assert_ne!(settings.seerr_url, candidate.seerr_url);
}

#[test]
fn preference_retry_saves_theme_without_an_edited_service_draft() {
    let dir = tempfile::tempdir().unwrap();
    let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
    let mut current = engine.get_settings().unwrap();
    let saved_relay = current.watch_together_relay_url.clone();
    let failed = ServiceForm {
        seerr_url: String::new(),
        seerr_key: String::new(),
        consent: None,
        trakt: String::new(),
        relay: "https://first.invalid".into(),
    };
    current.theme_mode = cinlum_core::ThemeMode::Oled;
    assert!(save_profile_settings(&engine, &current, true).is_err());
    let mut edited = ServiceForm {
        relay: "https://edited.invalid".into(),
        ..failed.clone()
    };
    assert!(failed.retry(&edited, &current).is_none());
    save_profile_settings(&engine, &current, false).unwrap();
    let saved = engine.get_settings().unwrap();
    assert_eq!(saved.theme_mode, cinlum_core::ThemeMode::Oled);
    assert_eq!(saved.watch_together_relay_url, saved_relay);
    edited.relay.clone_from(&failed.relay);
    assert!(failed.retry(&edited, &saved).is_some());
}

fn save_profile_settings(
    engine: &CinlumEngine,
    settings: &AppSettings,
    profile_loading: bool,
) -> anyhow::Result<()> {
    anyhow::ensure!(!profile_loading, "Wait for the profile switch to finish.");
    engine.save_settings(settings.clone())?;
    Ok(())
}

#[test]
fn dismissing_switcher_cannot_save_outgoing_settings_to_incoming_profile() {
    let dir = tempfile::tempdir().unwrap();
    let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
    let mut outgoing = engine.get_settings().unwrap();
    outgoing.language_code = "de".into();
    save_profile_settings(&engine, &outgoing, false).unwrap();
    let next = engine
        .create_profile("Incoming".into(), None, None, None)
        .unwrap();
    engine.switch_profile(next.id, None).unwrap();
    let mut incoming = engine.get_settings().unwrap();
    incoming.language_code = "it".into();
    save_profile_settings(&engine, &incoming, false).unwrap();

    // Core has switched, but the desktop completion callback hasn't run yet.
    let mut modal = Some(ActiveModal::ProfileSwitcher);
    let dialog = crate::state::Refresh::default();
    if dialog.can_dismiss(modal.as_ref(), true) {
        modal = None;
    }
    assert!(matches!(modal, Some(ActiveModal::ProfileSwitcher)));
    outgoing.language_code = "fr".into();
    assert!(save_profile_settings(&engine, &outgoing, true).is_err());
    assert_eq!(engine.get_settings().unwrap().language_code, "it");
    assert!(dialog.can_dismiss(modal.as_ref(), false));
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ShuffleIntent {
    request: u64,
    profile: u64,
    playback: u64,
    album: u64,
    audio: u64,
}

impl ShuffleIntent {
    fn applies(self, current: Self, scene: &Destination, selection: &Destination) -> bool {
        self == current && selection == scene
    }
}

#[test]
fn shuffle_requires_the_same_library_visit_and_playback_intent() {
    let scene = Destination::Library {
        server_id: "s".into(),
        library_id: "l".into(),
    };
    let initial = ShuffleIntent {
        request: 1,
        profile: 2,
        playback: 3,
        album: 4,
        audio: 5,
    };
    assert!(initial.applies(initial, &scene, &scene));
    assert!(!initial.applies(initial, &scene, &Destination::Home));
    for superseded in [
        ShuffleIntent {
            request: 2,
            ..initial
        },
        ShuffleIntent {
            profile: 3,
            ..initial
        },
        ShuffleIntent {
            playback: 4,
            ..initial
        },
        ShuffleIntent {
            album: 5,
            ..initial
        },
        ShuffleIntent {
            audio: 6,
            ..initial
        },
    ] {
        assert!(!initial.applies(superseded, &scene, &scene));
    }
}

pub struct CinlumApp {
    pub engine: Arc<CinlumEngine>,
    pub images: Arc<ImageCache>,
    pub tokio: tokio::runtime::Handle,
    progress_queue: Option<ProgressQueue>,
    watch_replay: WatchReplay,
    watched_replays: tokio::sync::broadcast::Receiver<WatchedReplay>,
    watch_submissions: WatchSubmissions,
    watch_notices: WatchNotices,
    watch_read_busy: bool,
    next_watch_check: Instant,
    watch_read_generation: u64,
    pub focus_handle: FocusHandle,
    pub version_picker_focus: FocusHandle,
    pub first_version_focus: FocusHandle,
    pub main_window: gpui::AnyWindowHandle,

    pub selection: Destination,
    pub hovered_media_card: Option<String>,
    pub media_menu: Option<views::media_menu::Menu>,
    changed_plex_items: HashSet<(PlexMetadataScope, String)>,
    pending_plex_metadata: HashMap<(ProgressOwner, String), PendingPlexMetadata>,
    pub video_queue: crate::state::VideoQueue,
    pub party_selection: Option<MediaItem>,
    pub watchlist_filter: Option<MediaType>,
    pub nav_history: crate::state::NavigationHistory,
    pub admin_tab: AdminTab,
    pub updates: crate::updates::Updates,
    pub settings_tab: SettingsTab,
    pub settings_scroll: gpui::ScrollHandle,
    pub search_generation: u64,
    profile_generation: u64,
    search_task: Option<gpui::Task<()>>,
    pub library_generation: u64,
    shuffle_generation: u64,
    library_load_abort: Option<tokio::task::AbortHandle>,
    startup_libraries: crate::library_cache::StartupLibraries,
    library_cache: crate::library_cache::LibraryCache,
    library_snapshot: Option<crate::library_cache::Snapshot>,
    library_artwork: crate::library_artwork::ArtworkPrefetcher,
    library_artwork_target: Option<(usize, usize, usize, bool)>,
    pub(crate) library_cache_scope: Option<cinlum_core::services::library_cache::LibraryCacheScope>,
    pub pending_library_snapshot: Option<crate::library_cache::Snapshot>,
    library_last_refresh: Instant,
    pub library_grid: velorra::VirtualGridState,
    library_visible_item: usize,
    pub library_scroll_forward: bool,
    library_previous_scroll_y: f32,
    pub library_scroll: gpui::ScrollHandle,
    pub library_scrollbar: ScrollbarState,
    pub home_scroll: gpui::ScrollHandle,
    pub home_scrollbar: ScrollbarState,
    pub settings_scrollbar: ScrollbarState,
    sidebar_scroll: gpui::ScrollHandle,
    sidebar_scrollbar: ScrollbarState,
    pub page_scroll: gpui::ScrollHandle,
    pub page_scrollbar: ScrollbarState,
    pub row_scrolls: std::cell::RefCell<HashMap<String, gpui::ScrollHandle>>,
    pub person_views: HashMap<String, crate::state::PersonViewState>,
    detail_lookup_id: u64,
    seerr_requests: crate::state::SeerrRequests,
    pub catalog_views: HashMap<String, crate::state::CatalogViewState>,
    pub detail_copy_groups: HashMap<(String, String), Vec<cinlum_core::ServerCopyRef>>,

    pub settings: AppSettings,
    pub settings_unsaved: bool,
    failed_service_save: Option<ServiceForm>,
    pub profiles: Vec<UserProfile>,
    pub active_profile: Option<UserProfile>,
    pub servers: Vec<ServerConnection>,
    pub server_statuses: Vec<ServerStatus>,
    pub libraries: Vec<LibrarySection>,
    pub all_hubs: Vec<Hub>,
    pub home_refresh: crate::state::Refresh,
    pub home_refresh_feedback: bool,
    server_home_snapshots: HashMap<String, cinlum_core::ServerHomeSnapshot>,

    pub library_view: LibraryViewState,
    pub detail_view: DetailViewState,
    detail_reads: crate::state::DetailReads,
    detail_cache: HashMap<(String, String), cinlum_core::MediaDetail>,
    pub settings_menu: Option<&'static str>,
    pub secondary: SecondaryData,

    preparing_queue: Option<VideoLaunch>,
    opening_video: Option<OpeningVideo>,
    pub active_video: Option<ActiveVideoState>,
    pub playback_generation: u64,
    pub(crate) thumbnail_worker: crate::player_actions::ThumbnailWorker,
    pub playback_restore: Option<crate::player_actions::PlaybackRestore>,
    pub pip_opening: bool,
    pub pip_generation: u64,
    pub pip_window: Option<gpui::WindowHandle<crate::views::player::FloatingPlayer>>,
    pub pip_closed_subscription: Option<gpui::Subscription>,
    pub mini_player: Option<views::mini_player::MiniPlayerState>,
    pub mini_player_focus: FocusHandle,
    #[cfg(target_os = "macos")]
    pub(crate) video_surface: Option<crate::mpv_surface::MacVideoSurface>,
    #[cfg(target_os = "macos")]
    pub(crate) attached_video_player: Option<usize>,
    #[cfg(target_os = "macos")]
    last_window_controls: Option<(bool, bool, gpui::Size<gpui::Pixels>)>,
    #[cfg(target_os = "macos")]
    last_ambient_rgba: Option<u32>,
    #[cfg(target_os = "macos")]
    last_native_has_frame: bool,
    pub subtitle_query_input: Entity<TextInput>,
    pub subtitle_language_input: Entity<TextInput>,
    pub active_audio: Option<ActiveAudioState>,
    audio_generation: u64,
    album_generation: u64,

    pub modal: Option<ActiveModal>,
    pub dialog_request: crate::state::Refresh,
    pub connect_kind: ServerConnectKind,
    pub plex_auth: PlexAuthFlow,
    pub plex_accounts: Vec<cinlum_core::LinkedPlexAccount>,
    plex_task: Option<gpui::Task<()>>,
    pub wt_allow_everyone: bool,
    room_generation: u64,
    observed_media: Option<RoomMedia>,
    pub toast: Option<String>,
    watchlist_toast_deadline: Option<Instant>,
    toast_deadline: Option<Instant>,
    toast_deadline_message: Option<String>,
    pub error_banner: Option<String>,

    // Reusable GPUI text inputs
    pub search_input: Entity<TextInput>,
    pub search_scroll: gpui::ScrollHandle,
    pub search_scrollbar: ScrollbarState,
    pub server_url_input: Entity<TextInput>,
    pub server_user_input: Entity<TextInput>,
    pub server_pass_input: Entity<TextInput>,
    pub profile_name_input: Entity<TextInput>,
    pub profile_pin_input: Entity<TextInput>,
    pub profile_target: Option<UserProfile>,
    pub pending_link: crate::links::PendingLink,
    link_lookup: Option<tokio::task::AbortHandle>,
    pub profile_error: Option<String>,
    pub profile_loading: bool,
    pub admin_pin_input: Entity<TextInput>,
    pub admin_current_pin_input: Entity<TextInput>,
    pub wt_display_name_input: Entity<TextInput>,
    pub wt_room_code_input: Entity<TextInput>,
    pub admin_new_user_input: Entity<TextInput>,
    pub admin_terminate_reason_input: Entity<TextInput>,
    pub admin_filter_movies_input: Entity<TextInput>,
    pub admin_filter_tv_input: Entity<TextInput>,
    pub admin_filter_music_input: Entity<TextInput>,
    pub seerr_http_consent: Option<String>,
    pub settings_seerr_url_input: Entity<TextInput>,
    pub settings_seerr_key_input: Entity<TextInput>,
    pub remote_pairing: Option<String>,
    pub show_pairing: bool,
    pub settings_trakt_input: Entity<TextInput>,
    pub settings_relay_input: Entity<TextInput>,

    last_admin_poll: Instant,
    last_wt_poll: Instant,
    last_stats_poll: Instant,
    last_plex_heartbeat: Instant,
    _quit_sub: gpui::Subscription,
    _appearance_sub: gpui::Subscription,
}

impl CinlumApp {
    pub fn new(
        engine: Arc<CinlumEngine>,
        images: Arc<ImageCache>,
        tokio: tokio::runtime::Handle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        velorra::stabilize_window_resize(window);
        let settings = engine.get_settings().unwrap_or_default();
        set_palette(cx, palette_for_window(&settings, window));
        let theme_owner = cx.entity().downgrade();
        let appearance_sub = observe_system_theme(window, move |window, cx| {
            let _ = theme_owner.update(cx, |app, cx| {
                set_palette(cx, palette_for_window(&app.settings, window));
                cx.notify();
            });
        });
        let profiles = engine.list_profiles().unwrap_or_default();
        let active_profile = engine.active_profile().ok();
        let servers = engine.list_servers().unwrap_or_default();

        let library_grid = velorra::VirtualGridState::default();
        let search_owner = cx.entity().downgrade();
        let submit_owner = search_owner.clone();
        let search_input = cx.new(move |cx| {
            TextInput::new("Search movies, shows, episodes, people…", cx)
                .with_icon("icons/search.svg")
                .clearable(true)
                .on_change(move |query, _, cx| {
                    let owner = search_owner.clone();
                    let query = query.to_string();
                    cx.defer(move |cx| {
                        let _ = owner.update(cx, |app, cx| app.schedule_search(query, true, cx));
                    });
                })
                .on_submit(move |query, _, cx| {
                    let owner = submit_owner.clone();
                    let query = query.to_string();
                    cx.defer(move |cx| {
                        let _ = owner.update(cx, |app, cx| app.schedule_search(query, false, cx));
                    });
                })
        });
        let server_url_input = cx.new(|cx| {
            TextInput::new("Server URL (e.g. http://192.168.1.10:8096)", cx)
                .with_icon("icons/server.svg")
        });
        let server_user_input =
            cx.new(|cx| TextInput::new("Username", cx).with_icon("icons/user.svg"));
        let server_pass_input = cx.new(|cx| TextInput::new("Password", cx).password());
        let create_owner = cx.entity().downgrade();
        let profile_name_input = cx.new(move |cx| {
            TextInput::new("New profile name", cx).on_submit(move |_, _, cx| {
                let owner = create_owner.clone();
                cx.defer(move |cx| {
                    let _ = owner.update(cx, |app, cx| app.create_local_profile(cx));
                });
            })
        });
        let profile_owner = cx.entity().downgrade();
        let profile_pin_input = cx.new(move |cx| {
            TextInput::new("PIN", cx)
                .password()
                .on_submit(move |_, _, cx| {
                    let owner = profile_owner.clone();
                    cx.defer(move |cx| {
                        let _ = owner.update(cx, |app, cx| app.submit_profile_pin(cx));
                    });
                })
        });
        let admin_pin_input =
            cx.new(|cx| TextInput::new("New Plex PIN (4 digits, optional)", cx).password());
        let admin_current_pin_input =
            cx.new(|cx| TextInput::new("Current Plex PIN", cx).password());
        let default_wt_name = active_profile
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Viewer".into());
        let wt_display_name_input = cx.new(|cx| {
            TextInput::new("Display Name", cx)
                .with_icon("icons/user.svg")
                .with_value(default_wt_name)
        });
        let wt_room_code_input = cx
            .new(|cx| TextInput::new("Room Code (e.g. K7M-Q2X)", cx).with_icon("icons/users.svg"));
        let admin_new_user_input = cx.new(|cx| {
            TextInput::new("Profile Name (e.g. Kids, Guest)", cx).with_icon("icons/user-plus.svg")
        });
        let admin_terminate_reason_input = cx.new(|cx| {
            TextInput::new("Reason shown to viewer", cx)
                .with_value("Stream stopped by server admin")
        });
        let admin_filter_movies_input = cx.new(|cx| {
            TextInput::new("Movie Filter (e.g. contentRating=G,PG,PG-13)", cx)
                .with_icon("icons/film.svg")
        });
        let admin_filter_tv_input = cx.new(|cx| {
            TextInput::new("TV Filter (e.g. contentRating=TV-G,TV-PG)", cx)
                .with_icon("icons/tv.svg")
        });
        let admin_filter_music_input =
            cx.new(|cx| TextInput::new("Music Filter (optional)", cx).with_icon("icons/music.svg"));
        let services_owner = cx.entity().downgrade();
        let settings_seerr_url_input = cx.new(|cx| {
            TextInput::new("Seerr URL (https://seerr.example.com)", cx)
                .with_icon("icons/plug.svg")
                .with_value(settings.seerr_url.clone().unwrap_or_default())
                .on_change(move |_, _, cx| {
                    let owner = services_owner.clone();
                    cx.defer(move |cx| {
                        let _ = owner.update(cx, |app, cx| {
                            app.seerr_http_consent = None;
                            cx.notify();
                        });
                    });
                })
        });
        let owner = cx.entity().downgrade();
        let service_changed = move |_: &str, _: &mut Window, cx: &mut Context<TextInput>| {
            let owner = owner.clone();
            cx.defer(move |cx| {
                let _ = owner.update(cx, |app, cx| {
                    if app.failed_service_save.is_some() {
                        cx.notify();
                    }
                });
            });
        };
        let settings_seerr_key_input = cx.new(|cx| {
            TextInput::new("Seerr API Key", cx)
                .password()
                .with_value(settings.seerr_api_key.clone().unwrap_or_default())
                .on_change(service_changed.clone())
        });
        let settings_trakt_input = cx.new(|cx| {
            TextInput::new("Trakt client ID (optional)", cx)
                .with_value(settings.trakt_client_id.clone().unwrap_or_default())
                .on_change(service_changed.clone())
        });
        let settings_relay_input = cx.new(|cx| {
            TextInput::new("Custom Watch Together Relay (optional)", cx)
                .with_icon("icons/users.svg")
                .with_value(settings.watch_together_relay_url.clone())
                .on_change(service_changed.clone())
        });

        let quit_sub = cx.on_app_quit(|app, _| {
            app.stop_remote();
            app.engine.clear_discord_presence();
            app.opening_video = None;
            app.search_task = None;
            app.playback_generation = app.playback_generation.wrapping_add(1);
            app.audio_generation = app.audio_generation.wrapping_add(1);
            let video = app.active_video.take().and_then(|v| {
                if let Some(player) = &v.player {
                    player.stop_immediately();
                }
                Progress::video(&v, "stopped")
            });
            let audio = app.active_audio.take().and_then(|a| {
                if let Some(player) = &a.player {
                    player.stop_immediately();
                }
                Progress::audio(&a, "stopped")
            });
            app.submit_progress(video);
            app.submit_progress(audio);
            app.progress_queue.take();
            std::future::ready(())
        });

        let progress_engine = engine.clone();
        let progress_queue = ProgressQueue::new(&tokio, move |id, report| {
            report.deliver(progress_engine.clone(), id)
        });
        let mut app = Self {
            watched_replays: engine.subscribe_watched_replays(),
            watch_submissions: WatchSubmissions::default(),
            watch_notices: WatchNotices::default(),
            watch_read_busy: false,
            next_watch_check: Instant::now(),
            watch_read_generation: 0,
            engine,
            images,
            tokio,
            progress_queue: Some(progress_queue),
            watch_replay: Default::default(),
            focus_handle: cx.focus_handle(),
            version_picker_focus: cx.focus_handle().tab_stop(true),
            first_version_focus: cx.focus_handle().tab_stop(true),
            main_window: window.window_handle(),
            selection: Destination::Home,
            hovered_media_card: None,
            media_menu: None,
            changed_plex_items: Default::default(),
            pending_plex_metadata: Default::default(),
            video_queue: Default::default(),
            party_selection: None,
            watchlist_filter: None,
            nav_history: Default::default(),
            admin_tab: AdminTab::NowPlaying,
            updates: crate::updates::Updates::new(),
            settings_tab: SettingsTab::General,
            settings_scroll: gpui::ScrollHandle::new(),
            search_generation: 0,
            profile_generation: 0,
            search_task: None,
            library_generation: 0,
            shuffle_generation: 0,
            library_load_abort: None,
            startup_libraries: Default::default(),
            library_cache: Default::default(),
            library_cache_scope: None,
            library_snapshot: None,
            library_artwork: Default::default(),
            library_artwork_target: None,
            pending_library_snapshot: None,
            library_last_refresh: Instant::now(),
            library_scroll: library_grid.scroll_handle(),
            library_grid,
            library_visible_item: 0,
            library_scroll_forward: true,
            library_previous_scroll_y: 0.0,
            library_scrollbar: Default::default(),
            home_scroll: Default::default(),
            home_scrollbar: Default::default(),
            settings_scrollbar: Default::default(),
            sidebar_scroll: Default::default(),
            sidebar_scrollbar: Default::default(),
            page_scroll: Default::default(),
            page_scrollbar: Default::default(),
            row_scrolls: Default::default(),
            person_views: HashMap::new(),
            detail_lookup_id: 0,
            seerr_requests: crate::state::SeerrRequests::for_settings(&settings),
            catalog_views: HashMap::new(),
            detail_copy_groups: HashMap::new(),
            seerr_http_consent: settings.seerr_http_allowed_url.clone(),
            settings,
            settings_unsaved: false,
            failed_service_save: None,
            profiles,
            active_profile,
            servers,
            server_statuses: Vec::new(),
            libraries: Vec::new(),
            all_hubs: Vec::new(),
            home_refresh: Default::default(),
            home_refresh_feedback: false,
            server_home_snapshots: HashMap::new(),
            library_view: LibraryViewState::default(),
            detail_view: DetailViewState::default(),
            detail_cache: HashMap::new(),
            detail_reads: Default::default(),
            settings_menu: None,
            secondary: SecondaryData::default(),
            preparing_queue: None,
            opening_video: None,
            active_video: None,
            playback_generation: 0,
            thumbnail_worker: Default::default(),
            playback_restore: None,
            pip_window: None,
            pip_opening: false,
            pip_generation: 0,
            mini_player: None,
            mini_player_focus: cx.focus_handle(),
            pip_closed_subscription: None,
            #[cfg(target_os = "macos")]
            video_surface: None,
            #[cfg(target_os = "macos")]
            attached_video_player: None,
            #[cfg(target_os = "macos")]
            last_window_controls: None,
            #[cfg(target_os = "macos")]
            last_ambient_rgba: None,
            #[cfg(target_os = "macos")]
            last_native_has_frame: false,
            subtitle_query_input: cx.new(|cx| {
                TextInput::new("Search subtitle title...", cx)
                    .with_icon("icons/search.svg")
                    .clearable(true)
            }),
            subtitle_language_input: cx.new(|cx| {
                TextInput::new("Language code", cx)
                    .with_icon("icons/subtitles.svg")
                    .with_value("en")
            }),
            active_audio: None,
            audio_generation: 0,
            album_generation: 0,
            modal: None,
            dialog_request: Default::default(),
            connect_kind: ServerConnectKind::Plex,
            plex_auth: PlexAuthFlow::default(),
            plex_accounts: Vec::new(),
            plex_task: None,
            wt_allow_everyone: false,
            room_generation: 0,
            observed_media: None,
            toast: None,
            watchlist_toast_deadline: None,
            toast_deadline: None,
            toast_deadline_message: None,
            error_banner: None,
            search_input,
            search_scroll: gpui::ScrollHandle::new(),
            search_scrollbar: Default::default(),
            server_url_input,
            server_user_input,
            server_pass_input,
            profile_name_input,
            profile_pin_input,
            profile_target: None,
            pending_link: Default::default(),
            link_lookup: None,
            profile_error: None,
            profile_loading: false,
            admin_pin_input,
            admin_current_pin_input,
            wt_display_name_input,
            wt_room_code_input,
            admin_new_user_input,
            admin_terminate_reason_input,
            admin_filter_movies_input,
            admin_filter_tv_input,
            admin_filter_music_input,
            settings_seerr_url_input,
            settings_seerr_key_input,
            remote_pairing: None,
            show_pairing: false,
            settings_trakt_input,
            settings_relay_input,
            last_admin_poll: Instant::now(),
            last_wt_poll: Instant::now(),
            last_stats_poll: Instant::now(),
            last_plex_heartbeat: Instant::now(),
            _quit_sub: quit_sub,
            _appearance_sub: appearance_sub,
        };

        // Load cached home immediately so startup feels instantaneous
        app.refresh_home(true, cx);
        app.restore_remote(cx);
        app.hydrate_cached_home();
        app.queue_startup_libraries();
        crate::updates::check_on_startup(&mut app, cx);
        app.refresh_profile_avatars(cx);
        app.secondary.refresh_downloads(app.engine.list_downloads());
        app.secondary
            .refresh_rooms(app.engine.wt_list_recent_rooms());
        app.start_frame_and_event_loop(window, cx);
        app
    }

    /// Background GPUI tick loop: pumps live video frames (~60fps while playing), updates playback stats,
    /// drains deep links, syncs Watch Together events, and auto-refreshes Plex Server Admin Now Playing.
    fn start_frame_and_event_loop(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |weak, cx| {
            loop {
                let fast_tick = weak
                    .read_with(cx, |app, _| {
                        if app.pip_window.is_some() {
                            return false;
                        }
                        let Some(v) = &app.active_video else {
                            return false;
                        };
                        let native = v
                            .player
                            .as_ref()
                            .is_some_and(|player| player.uses_native_surface());
                        if !native {
                            return true;
                        }
                        // On macOS zero-copy Core Animation handles video frames off the main thread.
                        // Only tick fast while waiting for startup or animating the play/pause pulse.
                        v.playback_feedback.is_some()
                            || !v.has_frame()
                            || v.player.as_ref().is_some_and(|player| player.is_loading())
                    })
                    .unwrap_or(false);
                let delay = if fast_tick {
                    Duration::from_millis(16)
                } else {
                    Duration::from_millis(160)
                };
                cx.background_executor().timer(delay).await;

                let keep_going = weak
                    .update_in(cx, |app, window, cx| {
                        app.on_tick(window, cx);
                    })
                    .is_ok();
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn on_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        if expire_watchlist_toast(&mut self.toast, &mut self.watchlist_toast_deadline, now) {
            self.watch_notices.show_deferred(&mut self.toast);
            cx.notify();
        }
        // Ordinary confirmations are transient. Watch-status notices have a
        // separate lifecycle because they remain visible until acknowledged.
        if self.toast.is_none() {
            self.toast_deadline = None;
            self.toast_deadline_message = None;
        } else if !is_watch_notice(self.toast.as_deref()) && self.watchlist_toast_deadline.is_none()
        {
            let message_changed = self.toast_deadline_message.as_deref() != self.toast.as_deref();
            if message_changed || self.toast_deadline.is_none() {
                self.toast_deadline_message = self.toast.clone();
                self.toast_deadline = Some(now + Duration::from_secs(3));
            } else if self.toast_deadline.is_some_and(|deadline| now >= deadline) {
                self.toast = None;
                self.toast_deadline = None;
                self.toast_deadline_message = None;
                cx.notify();
            }
        } else {
            self.toast_deadline = None;
            self.toast_deadline_message = None;
        }
        // 1. Drain any pending cinlum:// deep links
        if self
            .dialog_request
            .can_dismiss(self.modal.as_ref(), self.profile_loading)
        {
            for url in crate::drain_deep_links() {
                self.handle_deep_link(&url, window, cx);
            }
        }

        self.images.release_evicted(cx);
        self.poll_opening_video(window, cx);
        self.tick_player_controls(window, cx);
        self.poll_remote(cx);
        // Suspend periodic polling during a switch. A direct completion still
        // drains older deliveries for its verified owner before confirmation.
        if !self.profile_loading {
            self.refresh_watched_replays(cx);
        }
        let now = Instant::now();
        if !self.profile_loading
            && !self.servers.is_empty()
            && self.watch_replay.due(now)
            && let Some(profile) = &self.active_profile
        {
            self.watch_replay
                .request(now, &self.tokio, self.engine.clone(), profile.id.clone());
        }
        if matches!(self.selection, Destination::Library { .. }) {
            let y = f32::from(self.library_scroll.offset().y);
            if (y - self.library_previous_scroll_y).abs() > 0.1 {
                self.library_scroll_forward = y < self.library_previous_scroll_y;
                self.library_previous_scroll_y = y;
            }
            let index = views::library::active_library_item_index(self);
            if index != self.library_visible_item {
                self.library_visible_item = index;
                cx.notify();
            }
        }

        self.prefetch_library_artwork();

        // PiP owns rendering while it is open. Only the visible window uploads video frames.
        if self.pip_window.is_none() {
            #[cfg(target_os = "macos")]
            self.sync_main_video_surface(window, cx);
            if self.pump_video_frame(window) {
                cx.notify();
            }
        }

        // 3. Poll playback stats + skip markers + progress timeline every 250ms
        if self.last_stats_poll.elapsed() >= Duration::from_millis(250) {
            self.last_stats_poll = Instant::now();
            self.poll_video_and_audio_stats(window, cx);
        }

        // 4. Poll Watch Together events every 350ms when connected
        if self.last_wt_poll.elapsed() >= Duration::from_millis(350) {
            self.last_wt_poll = Instant::now();
            if self
                .secondary
                .wt_state
                .as_ref()
                .is_some_and(|r| r.is_connected)
                || self.selection == Destination::WatchTogether
            {
                self.poll_watch_together(window, cx);
            }
        }

        if matches!(self.selection, Destination::Library { .. })
            && self.active_video.is_none()
            && self.library_load_abort.is_none()
            && self.pending_library_snapshot.is_none()
            && self.library_last_refresh.elapsed() >= Duration::from_secs(60)
            && let Some(scope) = self.library_cache_scope.clone()
        {
            self.library_last_refresh = Instant::now();
            let saved = self
                .library_cache
                .displayed_saved_at(&scope, self.library_snapshot.as_ref());
            if saved.is_some_and(|time| {
                !cinlum_core::services::library_cache::is_fresh(
                    time,
                    cinlum_core::services::library_cache::now_seconds(),
                )
            }) {
                self.refresh_library(cx);
            } else if let Some(snapshot) = &self.library_snapshot {
                let revision = snapshot.revision;
                let generation = self.library_generation;
                let engine = self.engine.clone();
                let job = self
                    .tokio
                    .spawn_blocking(move || engine.library_cache_revision(&scope));
                cx.spawn(async move |weak, cx| {
                    if let Ok(current) = job.await
                        && current != revision
                    {
                        let _ = weak.update(cx, |app, cx| {
                            if app.library_generation == generation
                                && matches!(app.selection, Destination::Library { .. })
                            {
                                app.refresh_library(cx);
                            }
                        });
                    }
                })
                .detach();
            }
        }

        // Refresh just the live inventory while Now Playing is visible.
        if matches!(self.selection, Destination::ServerControls { .. })
            && self.admin_tab == AdminTab::NowPlaying
            && self.modal.is_none()
            && self.last_admin_poll.elapsed() >= Duration::from_secs(3)
        {
            self.load_admin_dashboard(true, cx);
        }
        #[cfg(target_os = "macos")]
        self.sync_window_controls(window);
    }

    #[cfg(target_os = "macos")]
    fn sync_window_controls(&mut self, window: &Window) {
        let visible = self.modal.is_some()
            || self.mini_player.is_some()
            || self.pip_window.is_some()
            || self
                .active_video
                .as_ref()
                .is_none_or(|video| video.show_controls);
        let key = (visible, window.is_fullscreen(), window.viewport_size());
        if self.last_window_controls == Some(key) {
            return;
        }
        self.last_window_controls = Some(key);
        crate::lifecycle::set_window_controls_visible(window, visible);
    }

    #[cfg(target_os = "macos")]
    fn sync_main_video_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(player) = self
            .active_video
            .as_ref()
            .and_then(|v| v.player.as_ref())
            .filter(|p| p.uses_native_surface())
            .cloned()
        else {
            self.attached_video_player = None;
            return;
        };
        player.set_ambient_lighting(self.settings.ambient_lighting);
        let player_ptr = Arc::as_ptr(&player) as usize;
        if self.video_surface.is_some() && self.attached_video_player == Some(player_ptr) {
            return;
        }
        if self.video_surface.is_none() {
            match crate::mpv_surface::MacVideoSurface::new(window, cx) {
                Ok(surface) => self.video_surface = Some(surface),
                Err(error) => {
                    tracing::warn!("Falling back to GPUI video frames: {error:#}");
                    return;
                }
            }
        }
        if let Some(surface) = &self.video_surface {
            if let Some(existing) = player.latest_surface() {
                surface.seed_surface(Some(existing));
            } else {
                surface.clear();
            }
            player.set_surface_presenter(Some(surface.presenter()));
            self.attached_video_player = Some(player_ptr);
            self.last_native_has_frame = player.has_video_frame();
        }
    }

    pub fn pump_video_frame(&mut self, window: &mut Window) -> bool {
        let viewport = views::content_bounds(window).size;
        let render_size = self
            .mini_player
            .as_ref()
            .map(|mini| {
                let bounds = mini
                    .bounds
                    .constrained(viewport.width.into(), viewport.height.into());
                gpui::size(px(bounds.width), px(bounds.height()))
            })
            .unwrap_or(viewport);
        let Some(v) = &mut self.active_video else {
            return false;
        };
        let Some(player) = &v.player else {
            return false;
        };
        let vp = render_size;
        let scale = if player.supports_shaders() {
            window.scale_factor()
        } else {
            1.0
        };
        player.set_render_size(
            (f32::from(vp.width) * scale).max(320.0) as u32,
            (f32::from(vp.height) * scale).max(180.0) as u32,
        );
        #[cfg(target_os = "macos")]
        if player.uses_native_surface() && self.video_surface.is_some() {
            let has_frame = player.has_video_frame();
            let mut changed = false;
            if has_frame != self.last_native_has_frame {
                self.last_native_has_frame = has_frame;
                changed = true;
            }
            if self.settings.ambient_lighting {
                let next = player.ambient_color_rgba();
                if next != self.last_ambient_rgba {
                    self.last_ambient_rgba = next;
                    changed = true;
                }
            }
            return changed;
        }
        if let Some(new_frame) = player.render_next_frame() {
            if let Some(old_frame) = v.current_frame.replace(new_frame) {
                let _ = window.drop_image(old_frame);
            }
            return true;
        }
        false
    }

    fn submit_progress(&self, progress: Option<Progress>) {
        if let (Some(queue), Some(report)) = (&self.progress_queue, progress) {
            queue.enqueue(&self.engine, report);
        }
    }

    fn send_heartbeat(&self, report: Option<Progress>) {
        if let (Some(queue), Some(report)) = (&self.progress_queue, report) {
            let _ = queue.sender.send(ProgressWork::Heartbeat(
                Instant::now(),
                self.engine.clone(),
                report,
            ));
        }
    }

    fn poll_video_and_audio_stats(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Plex expires idle timelines by wall time. A paused or slow player
        // may never reach the usual media-position reporting threshold.
        let heartbeat = self.last_plex_heartbeat.elapsed() >= PLEX_HEARTBEAT;
        if heartbeat {
            self.last_plex_heartbeat = Instant::now();
        }
        // Video stats
        let mut remember_subtitle = false;
        let mut video_start = None;
        let mut report_payload = None;
        let mut play_next = false;

        let (can_control, can_advance) = self.video_permissions();
        if let Some(v) = &mut self.active_video
            && !v.transitioning
            && let Some(player) = v.player.clone()
        {
            let st = player.poll_stats();
            let prev_aspect = v.video_aspect;
            v.video_aspect = player
                .get_double("video-out-params/aspect")
                .map(|a| a as f32);
            let aspect_changed = v.video_aspect != prev_aspect;
            if let Some(success) = player.take_subtitle_result()
                && let Some((id, remember)) = v.pending_subtitle.take()
            {
                if success {
                    if remember {
                        let title = v
                            .session
                            .subtitle_streams
                            .iter()
                            .find(|s| s.id == id)
                            .map(|s| s.display_title.as_str())
                            .unwrap_or("On");
                        Self::set_video_toast(v, format!("Subtitles: {title}"));
                        remember_subtitle = true;
                    }
                    v.selected_subtitle_id = Some(id);
                } else {
                    if let Some(active) = player.active_external_subtitle() {
                        v.selected_subtitle_id = v
                            .session
                            .subtitle_streams
                            .iter()
                            .find(|stream| {
                                stream.is_external && stream.external_url.as_ref() == Some(&active)
                            })
                            .map(|stream| stream.id.clone());
                    }
                    Self::set_video_toast(v, "Could not load subtitles.");
                }
                cx.notify();
            }
            let loading = player.is_loading();
            if settle_reopen(&mut v.reopening, &mut v.error, loading, st.error.is_some()) {
                cx.notify();
            }
            let action = v
                .stall
                .observe(Instant::now(), loading, &st, v.current_time_ms);
            if action != StallAction::Wait {
                if action == StallAction::Reconnect
                    && v.error.is_none()
                    && Self::reopen_video(
                        v,
                        &self.settings,
                        true,
                        self.mini_player.is_some() || self.pip_window.is_some(),
                    )
                    .is_ok()
                {
                    if v.room_media.is_none()
                        && let Some(replacement) = &v.player
                    {
                        replacement.set_flag("pause", !v.is_playing);
                    }
                    Self::set_video_toast(v, "Reconnecting…");
                    cx.notify();
                    return;
                }
                player.stop_immediately();
                v.player = None;
                v.reopening = false;
                v.is_buffering = false;
                v.is_playing = false;
                v.error =
                    Some("The stream stopped responding. Close the player and try again.".into());
                self.engine.clear_discord_presence();
                if let Some(media) = &v.room_media {
                    media.report(&self.engine, "idle", Some("unmatched"));
                }
                cx.notify();
                return;
            }
            if loading {
                return;
            }
            if let Some(error) = &st.error {
                if v.error.is_none() {
                    self.engine.clear_discord_presence();
                    if let Some(media) = &v.room_media {
                        media.report(&self.engine, "idle", Some("unmatched"));
                    }
                }
                v.error
                    .get_or_insert_with(|| format!("Playback failed: {error}"));
                v.is_playing = false;
                v.is_buffering = false;
                cx.notify();
                return;
            }
            let prev_up_next = self.settings.auto_play_next
                && !v.sleep_at_end
                && v.duration_ms > 0
                && (1..=30_000).contains(&(v.duration_ms - v.current_time_ms));
            let prev_skip = v
                .active_skip
                .as_ref()
                .map(|s| (s.label.clone(), s.auto_skip_countdown));
            let state_changed = v.is_playing != st.is_playing || v.is_buffering != st.is_buffering;
            let timeline_changed =
                v.current_time_ms != st.current_time_ms || v.duration_ms != st.duration_ms;
            if let Some(position) = st.timeline_ms {
                v.current_time_ms = position;
            }
            if st.duration_ms > 0 {
                v.duration_ms = st.duration_ms;
            }
            if let Err(error) = publish_room_video(&self.engine, v) {
                Self::set_video_toast(v, error.to_string());
                self.error_banner = Some(error.to_string());
                cx.notify();
            }
            v.is_playing = st.is_playing;
            v.is_buffering = st.is_buffering;
            v.buffered_until_ms = v
                .current_time_ms
                .saturating_add(st.cache_duration_ms)
                .min(v.duration_ms);

            if observe_video_clock(&mut v.confirmed_ms, &mut v.ended_notified, &st) {
                v.last_reported_ms = -1;
                video_start = Progress::video(v, "started");
            }
            if let Some((playing, remaining)) = discord_transition(
                &mut v.discord_playing,
                self.settings.discord_rpc_enabled,
                &st,
                v.confirmed_ms,
                v.duration_ms,
            ) {
                self.engine.update_discord_presence(
                    v.item.title.clone(),
                    v.item
                        .grandparent_title
                        .clone()
                        .or_else(|| v.item.subtitle.clone()),
                    playing,
                    remaining,
                );
            }
            // Report immediately when duration becomes known, then every 10s
            if v.confirmed_ms.is_some()
                && v.duration_ms > 0
                && (v.last_reported_ms < 0
                    || (v.current_time_ms - v.last_reported_ms).abs() >= 10_000)
            {
                v.last_reported_ms = v.current_time_ms;
                report_payload =
                    Progress::video(v, if v.is_playing { "playing" } else { "paused" });
            }

            // Skip Intro / Recap / Opening / Credits marker & chapter resolver
            let resolved = resolve_active_skip(
                v.current_time_ms,
                &v.session.markers,
                &v.session.chapters,
                v.duration_ms,
                v.item.media_type == MediaType::Episode,
                &self.settings,
                &v.dismissed_skips,
            );
            match resolved.filter(|_| can_control && v.has_frame()) {
                Some((key, mut prompt)) => {
                    if v.active_skip_key.as_deref() != Some(&key) {
                        v.auto_skip_started_epoch_ms = None;
                        v.active_skip_key = Some(key.clone());
                    }
                    if v.cancelled_auto_skip.contains(&key) || !can_advance {
                        prompt.mode = SkipMode::ShowButton;
                    }
                    if prompt.mode == SkipMode::AutoSkip && v.is_playing && !v.is_buffering {
                        let delay_s = self.settings.auto_skip_delay_seconds.unwrap_or(5);
                        let now_ms = jiff::Timestamp::now().as_millisecond();
                        let start_ms = *v.auto_skip_started_epoch_ms.get_or_insert(now_ms);
                        let elapsed_s = ((now_ms - start_ms).max(0) / 1000) as u16;
                        if elapsed_s >= delay_s {
                            v.dismissed_skips.insert(key);
                            v.auto_skip_started_epoch_ms = None;
                            let target = prompt.target_ms;
                            player.command(&[
                                "seek",
                                &format!("{:.3}", target as f64 / 1000.0),
                                "absolute",
                            ]);
                            v.current_time_ms = target;
                            if self
                                .secondary
                                .wt_state
                                .as_ref()
                                .is_some_and(|r| r.is_connected && r.can_control)
                            {
                                self.engine.wt_seek(target);
                            }
                            // Wait for mpv to confirm the seek before reporting its position.
                            v.osd_toast = Some(format!("Auto-skipped {}", prompt.label));
                            v.toast_expires_at = Some(Instant::now() + Duration::from_millis(1600));
                            v.active_skip = None;
                        } else {
                            prompt.auto_skip_countdown = Some(delay_s - elapsed_s);
                            v.active_skip = Some(prompt);
                        }
                    } else {
                        v.auto_skip_started_epoch_ms = None;
                        v.active_skip = Some(prompt);
                    }
                }
                None => {
                    v.active_skip_key = None;
                    v.active_skip = None;
                    v.auto_skip_started_epoch_ms = None;
                }
            }

            // End of playback
            if st.eof_reached
                && let Some(position) =
                    consume_video_eof(&mut v.confirmed_ms, &mut v.ended_notified, v.duration_ms)
            {
                self.engine.clear_discord_presence();
                report_payload = Progress::video_at(v, "stopped", position);
                if can_advance && self.settings.auto_play_next && !v.sleep_at_end {
                    play_next = true;
                }
            }

            if st.audio_passthrough_fallback {
                Self::set_video_toast(
                    v,
                    "Audio output does not support passthrough. Using decoded audio.",
                );
            }
            let mut hud_changed = st.audio_passthrough_fallback;
            // Auto-hide HUD after 3.2s of inactivity while actively playing with no menus open
            if v.show_controls
                && v.is_playing
                && !v.show_audio_menu
                && !v.show_sub_menu
                && !v.show_chapters_menu
                && v.panel.is_none()
                && !v.seek_dragging
                && !v.volume_dragging
                && v.error.is_none()
                && v.last_interaction.elapsed() >= Duration::from_millis(3200)
            {
                v.hide_controls();
                if self.mini_player.is_none() && self.pip_window.is_none() && self.modal.is_none() {
                    crate::lifecycle::hide_idle_player_cursor(window, cx);
                }
                hud_changed = true;
            }
            // Auto-clear OSD toast after expiry
            if let Some(exp) = v.toast_expires_at
                && Instant::now() >= exp
            {
                v.osd_toast = None;
                v.toast_expires_at = None;
                hud_changed = true;
            }

            let next_up_next = self.settings.auto_play_next
                && !v.sleep_at_end
                && v.duration_ms > 0
                && (1..=30_000).contains(&(v.duration_ms - v.current_time_ms));
            let skip_changed = v
                .active_skip
                .as_ref()
                .map(|s| (s.label.as_str(), s.auto_skip_countdown))
                != prev_skip
                    .as_ref()
                    .map(|(label, countdown)| (label.as_str(), *countdown));
            // When the HUD is hidden in full-window playback, skip GPUI redraws
            // for routine 250ms clock ticks so Metal stays completely idle.
            let visible_timeline =
                v.show_controls || self.mini_player.is_some() || self.pip_window.is_some();
            if state_changed
                || hud_changed
                || aspect_changed
                || skip_changed
                || prev_up_next != next_up_next
                || (visible_timeline && timeline_changed)
            {
                cx.notify();
            }
        }

        if remember_subtitle {
            self.remember_video_tracks();
        }
        self.submit_progress(video_start);
        if heartbeat
            && report_payload.is_none()
            && let Some(v) = &self.active_video
            && !v.transitioning
            && !v.ended_notified
            && v.player.is_some()
            && v.item.server_type == ServerType::Plex
            && !v.session.is_offline
        {
            self.send_heartbeat(Progress::video(
                v,
                if v.is_playing { "playing" } else { "paused" },
            ));
        }
        self.submit_progress(report_payload);
        if play_next {
            self.video_step_episode(1, window, cx);
        }

        // Audio / Audiobook stats
        let mut audio_start = None;
        let mut audio_report = None;
        let mut advance_audio = false;
        if let Some(a) = &mut self.active_audio
            && let Some(player) = &a.player
        {
            let st = player.poll_stats();
            if player.is_loading() {
                return;
            }
            if let Some(error) = st.error {
                let stopped = Progress::audio(a, "stopped");
                a.error = Some(error.clone());
                a.is_playing = false;
                a.duration_ms = 0;
                a.player = None;
                self.submit_progress(stopped);
                self.error_banner = Some(error);
                cx.notify();
                return;
            }
            let changed = a.current_time_ms != st.current_time_ms
                || (st.duration_ms > 0 && a.duration_ms != st.duration_ms)
                || a.is_playing != st.is_playing;
            if let Some(position) = st.timeline_ms {
                a.current_time_ms = position;
            }
            if st.duration_ms > 0 {
                a.duration_ms = st.duration_ms;
            }
            a.is_playing = st.is_playing;
            if observe_timeline(&mut a.confirmed_ms, &st) {
                audio_start = Progress::audio(a, "started");
            }
            if a.confirmed_ms.is_some()
                && a.duration_ms > 0
                && (a.last_reported_ms < 0
                    || a.current_time_ms.abs_diff(a.last_reported_ms) >= 15_000)
            {
                a.last_reported_ms = a.current_time_ms;
                audio_report = Progress::audio(a, if a.is_playing { "playing" } else { "paused" });
            }
            if st.eof_reached && (a.duration_ms > 0 || a.confirmed_ms.is_some()) {
                advance_audio = true;
            }
            if changed {
                cx.notify();
            }
        }
        self.submit_progress(audio_start);
        if heartbeat
            && audio_report.is_none()
            && !advance_audio
            && let Some(a) = &self.active_audio
            && a.offline_session.is_none()
            && a.current_track()
                .is_some_and(|track| track.server_type == ServerType::Plex)
        {
            self.send_heartbeat(Progress::audio(
                a,
                if a.is_playing { "playing" } else { "paused" },
            ));
        }
        self.submit_progress(audio_report);
        if advance_audio && !self.step_audio(1, cx) {
            self.stop_audio(cx);
        }
    }

    pub fn image_for_url(&self, url: &str, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        self.image_for_url_sized(url, 1280, cx)
    }

    pub fn image_for_url_sized(
        &self,
        url: &str,
        max_dimension: u32,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        match self.images.get_or_claim_sized(url, max_dimension) {
            Ok(cached) => cached,
            Err(url_to_fetch) => {
                let cache = Arc::clone(&self.images);
                let tk = self.tokio.clone();
                cx.spawn(async move |weak, cx| {
                    let _ = tk
                        .spawn(async move { cache.fetch_and_store_sized(url_to_fetch).await })
                        .await;
                    let _ = weak.update(cx, |_, cx| cx.notify());
                })
                .detach();
                None
            }
        }
    }

    // ---- Home & Server Refresh ----

    fn hydrate_cached_home(&mut self) {
        if let Ok(snaps) = self.engine.get_cached_home() {
            for snap in snaps {
                self.server_home_snapshots
                    .insert(snap.server.id.clone(), snap);
            }
            self.rebuild_aggregated_home();
        }
    }

    fn rebuild_aggregated_home(&mut self) {
        let mut libs = Vec::new();
        let mut hubs = Vec::new();
        let mut statuses = Vec::new();

        for srv in &self.servers {
            if let Some(snap) = self.server_home_snapshots.get(&srv.id)
                && snap.server.profile_id == srv.profile_id
            {
                let source = self.source_name(srv);
                for mut lib in snap.libraries.clone() {
                    lib.server_name = source.clone();
                    libs.push(lib);
                }
                for mut hub in snap.hubs.clone() {
                    if let Some(library) = snap
                        .libraries
                        .iter()
                        .find(|l| hub.id == format!("recent_library:{}:{}", srv.id, l.id))
                    {
                        hub.title = format!("Recently Added · {source} — {}", library.title);
                    }
                    hubs.push(hub);
                }
                statuses.push(ServerStatus {
                    server_id: srv.id.clone(),
                    server_name: srv.name.clone(),
                    error: snap.error.clone(),
                });
            }
        }
        self.libraries = libs;
        self.all_hubs = self.engine.merge_home_hubs(hubs);
        self.server_statuses = statuses;
    }

    fn queue_startup_libraries(&mut self) {
        let Some(profile) = &self.active_profile else {
            return;
        };
        for library in ordered_libraries(&self.libraries, &self.settings) {
            let Some(server) = self
                .servers
                .iter()
                .find(|s| s.id == library.server_id && s.profile_id == profile.id)
            else {
                continue;
            };
            self.startup_libraries
                .queue(&self.tokio, &self.engine, server, &library.id);
        }
    }

    pub fn refresh_all(&mut self, cx: &mut Context<Self>) {
        self.refresh_home(false, cx);
    }

    fn refresh_home(&mut self, startup: bool, cx: &mut Context<Self>) {
        self.plex_accounts = self.engine.linked_plex_accounts().unwrap_or_default();
        // Keep ownership of any playing timeline until the successful profile
        // switch callback has submitted its final progress.
        if !self.profile_loading
            && let Ok(profile) = self.engine.active_profile()
        {
            self.active_profile = Some(profile);
        }
        let loaded = update_profile_servers(
            &mut self.servers,
            self.active_profile.as_ref().map(|p| p.id.as_str()),
            self.engine.list_servers(),
        );
        if loaded {
            let mut notices = std::mem::take(&mut self.watch_notices);
            notices
                .entries
                .retain(|n| self.owns_watch_change(&n.choice.owner));
            if is_watch_notice(self.toast.as_deref()) {
                self.toast =
                    (!notices.entries.is_empty()).then(|| notices.pending_message().into());
            }
            notices
                .accepted
                .retain(|choice| self.owns_watch_change(&choice.owner));
            self.watch_notices = notices;
            let view = &self.detail_view;
            let owner = self.active_profile.as_ref().and_then(|profile| {
                crate::state::mutation_owner(&self.servers, &profile.id, &view.server_id)
            });
            if view.pending_watch_key.as_ref().map(|key| &key.0) != owner.as_ref() {
                self.reload_pending_watched();
            }
        }
        self.profiles = self.engine.list_profiles().unwrap_or_default();

        if self.sync_explore_member() {
            self.refresh_visible_explore(cx);
            if self.detail_view.catalog_key.is_some() {
                self.load_watchlist(self.detail_view.watchlist_association.clone(), cx);
            }
        }
        let refresh = self.home_refresh.start(self.servers.len());
        if !loaded {
            self.home_refresh.error =
                Some("Could not load servers for this profile. Please retry.".into());
        }
        if self.servers.is_empty() {
            self.libraries.clear();
            self.all_hubs.clear();
            self.server_statuses.clear();

            cx.notify();
            return;
        }

        cx.notify();

        let profile_id = self.active_profile.as_ref().map(|p| p.id.clone());
        let servers = self.servers.clone();
        let engine = Arc::clone(&self.engine);
        let tokio = self.tokio.clone();

        for srv in servers {
            let profile_id = profile_id.clone();
            let sid = srv.id.clone();
            let eng = Arc::clone(&engine);
            let tk = tokio.clone();
            cx.spawn(async move |weak, cx| {
                let res = tk
                    .spawn(async move { eng.get_server_home(sid).await })
                    .await;
                let _ = weak.update(cx, |app, cx| {
                    if !app.home_refresh.finish(refresh)
                        || app.active_profile.as_ref().map(|p| p.id.clone()) != profile_id
                    {
                        return;
                    }
                    if !app
                        .servers
                        .iter()
                        .any(|s| s.id == srv.id && s.access_token == srv.access_token)
                    {
                        return;
                    }
                    match res {
                        Ok(Ok(snap)) => {
                            if snap.error.is_none()
                                && snap.server.is_online
                                && app
                                    .server_home_snapshots
                                    .get(&snap.server.id)
                                    .is_some_and(|old| old.error.is_some() || !old.server.is_online)
                            {
                                app.watch_replay.next = None;
                            }
                            app.server_home_snapshots
                                .insert(snap.server.id.clone(), snap);
                        }
                        Ok(Err(e)) => {
                            let entry = app
                                .server_home_snapshots
                                .entry(srv.id.clone())
                                .or_insert_with(|| cinlum_core::ServerHomeSnapshot {
                                    server: srv.clone(),
                                    libraries: vec![],
                                    hubs: vec![],
                                    error: None,
                                });
                            entry.error = Some(e.to_string());
                        }
                        Err(e) => {
                            app.home_refresh.error = Some(e.to_string());
                            app.error_banner = Some(e.to_string());
                        }
                    }
                    app.rebuild_aggregated_home();
                    if startup {
                        app.queue_startup_libraries();
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    // ---- Navigation ----

    pub fn navigate(&mut self, dest: Destination, cx: &mut Context<Self>) {
        self.media_menu = None;
        if dest != Destination::WatchTogether {
            self.party_selection = None;
        }
        self.show_pairing = false;
        if let Destination::ServerControls { server_id } = &dest {
            if !self.can_manage_server(server_id) {
                return;
            }
            self.secondary.admin_snapshot = None;
            self.secondary.admin_status = None;
            self.secondary.admin_busy_action = None;
            self.admin_tab = AdminTab::NowPlaying;
            self.last_admin_poll = Instant::now();
        }
        if self.selection != dest {
            self.retire_shuffle();
            self.remember_library_position();
            self.nav_history.transition(
                &mut self.selection,
                dest.clone(),
                crate::state::HistoryMode::Record,
            );
            self.prune_navigation_caches();
        }
        match dest {
            Destination::Library {
                server_id,
                library_id,
            } => self.open_library(server_id, library_id, cx),
            Destination::Playlists => self.load_playlists(cx),
            Destination::Explore => self.load_explore(cx),
            Destination::Search | Destination::Discover if !self.secondary.explore_loaded => {
                self.load_explore(cx)
            }
            Destination::LiveTv => self.load_live_tv(cx),
            Destination::Downloads => self.load_downloads(cx),
            Destination::WatchTogether => self.sync_wt_state(cx),
            Destination::ServerControls { .. } => self.load_admin_dashboard(false, cx),
            _ => {}
        }
        cx.notify();
    }

    fn prune_navigation_caches(&mut self) {
        // Secondary pages share one viewport. Never carry its offset or drag into a new route.
        self.page_scroll = Default::default();
        self.page_scrollbar = Default::default();
        self.hovered_media_card = None;
        crate::state::retain_navigation_views(
            &self.nav_history,
            &self.selection,
            self.detail_view.catalog_key.as_deref(),
            &mut self.person_views,
            &mut self.catalog_views,
        );
        self.seerr_requests
            .retain_catalog_statuses(&self.catalog_views);
        let routes = self
            .nav_history
            .iter()
            .chain(std::iter::once(&self.selection));
        // Keep per-title related rows bounded by the same Back history as their detail views.
        let related: HashSet<_> = routes
            .clone()
            .filter_map(|route| match route {
                Destination::MediaDetail { server_id, item_id } => {
                    Some(views::detail::related_row_id(server_id, item_id))
                }
                _ => None,
            })
            .collect();
        self.row_scrolls.borrow_mut().retain(|id, _| {
            !id.starts_with(views::detail::RELATED_ROW_PREFIX) || related.contains(id)
        });
        self.detail_copy_groups.retain(|(server, item), _|
            self.detail_view.available_copies.iter().any(|copy| &copy.server_id == server && &copy.item_id == item)
            || routes.clone().any(|route| matches!(route,
                Destination::MediaDetail { server_id, item_id } if server_id == server && item_id == item)));
    }

    pub fn navigate_back(&mut self, cx: &mut Context<Self>) {
        self.retire_shuffle();
        if matches!(self.selection, Destination::Library { .. })
            && self.library_view.folder_path.pop().is_some()
        {
            self.reload_library(cx);
            return;
        }
        let destination = self.nav_history.pop().unwrap_or(Destination::Home);
        if let Destination::MediaDetail { server_id, item_id } = &destination
            && (self.detail_view.server_id != *server_id || self.detail_view.item_id != *item_id)
        {
            self.open_detail_with_history(
                server_id.clone(),
                item_id.clone(),
                crate::state::HistoryMode::Preserve,
                None,
                cx,
            );
            return;
        }
        self.selection = destination;
        if matches!(self.selection, Destination::MediaDetail { .. }) {
            if std::mem::take(&mut self.detail_view.refresh_on_return) {
                self.retry_full_detail(cx);
            }
            if std::mem::take(&mut self.detail_view.refresh_season_on_return)
                && let Some(season) = self.detail_view.selected_season_id.clone()
            {
                self.select_season(self.detail_view.server_id.clone(), season, cx);
            }
        }
        self.refresh_visible_explore(cx);
        if let Destination::CatalogDetail { key } = &self.selection
            && self
                .catalog_views
                .get(key)
                .is_some_and(|v| v.lookup_id.is_none())
        {
            self.refresh_catalog(key.clone(), cx);
        }
        if let Destination::Library {
            server_id,
            library_id,
        } = &self.selection
        {
            self.open_library(server_id.clone(), library_id.clone(), cx);
        }
        if let Destination::ServerControls { server_id } = &self.selection {
            if self.can_manage_server(server_id) {
                self.secondary.admin_status = None;
                self.secondary.admin_busy_action = None;
                self.load_admin_dashboard(false, cx);
            } else {
                self.settings_tab = SettingsTab::Servers;
                self.selection = Destination::Settings;
            }
        }
        self.prune_navigation_caches();
        cx.notify();
    }

    // ---- Library ----

    pub fn open_library(&mut self, server_id: String, library_id: String, cx: &mut Context<Self>) {
        if self.library_view.matches_library(&server_id, &library_id) {
            if self.library_view.refresh_on_return {
                self.refresh_library(cx);
            }
            return;
        }
        let title = self
            .libraries
            .iter()
            .find(|l| l.server_id == server_id && l.id == library_id)
            .map(|l| l.title.clone())
            .unwrap_or_else(|| "Library".into());
        self.remember_library_position();
        self.library_view = LibraryViewState {
            server_id,
            library_id,
            title,
            ..Default::default()
        };
        self.reload_library(cx);
    }

    fn remember_library_position(&mut self) -> Option<crate::library_cache::Position> {
        if !self.library_view.has_snapshot {
            return None;
        }
        let first = self
            .library_grid
            .first_visible_item(crate::library_artwork::GRID_CARD_WIDTH, 16.0);
        let columns = self
            .library_grid
            .columns(crate::library_artwork::GRID_CARD_WIDTH, 16.0)
            .max(1);
        let offset = -f32::from(self.library_scroll.offset().y);
        let position = crate::library_cache::Position {
            first_item: self
                .library_view
                .items
                .get(first)
                .map(|i| (i.server_id.clone(), i.id.clone())),
            within_row: (offset - (first / columns) as f32 * 315.0).max(0.0),
        };
        if let Some(scope) = &self.library_cache_scope {
            self.library_cache.remember(scope, position.clone());
        }
        Some(position)
    }

    fn cached_library_position(&self) -> Option<crate::library_cache::Position> {
        self.library_cache_scope
            .as_ref()
            .map(|scope| self.library_cache.position(scope))
    }

    fn show_library_snapshot(
        &mut self,
        snapshot: &crate::library_cache::Snapshot,
        restore: Option<crate::library_cache::Position>,
    ) {
        self.library_snapshot = Some(snapshot.clone());
        self.library_view.items = snapshot.items_for_letter(self.library_view.letter.as_deref());
        self.library_view.total_count = if self.library_view.letter.is_some() {
            Some(self.library_view.items.len() as i32)
        } else {
            snapshot.total_count
        };
        self.library_view.has_snapshot = true;
        self.library_view.is_loading = false;
        self.library_view.error = None;
        if let Some(position) = restore {
            let columns = self
                .library_grid
                .columns(crate::library_artwork::GRID_CARD_WIDTH, 16.0)
                .max(1);
            self.library_scroll.set_offset(gpui::point(
                px(0.0),
                px(-position.offset(&self.library_view.items, columns)),
            ));
        }
    }

    pub(crate) fn receive_library_snapshot(&mut self, snapshot: crate::library_cache::Snapshot) {
        let already_visible = self.library_view.has_snapshot;
        let changes_order = already_visible
            && !snapshot.same_order(
                &self.library_view.items,
                self.library_view.letter.as_deref(),
            );
        if let Some(scope) = &self.library_cache_scope {
            let evicted = self.library_cache.insert(scope, snapshot.clone());
            crate::library_cache::drop_off_main_thread(&self.tokio, evicted);
        }
        if changes_order {
            self.pending_library_snapshot = Some(snapshot);
        } else {
            self.show_library_snapshot(
                &snapshot,
                if already_visible {
                    None
                } else {
                    self.cached_library_position()
                },
            );
            self.library_view.from_cache = false;
        }
        self.library_view.is_refreshing = false;
        self.library_load_abort = None;
    }

    pub(crate) fn receive_library_refresh_error(&mut self, error: String) {
        if self.library_view.has_snapshot {
            self.library_view.refresh_error = Some(error);
        } else {
            self.library_view.error = Some(error);
        }
        self.library_view.is_loading = false;
        self.library_view.is_refreshing = false;
        self.library_load_abort = None;
    }

    pub fn apply_library_update(&mut self, cx: &mut Context<Self>) {
        if let Some(snapshot) = self.pending_library_snapshot.take() {
            // Capture at click time, even when the new snapshot exceeded the cache budget.
            let position = self.remember_library_position();
            self.show_library_snapshot(&snapshot, position);
            self.library_view.from_cache = false;
            cx.notify();
        }
    }

    pub fn reload_library(&mut self, cx: &mut Context<Self>) {
        self.load_library(false, cx);
    }
    pub fn refresh_library(&mut self, cx: &mut Context<Self>) {
        self.load_library(true, cx);
    }

    fn cancel_library_load(&mut self) {
        // A disk or network result may already be queued on the UI thread.
        self.library_generation = self.library_generation.wrapping_add(1);
        if let Some(previous) = self.library_load_abort.take() {
            previous.abort();
        }
        self.library_artwork.cancel_queued();
        self.library_artwork_target = None;
    }

    fn load_library(&mut self, force: bool, cx: &mut Context<Self>) {
        use crate::library_cache::{LoadEvent, Snapshot};
        use cinlum_core::services::library_cache::{LibraryCacheScope, is_fresh, now_seconds};
        self.remember_library_position();
        self.cancel_library_load();
        self.library_view.refresh_on_return = false;
        let generation = self.library_generation;
        let lv = &self.library_view;
        let collections_mode = lv.collections_mode;
        let query = lv.query();
        let Some(server) = crate::library_cache::current_server(
            &self.engine,
            self.active_profile.as_ref().map(|p| p.id.as_str()),
            &query.server_id,
        ) else {
            self.library_view.items = Default::default();
            self.library_view.has_snapshot = false;
            self.library_view.is_loading = false;
            self.library_view.is_refreshing = false;
            self.library_view.error = Some("This server is no longer connected.".into());
            self.library_cache_scope = None;
            self.pending_library_snapshot = None;
            self.library_snapshot = None;
            cx.notify();
            return;
        };
        let scope = LibraryCacheScope::new(&server, &query, collections_mode);
        let same_view =
            self.library_cache_scope.as_ref() == Some(&scope) && self.library_view.has_snapshot;
        self.library_cache_scope = Some(scope.clone());
        self.pending_library_snapshot = None;
        self.library_view.error = None;
        self.library_view.refresh_error = None;
        let revision = self.engine.library_cache_revision(&scope);
        let matching = self.engine.library_match_in_progress(&server);
        let startup = self.startup_libraries.subscribe(&scope, force || matching);
        let memory = self.library_cache.get(&scope);
        if let Some(snapshot) = &memory {
            if !same_view {
                self.show_library_snapshot(snapshot, self.cached_library_position());
            }
            self.library_view.from_cache = true;
            if !force
                && startup.is_none()
                && !matching
                && revision == snapshot.revision
                && is_fresh(snapshot.saved_at, now_seconds())
            {
                self.library_view.is_refreshing = false;
                cx.notify();
                return;
            }
        } else if !same_view {
            self.library_snapshot = None;
            self.library_view.from_cache = false;
            self.library_view.items = Default::default();
            self.library_view.has_snapshot = false;
            self.library_view.total_count = None;
            self.library_view.is_loading = true;
            self.library_scroll
                .set_offset(gpui::point(px(0.0), px(0.0)));
        }
        self.library_view.is_refreshing = self.library_view.has_snapshot;
        self.library_last_refresh = Instant::now();
        self.library_scroll_forward = true;
        self.library_previous_scroll_y = f32::from(self.library_scroll.offset().y);
        cx.notify();
        let engine = self.engine.clone();
        let images = self.images.clone();
        let artwork = self.library_artwork.clone();
        let preview_version = artwork.version();
        let runtime = self.tokio.clone();
        let prefetch_first_page = !self.library_view.has_snapshot;
        let job_scope = scope.clone();
        let load_disk = memory.is_none() && !same_view;
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let request = self.tokio.spawn(async move {
            use crate::library_cache::StartupPage;
            let mut disk_fresh = false;
            if load_disk {
                let worker = engine.clone();
                let disk_scope = job_scope.clone();
                if let Ok(Ok(Some(cached))) =
                    tokio::task::spawn_blocking(move || worker.get_cached_library(&disk_scope))
                        .await
                {
                    disk_fresh = !matching && is_fresh(cached.saved_at, now_seconds());
                    let _ = sender.send(LoadEvent::Cached(Snapshot {
                        revision,
                        items: Arc::new(cached.page.items),
                        total_count: cached.page.total_count,
                        saved_at: cached.saved_at,
                        bytes: cached.bytes,
                    }));
                    if disk_fresh && !force && startup.is_none() {
                        let _ = sender.send(LoadEvent::Finished);
                        return;
                    }
                }
            }
            if let Some(mut startup) = startup {
                // The startup task outlives this view. Check for an already-published
                // page first, then wait until it publishes or exits.
                loop {
                    if let Some(StartupPage::Fresh(page)) = startup.borrow_and_update().clone()
                        && page.revision == revision
                    {
                        let _ = sender.send(LoadEvent::Fresh(job_scope, page));
                        return;
                    }
                    if startup.changed().await.is_err() {
                        break;
                    }
                }
                if disk_fresh && !force && !matching {
                    let _ = sender.send(LoadEvent::Finished);
                    return;
                }
                // The startup task may have saved a fresh grid just before our
                // subscription registered, or skipped because disk was fresh.
                if !force && !matching {
                    let worker = engine.clone();
                    let disk_scope = job_scope.clone();
                    if let Ok(Ok(Some(cached))) =
                        tokio::task::spawn_blocking(move || worker.get_cached_library(&disk_scope))
                            .await
                        && is_fresh(cached.saved_at, now_seconds())
                    {
                        let _ = sender.send(LoadEvent::Fresh(
                            job_scope,
                            Snapshot {
                                revision,
                                items: Arc::new(cached.page.items),
                                total_count: cached.page.total_count,
                                saved_at: cached.saved_at,
                                bytes: cached.bytes,
                            },
                        ));
                        return;
                    }
                }
            }
            let result = engine
                .get_library_snapshot_for_server(server, query, collections_mode, move |items| {
                    if prefetch_first_page {
                        artwork.schedule_preview(
                            preview_version,
                            items
                                .iter()
                                .take(18)
                                .filter_map(crate::library_artwork::grid_artwork)
                                .collect(),
                            images.clone(),
                            &runtime,
                        );
                    }
                })
                .await;
            match result {
                Ok((effective_scope, page)) => {
                    // Revisions belong to a profile/server pair and survive a route change.
                    let saved_at = if matching { 0 } else { now_seconds() };
                    let ticket = engine.reserve_library_refresh(&effective_scope, revision);
                    let snapshot = tokio::task::spawn_blocking(move || {
                        let bytes = ticket
                            .and_then(|ticket| match ticket {
                                Some(ticket) => engine.save_cached_library_if_current(
                                    &effective_scope,
                                    &page,
                                    saved_at,
                                    revision,
                                    ticket,
                                ),
                                None => Ok(None),
                            })
                            .unwrap_or_else(|_| Some(page.items.len().saturating_mul(2048)))?;
                        Some(LoadEvent::Fresh(
                            effective_scope,
                            Snapshot {
                                revision,
                                items: Arc::new(page.items),
                                total_count: page.total_count,
                                saved_at,
                                bytes,
                            },
                        ))
                    })
                    .await;
                    if let Ok(snapshot) = snapshot {
                        let _ = sender.send(snapshot.unwrap_or(LoadEvent::Invalidated));
                    } else {
                        let _ = sender.send(LoadEvent::Failed(
                            "Couldn't finish loading the library.".into(),
                        ));
                    }
                }
                Err(error) => {
                    let _ = sender.send(LoadEvent::Failed(error.to_string()));
                }
            }
        });
        self.library_load_abort = Some(request.abort_handle());
        cx.spawn(async move |weak, cx| {
            while let Some(event) = receiver.recv().await {
                let current = weak
                    .update(cx, |app, cx| {
                        if app.library_generation != generation
                            || app.active_profile.as_ref().map(|p| p.id.as_str())
                                != Some(scope.profile_id.as_str())
                        {
                            return false;
                        }
                        match event.at_revision(revision, app.engine.library_cache_revision(&scope))
                        {
                            LoadEvent::Invalidated => {
                                app.library_cache.expire_server(&scope.server_id);
                                app.refresh_library(cx);
                                return false;
                            }
                            LoadEvent::Cached(snapshot) => {
                                let evicted = app.library_cache.insert(&scope, snapshot.clone());
                                crate::library_cache::drop_off_main_thread(&app.tokio, evicted);
                                app.show_library_snapshot(&snapshot, app.cached_library_position());
                                app.library_view.from_cache = true;
                                app.library_view.is_refreshing =
                                    force || !is_fresh(snapshot.saved_at, now_seconds());
                            }
                            LoadEvent::Fresh(effective_scope, snapshot) => {
                                app.library_cache_scope = Some(effective_scope);
                                app.receive_library_snapshot(snapshot);
                            }
                            LoadEvent::Failed(error) => app.receive_library_refresh_error(error),
                            LoadEvent::Finished => {
                                app.library_load_abort = None;
                                app.library_view.is_refreshing = false;
                            }
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !current {
                    break;
                }
            }
            if let Err(error) = request.await
                && !error.is_cancelled()
            {
                let _ = weak.update(cx, |app, cx| {
                    if app.library_generation == generation {
                        app.library_view.is_loading = false;
                        app.library_view.is_refreshing = false;
                        app.library_load_abort = None;
                        if !app.library_view.has_snapshot {
                            app.library_view.error =
                                Some("Library loading stopped. Please retry.".into());
                        }
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn prefetch_library_artwork(&mut self) {
        if !matches!(self.selection, Destination::Library { .. }) {
            self.library_artwork_target = None;
            self.library_artwork.cancel_queued();
            return;
        }
        let visible = self
            .library_grid
            .visible_range(crate::library_artwork::GRID_CARD_WIDTH, 16.0);
        if visible.is_empty() || self.library_view.items.is_empty() {
            if self.library_artwork_target.take().is_some() {
                self.library_artwork.cancel_queued();
            }
            return;
        }
        let target = (
            self.library_view.items.identity(),
            visible.start,
            visible.end,
            self.library_scroll_forward,
        );
        if self.library_artwork_target == Some(target) {
            return;
        }
        self.library_artwork_target = Some(target);
        let ahead = crate::library_artwork::lookahead_range(
            visible,
            self.library_grid
                .columns(crate::library_artwork::GRID_CARD_WIDTH, 16.0),
            self.library_view.items.len(),
            self.library_scroll_forward,
        );
        let urls = ahead
            .filter_map(|index| {
                self.library_view
                    .items
                    .get(index)
                    .and_then(crate::library_artwork::grid_artwork)
            })
            .collect();
        self.library_artwork
            .schedule(urls, self.images.clone(), &self.tokio);
    }

    pub fn set_library_letter(&mut self, letter: Option<String>, cx: &mut Context<Self>) {
        if self.library_view.letter == letter {
            return;
        }
        self.library_view.letter = letter;
        if let Some(snapshot) = self.library_snapshot.clone() {
            self.show_library_snapshot(&snapshot, None);
            self.library_scroll
                .set_offset(gpui::point(px(0.0), px(0.0)));
            self.library_scroll_forward = true;
            self.library_previous_scroll_y = 0.0;
            self.library_artwork_target = None;
            self.library_artwork.cancel_queued();
            cx.notify();
        } else if self.library_view.is_loading {
            // Apply this selection when the already-running full snapshot arrives.
            cx.notify();
        } else {
            self.reload_library(cx);
        }
    }

    pub fn cycle_library_sort(&mut self, cx: &mut Context<Self>) {
        self.library_view.letter = None;
        self.library_view.sort_by = match self.library_view.sort_by.as_str() {
            "title" => "addedAt".into(),
            "addedAt" => "year".into(),
            "year" => "rating".into(),
            _ => "title".into(),
        };
        self.reload_library(cx);
    }

    pub fn toggle_library_sort_dir(&mut self, cx: &mut Context<Self>) {
        self.library_view.sort_desc = !self.library_view.sort_desc;
        self.reload_library(cx);
    }

    pub fn toggle_library_unwatched(&mut self, cx: &mut Context<Self>) {
        self.library_view.unwatched_only = !self.library_view.unwatched_only;
        self.reload_library(cx);
    }

    pub fn toggle_library_collections(&mut self, cx: &mut Context<Self>) {
        self.library_view.letter = None;
        self.retire_shuffle();
        self.library_view.collections_mode = !self.library_view.collections_mode;
        if self.library_view.collections_mode {
            self.library_view.folder_mode = false;
            self.library_view.folder_path.clear();
        }
        self.reload_library(cx);
    }

    pub fn toggle_library_folders(&mut self, cx: &mut Context<Self>) {
        self.library_view.letter = None;
        self.library_view.folder_path.clear();
        self.retire_shuffle();
        self.library_view.folder_mode = !self.library_view.folder_mode;
        if self.library_view.folder_mode {
            self.library_view.collections_mode = false;
        }
        self.reload_library(cx);
    }

    pub fn open_library_folder(&mut self, folder: &MediaItem, cx: &mut Context<Self>) {
        if self.library_view.folder_mode && folder.server_id == self.library_view.server_id {
            self.retire_shuffle();
            self.library_view.folder_path.push(folder.id.clone());
            self.reload_library(cx);
        }
    }

    fn retire_shuffle(&mut self) {
        self.shuffle_generation = self.shuffle_generation.wrapping_add(1);
    }

    fn shuffle_intent(&self) -> ShuffleIntent {
        ShuffleIntent {
            request: self.shuffle_generation,
            profile: self.profile_generation,
            playback: self.playback_generation,
            album: self.album_generation,
            audio: self.audio_generation,
        }
    }

    pub fn shuffle_library_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let scene = self.selection.clone();
        let Destination::Library {
            server_id: sid,
            library_id: lid,
        } = scene.clone()
        else {
            return;
        };
        // Reserve only this selection. Advancing playback here would also
        // invalidate work for the still-playing video if Shuffle returned empty.
        self.retire_shuffle();
        let intent = self.shuffle_intent();
        let folder = self.library_view.current_folder();
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        cx.spawn_in(window, async move |weak, cx| {
            let res = tk
                .spawn(async move {
                    match folder {
                        Some(folder) => engine.shuffle_library_folder(sid, lid, folder).await,
                        None => engine.shuffle_library(sid, lid).await,
                    }
                })
                .await;
            let _ = weak.update_in(cx, |app, window, cx| {
                if !intent.applies(app.shuffle_intent(), &scene, &app.selection) {
                    return;
                }
                match crate::state::shuffle_result(res.ok().and_then(Result::ok)) {
                    Ok(first) => app.play_item(first, None, window, cx),
                    Err(message) => {
                        app.error_banner = Some(message.into());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    // ---- Media Detail ----

    /// Primary card and row selection. Explicit Play and View Details commands
    /// go directly to their respective actions.
    pub fn select_media(&mut self, item: &MediaItem, window: &mut Window, cx: &mut Context<Self>) {
        if cinlum_core::play_selected_video(item.media_type, self.settings.play_on_video_select) {
            self.play_item(item.clone(), None, window, cx);
        } else {
            self.open_detail(item.server_id.clone(), item.id.clone(), cx);
        }
    }

    pub fn open_detail(&mut self, server_id: String, item_id: String, cx: &mut Context<Self>) {
        self.open_detail_with_history(
            server_id,
            item_id,
            crate::state::HistoryMode::Record,
            None,
            cx,
        );
    }

    pub fn open_detail_copy(&mut self, server_id: String, item_id: String, cx: &mut Context<Self>) {
        self.open_detail_with_history(
            server_id,
            item_id,
            crate::state::HistoryMode::Record,
            self.detail_view.catalog_key.clone(),
            cx,
        );
    }

    pub fn retry_detail_overview(&mut self, cx: &mut Context<Self>) {
        self.open_detail_with_history(
            self.detail_view.server_id.clone(),
            self.detail_view.item_id.clone(),
            crate::state::HistoryMode::Preserve,
            self.detail_view.catalog_key.clone(),
            cx,
        );
    }

    fn open_detail_with_history(
        &mut self,
        server_id: String,
        item_id: String,
        history: crate::state::HistoryMode,
        catalog_key: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.retire_shuffle();
        let preview = self
            .all_hubs
            .iter()
            .flat_map(|h| &h.items)
            .chain(self.library_view.items.iter())
            .chain(&self.secondary.playlists)
            .chain(
                self.person_views
                    .values()
                    .flat_map(|v| v.detail.movies.iter().chain(&v.detail.shows)),
            )
            .chain(
                self.catalog_views
                    .values()
                    .flat_map(|v| v.detail.local_items.iter()),
            )
            .chain(self.secondary.search_results.iter().flat_map(|r| {
                r.movies
                    .iter()
                    .chain(&r.shows)
                    .chain(&r.episodes)
                    .chain(&r.music)
            }))
            .chain(
                self.detail_view
                    .detail
                    .iter()
                    .flat_map(|d| d.related.iter().chain(&d.children)),
            )
            .find(|i| i.server_id == server_id && i.id == item_id)
            .cloned();
        let available_copies = preview
            .as_ref()
            .filter(|item| !item.alternate_copies.is_empty())
            .map(|item| {
                let mut copies = vec![cinlum_core::ServerCopyRef {
                    library_title: item.library_title.clone(),
                    server_id: item.server_id.clone(),
                    server_name: item.server_name.clone(),
                    item_id: item.id.clone(),
                    resolution: item.badges.resolution.clone(),
                }];
                copies.extend(item.alternate_copies.clone());
                copies
            })
            .or_else(|| {
                self.detail_copy_groups
                    .get(&(server_id.clone(), item_id.clone()))
                    .cloned()
            })
            .unwrap_or_else(|| {
                if self
                    .detail_view
                    .available_copies
                    .iter()
                    .any(|c| c.server_id == server_id && c.item_id == item_id)
                {
                    self.detail_view.available_copies.clone()
                } else {
                    vec![]
                }
            });
        for copy in &available_copies {
            self.detail_copy_groups.insert(
                (copy.server_id.clone(), copy.item_id.clone()),
                available_copies.clone(),
            );
        }
        let key = (server_id.clone(), item_id.clone());
        let cached = self.detail_cache.get(&key).cloned();
        let association = self.watchlist_association(&server_id, &item_id);
        let needs_lookup = self.plex_needs_lookup(&server_id, &item_id, association.as_ref());
        let has_cached_detail = cached.is_some() && !needs_lookup;
        self.nav_history.transition(
            &mut self.selection,
            Destination::MediaDetail {
                server_id: server_id.clone(),
                item_id: item_id.clone(),
            },
            history,
        );
        self.detail_view = DetailViewState {
            server_id: server_id.clone(),
            item_id: item_id.clone(),
            is_loading: true,
            available_copies,
            catalog_key: catalog_key.filter(|_| !needs_lookup),
            watchlist_association: association,
            detail: cached.or_else(|| {
                preview.map(|item| cinlum_core::MediaDetail {
                    item,
                    versions: vec![],
                    chapters: vec![],
                    markers: vec![],
                    cast: vec![],
                    directors: vec![],
                    extras: vec![],
                    related: vec![],
                    children: vec![],
                    tracker_scores: vec![],
                })
            }),
            ..Default::default()
        };
        self.prune_navigation_caches();
        if let Some(detail) = self.detail_view.detail.clone() {
            // Home and search previews can still carry a previous Plex match.
            // Only cached full details or a provider response can enable actions.
            if has_cached_detail {
                self.accept_detail(detail, cx);
            } else {
                self.display_detail(detail, cx);
            }
        }
        cx.notify();

        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let read = self.detail_reads.start(key);
        let generation = self.profile_generation;
        cx.spawn(async move |weak, cx| {
            let sid = server_id.clone();
            let iid = item_id.clone();
            let overview = tk
                .spawn(async move { engine.get_media_overview(sid, iid).await })
                .await;
            let overview_ok = matches!(&overview, Ok(Ok(_)));
            let _ = weak.update(cx, |app, cx| {
                if app.profile_generation != generation || !app.detail_reads.is_current(&read) {
                    return;
                }
                if app.detail_view.server_id == server_id && app.detail_view.item_id == item_id {
                    match overview {
                        Ok(Ok(mut detail)) => {
                            read.apply(&mut detail.item);
                            if !has_cached_detail {
                                app.accept_detail(detail, cx);
                            }
                        }
                        Ok(Err(e)) => app.detail_view.error = Some(e.to_string()),
                        Err(e) => app.detail_view.error = Some(e.to_string()),
                    }
                    app.detail_view.is_loading = false;
                    if overview_ok {
                        app.load_full_detail(read, cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn retry_full_detail(&mut self, cx: &mut Context<Self>) {
        let read = self.detail_reads.start((
            self.detail_view.server_id.clone(),
            self.detail_view.item_id.clone(),
        ));
        self.load_full_detail(read, cx);
    }

    fn load_full_detail(
        &mut self,
        read: std::rc::Rc<crate::state::DetailRead>,
        cx: &mut Context<Self>,
    ) {
        let key = (
            self.detail_view.server_id.clone(),
            self.detail_view.item_id.clone(),
        );
        let engine = self.engine.clone();
        let tk = self.tokio.clone();
        let generation = self.profile_generation;
        let association = self.watchlist_association(&key.0, &key.1);
        self.detail_view.error = None;
        self.detail_view.is_loading = true;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let (sid, iid) = key.clone();
            let result = tk
                .spawn(async move { engine.get_media_detail(sid, iid).await })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.profile_generation != generation
                    || !app.detail_reads.is_current(&read)
                    || app.detail_view.server_id != key.0
                    || app.detail_view.item_id != key.1
                {
                    return;
                }
                app.detail_view.is_loading = false;
                match result {
                    Ok(Ok(mut detail)) => {
                        read.apply(&mut detail.item);
                        if app.detail_cache.len() >= 48 {
                            app.detail_cache.clear();
                        }
                        app.detail_cache.insert(key, detail.clone());
                        app.detail_view.watchlist_association = association;
                        app.accept_detail(detail, cx);
                    }
                    Ok(Err(e)) => app.detail_view.error = Some(e.to_string()),
                    Err(e) => app.detail_view.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn accept_detail(&mut self, detail: cinlum_core::MediaDetail, cx: &mut Context<Self>) {
        self.attach_detail_watchlist(&detail.item, cx);
        self.display_detail(detail, cx);
    }

    fn display_detail(&mut self, detail: cinlum_core::MediaDetail, cx: &mut Context<Self>) {
        let copy = crate::state::media_copy_ref(&detail.item);
        self.detail_view.copy_badges.insert(
            (copy.server_id.clone(), copy.item_id.clone()),
            detail.item.badges.clone(),
        );
        self.detail_view.set_copy_versions(copy, &detail.versions);
        for copy in self.detail_view.available_copies.clone() {
            if !self
                .detail_view
                .playback_choices
                .iter()
                .any(|c| c.copy.server_id == copy.server_id && c.copy.item_id == copy.item_id)
            {
                self.detail_view.set_copy_versions(copy, &[]);
            }
        }
        if detail.item.media_type == MediaType::Show && !self.detail_view.playback_chosen_by_user {
            self.detail_view.selected_playback = self
                .detail_view
                .playback_choices
                .iter()
                .find(|c| {
                    c.copy.server_id == detail.item.server_id && c.copy.item_id == detail.item.id
                })
                .cloned();
        }
        self.reload_pending_watched();
        if !self.detail_view.copies_loading_started
            && matches!(detail.item.media_type, MediaType::Movie | MediaType::Show)
        {
            self.detail_view.copies_loading_started = true;
            self.load_detail_copies(detail.item.clone(), cx);
        }
        let first_season = if detail.item.media_type == MediaType::Show
            && self.detail_view.selected_season_id.is_none()
        {
            detail
                .children
                .first()
                .map(|s| (s.server_id.clone(), s.id.clone()))
        } else {
            None
        };
        self.detail_view.error = None;
        self.detail_view.detail = Some(detail);
        self.resolve_album_copy(cx);
        if let Some((sid, season)) = first_season {
            self.select_season(sid, season, cx);
        }
    }

    pub fn resolve_album_copy(&mut self, cx: &mut Context<Self>) {
        let view = &mut self.detail_view;
        let Some(detail) = &view.detail else { return };
        if detail.item.media_type != MediaType::Album {
            return;
        }
        let Some((album, _)) = view.playback_target(&detail.item) else {
            return;
        };
        if view.download_children(&album).is_some() {
            view.loading_album = None;
            return;
        }
        let key = (album.server_id, album.id);
        if view.loading_album.as_ref() == Some(&key) {
            return;
        }
        view.loading_album = Some(key.clone());
        let visit = view.visit.clone();
        let engine = self.engine.clone();
        let (server, id) = key.clone();
        // Overview may return an empty list when a child request fails.
        // Only full detail distinguishes that failure from an empty album.
        let request = self
            .tokio
            .spawn(async move { engine.get_media_detail(server, id).await });
        cx.spawn(async move |weak, cx| {
            let result = request.await;
            let _ = weak.update(cx, |app, cx| {
                let view = &mut app.detail_view;
                if !view.same_visit(&visit) || view.loading_album.as_ref() != Some(&key) {
                    return;
                }
                view.loading_album = None;
                if !view.cache_album_tracks(key, result.ok().and_then(Result::ok)) {
                    app.error_banner = Some(
                        "Could not load album tracks. Select the album copy again to retry.".into(),
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_detail_copies(&mut self, item: MediaItem, cx: &mut Context<Self>) {
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let profile = self.active_profile.as_ref().map(|p| p.id.clone());
        let visit = self.detail_view.visit.clone();
        let key = (
            self.detail_view.server_id.clone(),
            self.detail_view.item_id.clone(),
        );
        cx.spawn(async move |weak, cx| {
            let response = tk
                .spawn(async move {
                    let mut copies = vec![crate::state::media_copy_ref(&item)];
                    copies.extend(item.alternate_copies.clone());
                    if let Ok(matches) = engine.find_media_copies(item).await {
                        for found in matches {
                            copies.push(crate::state::media_copy_ref(&found));
                            copies.extend(found.alternate_copies);
                        }
                    }
                    let mut unique = Vec::<cinlum_core::ServerCopyRef>::new();
                    for copy in copies {
                        if let Some(existing) = unique
                            .iter_mut()
                            .find(|c| c.server_id == copy.server_id && c.item_id == copy.item_id)
                        {
                            if copy.library_title.is_some() {
                                existing.library_title = copy.library_title;
                            }
                        } else {
                            unique.push(copy);
                        }
                    }
                    let mut tasks = tokio::task::JoinSet::new();
                    for copy in unique {
                        let engine = Arc::clone(&engine);
                        tasks.spawn(async move {
                            let overview = tokio::time::timeout(
                                std::time::Duration::from_secs(6),
                                engine.get_media_overview(
                                    copy.server_id.clone(),
                                    copy.item_id.clone(),
                                ),
                            )
                            .await;
                            let detail = overview.ok().and_then(Result::ok);
                            (copy, detail)
                        });
                    }
                    let mut resolved = Vec::new();
                    while let Some(result) = tasks.join_next().await {
                        if let Ok(copy) = result {
                            resolved.push(copy);
                        }
                    }
                    resolved
                })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.active_profile.as_ref().map(|p| p.id.clone()) != profile {
                    return;
                }
                if !app.detail_view.same_visit(&visit)
                    || (
                        app.detail_view.server_id.clone(),
                        app.detail_view.item_id.clone(),
                    ) != key
                {
                    return;
                }
                if let Ok(copies) = response {
                    for (mut copy, detail) in copies {
                        if let Some(detail) = &detail {
                            app.detail_view.copy_offsets.insert(
                                (copy.server_id.clone(), copy.item_id.clone()),
                                detail.item.view_offset_ms,
                            );
                            app.detail_view.copy_badges.insert(
                                (copy.server_id.clone(), copy.item_id.clone()),
                                detail.item.badges.clone(),
                            );
                            copy.library_title =
                                detail.item.library_title.clone().or(copy.library_title);
                            app.detail_view
                                .set_copy_versions(copy.clone(), &detail.versions);
                        } else if !app.detail_view.playback_choices.iter().any(|c| {
                            c.copy.server_id == copy.server_id && c.copy.item_id == copy.item_id
                        }) {
                            app.detail_view.set_copy_versions(copy.clone(), &[]);
                        }
                        if let Some(existing) =
                            app.detail_view.available_copies.iter_mut().find(|c| {
                                c.server_id == copy.server_id && c.item_id == copy.item_id
                            })
                        {
                            *existing = copy;
                        } else {
                            app.detail_view.available_copies.push(copy);
                        }
                    }
                    for copy in &app.detail_view.available_copies {
                        app.detail_copy_groups.insert(
                            (copy.server_id.clone(), copy.item_id.clone()),
                            app.detail_view.available_copies.clone(),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn attach_detail_watchlist(&mut self, item: &MediaItem, cx: &mut Context<Self>) {
        if !matches!(item.media_type, MediaType::Movie | MediaType::Show) {
            return;
        }
        if let Some(key) = &self.detail_view.catalog_key
            && (item.server_type != ServerType::Plex
                || self.catalog_views.get(key).is_some_and(|view| {
                    view.detail.item.source != cinlum_core::CatalogSource::PlexDiscover
                }))
        {
            return;
        }
        // Overview and full metadata can disagree after Plex changes a match.
        // Reuse the same view (including pending edits) only for the same key.
        self.resolve_detail_watchlist(item);
        if self.detail_view.catalog_key.is_some()
            || self.detail_view.watchlist_association.is_some()
        {
            self.load_watchlist(self.detail_view.watchlist_association.clone(), cx);
        }
    }

    fn resolve_detail_watchlist(&mut self, item: &MediaItem) {
        let resolved =
            self.catalog_for_media(item, self.detail_view.watchlist_association.as_ref());
        self.detail_view.catalog_key = None;
        self.detail_view.watchlist_target = None;
        if let Some(item) = resolved {
            let key = format!("{:?}:{:?}:{}", item.source, item.media_type, item.id);
            // The shared catalog view may have been seeded by a different
            // Library copy. Retain the identifiers used by this resolution.
            self.detail_view.watchlist_target = Some(item.clone());
            self.catalog_views
                .entry(key.clone())
                .or_insert_with(|| crate::state::CatalogViewState::new(item));
            self.detail_view.catalog_key = Some(key);
        }
    }

    fn plex_metadata_scope(&self, server_id: &str) -> Option<PlexMetadataScope> {
        let profile = &self.active_profile.as_ref()?.id;
        self.servers
            .iter()
            .find(|s| {
                s.server_type == ServerType::Plex && s.profile_id == *profile && s.id == server_id
            })
            .map(PlexMetadataScope::for_server)
    }

    pub(crate) fn plex_metadata_pending(&self, item: &MediaItem) -> bool {
        if self.pending_plex_metadata.is_empty() {
            return false;
        }
        let Some(scope) = self.plex_metadata_scope(&item.server_id) else {
            return false;
        };
        self.pending_plex_metadata.iter().any(|((_, id), entry)| {
            entry.scope == scope
                && (id == &item.id
                    || item.parent_id.as_ref() == Some(id)
                    || item.grandparent_id.as_ref() == Some(id))
        })
    }

    pub(crate) fn begin_plex_metadata(
        &mut self,
        item: &MediaItem,
        owner: &ProgressOwner,
        request: std::rc::Rc<()>,
    ) -> bool {
        let Some(scope) = self.plex_metadata_scope(&item.server_id) else {
            return false;
        };
        if self.plex_metadata_pending(item) {
            return false;
        }
        // Retained cards may outlive both this request and a reconnect
        // through a different account. Always recheck their association.
        if matches!(item.media_type, MediaType::Movie | MediaType::Show) {
            self.changed_plex_items
                .insert((scope.clone(), item.id.clone()));
        }
        if self.detail_view.item_id == item.id
            && self
                .plex_metadata_scope(&self.detail_view.server_id)
                .as_ref()
                == Some(&scope)
        {
            self.detail_view.catalog_key = None;
        }
        self.pending_plex_metadata.insert(
            (owner.clone(), item.id.clone()),
            PendingPlexMetadata {
                request,
                scope,
                deferred: false,
            },
        );
        true
    }

    pub(crate) fn finish_plex_metadata(
        &mut self,
        item: &MediaItem,
        owner: &ProgressOwner,
        request: &std::rc::Rc<()>,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = (owner.clone(), item.id.clone());
        let Some(active) = self.pending_plex_metadata.get_mut(&key) else {
            return false;
        };
        if !std::rc::Rc::ptr_eq(&active.request, request) {
            return false;
        }
        if self.profile_loading {
            active.deferred = true;
            return false;
        }
        let scope = active.scope.clone();
        self.pending_plex_metadata.remove(&key);
        // Even a lost response may follow a committed match. Refresh only
        // through current connections, without forwarding the old result.
        self.refresh_plex_metadata(&scope, &item.id, cx);
        true
    }

    fn refresh_plex_metadata(
        &mut self,
        scope: &PlexMetadataScope,
        item_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = &self.active_profile else {
            return;
        };
        let servers: Vec<_> = self
            .servers
            .iter()
            .filter(|s| {
                s.profile_id == profile.id
                    && s.server_type == ServerType::Plex
                    && &PlexMetadataScope::for_server(s) == scope
            })
            .map(|s| s.id.clone())
            .collect();
        if servers.is_empty() {
            return;
        }
        for id in servers {
            self.expire_plex_item(&id, item_id, true, cx);
        }
        self.refresh_all(cx);
    }

    pub(crate) fn watchlist_association(
        &self,
        server_id: &str,
        item_id: &str,
    ) -> Option<WatchlistAssociation> {
        let profile = &self.active_profile.as_ref()?.id;
        let server = self.servers.iter().find(|s| {
            s.server_type == ServerType::Plex && s.profile_id == *profile && s.id == server_id
        })?;
        self.engine.plex_watchlist_association(server, item_id).ok()
    }

    fn plex_needs_lookup(
        &self,
        server: &str,
        item: &str,
        association: Option<&WatchlistAssociation>,
    ) -> bool {
        self.plex_metadata_scope(server).is_some_and(|scope| {
            association.is_none_or(WatchlistAssociation::needs_lookup)
                || self.changed_plex_items.contains(&(scope, item.to_owned()))
        })
    }

    pub(crate) fn menu_catalog_for_media(
        &self,
        item: &MediaItem,
        association: Option<&WatchlistAssociation>,
    ) -> Option<cinlum_core::CatalogItem> {
        // Home, search and queue cards can outlive a rematch. Resolve the
        // current overview instead of trusting a retained card's Discover ID.
        if self.plex_needs_lookup(&item.server_id, &item.id, association) {
            return None;
        }
        self.catalog_for_media(item, association)
    }

    pub fn catalog_for_media(
        &self,
        item: &MediaItem,
        association: Option<&WatchlistAssociation>,
    ) -> Option<cinlum_core::CatalogItem> {
        if !matches!(item.media_type, MediaType::Movie | MediaType::Show)
            || self.plex_metadata_pending(item)
        {
            return None;
        }
        // Check before matching via IMDb/TMDB/TVDB as well. A missing GUID
        // must not let other identifiers restore the previous association.
        if item.server_type == ServerType::Plex {
            let expected = association?;
            if !expected.allows(item)
                || self
                    .watchlist_association(&item.server_id, &item.id)
                    .as_ref()
                    != Some(expected)
            {
                return None;
            }
        }
        let prefix = if item.media_type == MediaType::Show {
            "plex://show/"
        } else {
            "plex://movie/"
        };
        let discover_id = item
            .external_ids
            .plex_guid
            .as_deref()
            .and_then(|guid| guid.strip_prefix(prefix))
            .filter(|id| {
                !id.is_empty()
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            });
        let member = association.map(WatchlistAssociation::member);
        let carried = self
            .detail_view
            .catalog_key
            .as_ref()
            .filter(|_| {
                self.detail_view.server_id == item.server_id && self.detail_view.item_id == item.id
            })
            .and_then(|key| self.catalog_views.get(key))
            .map(|view| &view.detail.item);
        let existing = member
            .into_iter()
            .flat_map(|key| self.secondary.member_catalog(key))
            .chain(carried)
            .chain(self.secondary.explore_rows.iter().flat_map(|r| &r.items))
            .find(|c| matches_watchlist_target(item, c))
            .cloned();
        existing.or_else(|| {
            Some(cinlum_core::CatalogItem {
                id: discover_id?.into(),
                source: cinlum_core::CatalogSource::PlexDiscover,
                media_type: item.media_type,
                title: item.title.clone(),
                year: item.year,
                summary: item.summary.clone(),
                poster_url: item.thumb_url.clone(),
                backdrop_url: item.art_url.clone(),
                rating: item.rating,
                external_ids: item.external_ids.clone(),
                in_watchlist: false,
                seerr_status: None,
                matched_local_items: vec![],
            })
        })
    }

    pub fn select_season(&mut self, server_id: String, season_id: String, cx: &mut Context<Self>) {
        self.detail_view.select_season(&server_id, &season_id);
        let visit = self.detail_view.visit.clone();
        let request = self.detail_view.season_refresh.start(1);
        cx.notify();
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let profile_generation = self.profile_generation;
        cx.spawn(async move |weak, cx| {
            let sid = server_id.clone();
            let season = season_id.clone();
            let res = tk
                .spawn(async move { engine.get_media_overview(sid, season).await })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.profile_generation != profile_generation {
                    return;
                }
                if !app.detail_view.same_visit(&visit)
                    || app.detail_view.server_id != server_id
                    || app.detail_view.selected_season_id.as_deref() != Some(&season_id)
                    || !app.detail_view.season_refresh.finish(request)
                {
                    return;
                }
                match res {
                    Ok(Ok(season_detail)) => {
                        if app.detail_view.season_needs_retry(&season_detail.children) {
                            app.detail_cache
                                .remove(&(server_id.clone(), app.detail_view.item_id.clone()));
                            if !matches!(app.selection, Destination::MediaDetail { .. }) {
                                app.detail_reads = Default::default();
                                app.detail_view.defer_watched_refresh(true, true);
                                return;
                            }
                            app.retry_full_detail(cx);
                            app.select_season(server_id, season_id, cx);
                            return;
                        }
                        app.detail_view.episodes = season_detail.children;
                    }
                    Ok(Err(e)) => app.detail_view.season_refresh.error = Some(e.to_string()),
                    Err(e) => app.detail_view.season_refresh.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn owns_watch_change(&self, owner: &cinlum_core::ProgressOwner) -> bool {
        self.active_profile
            .as_ref()
            .and_then(|profile| {
                crate::state::mutation_owner(&self.servers, &profile.id, &owner.server_id)
            })
            .as_ref()
            == Some(owner)
    }

    fn reload_pending_watched(&mut self) {
        let view = &mut self.detail_view;
        let owner = self.active_profile.as_ref().and_then(|profile| {
            crate::state::mutation_owner(&self.servers, &profile.id, &view.server_id)
        });
        view.request_pending_watch(owner);
        self.watch_read_generation = self.watch_read_generation.wrapping_add(1);
    }

    // One background job at a time, even while the database is busy. A new
    // visit, owner, submission or replay invalidates the corresponding result.
    fn reconcile_watch_journal(&mut self, cx: &mut Context<Self>) {
        self.watch_notices.show_deferred(&mut self.toast);
        if self.watch_read_busy || self.profile_loading {
            return;
        }
        // Another process using this directory has its own replay channel.
        let periodic = self.watch_notices.periodic_recheck(
            Instant::now(),
            &mut self.next_watch_check,
            self.detail_view.pending_watched.is_some(),
        );
        let detail = self
            .detail_view
            .pending_watch_key
            .clone()
            .filter(|_| periodic || self.detail_view.retry_pending_watch);
        let notice = self.watch_notices.pending();
        if detail.is_none() && notice.is_empty() {
            return;
        }
        self.watch_read_busy = true;
        let generation = self.watch_read_generation;
        let profile = self.profile_generation;
        let engine = self.engine.clone();
        let job = self.tokio.spawn_blocking(move || {
            let view_result = detail.map(|(owner, item)| {
                let value = engine.pending_watched_request(&owner, &item);
                ((owner, item), value)
            });
            let notice_result = notice
                .into_iter()
                .map(|(choice, check)| {
                    let result = engine
                        .pending_watched_request(&choice.owner, &choice.item_id)
                        .map(|saved| saved.as_ref() == Some(&choice));
                    ((choice, check), result)
                })
                .collect::<Vec<_>>();
            (view_result, notice_result)
        });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |app, cx| {
                app.watch_read_busy = false;
                if app.profile_generation != profile || app.profile_loading {
                    return;
                }
                let Ok((view, notice)) = result else { return };
                if let Some((key, value)) = view
                    && app.watch_read_generation == generation
                    && app.detail_view.pending_watch_key.as_ref() == Some(&key)
                    && app.owns_watch_change(&key.0)
                    && app.detail_view.finish_pending_watch(value)
                {
                    app.detail_cache.remove(&(key.0.server_id, key.1));
                    if matches!(app.selection, Destination::MediaDetail { .. }) {
                        app.retry_full_detail(cx);
                    } else {
                        app.detail_reads = Default::default();
                        app.detail_view.defer_watched_refresh(true, false);
                    }
                }
                for (expected, result) in notice {
                    if app.owns_watch_change(&expected.0.owner) {
                        app.watch_notices
                            .reconcile(expected, result, &mut app.toast);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_watched_replays(&mut self, cx: &mut Context<Self>) {
        use tokio::sync::broadcast::error::TryRecvError;
        let mut servers = HashSet::new();
        let mut refresh_detail = false;
        let mut refresh_season = false;
        loop {
            match self.watched_replays.try_recv() {
                Ok(event) => {
                    let receipt_failed = matches!(event, WatchedReplay::ReceiptFailed(_));
                    let (choice, accepted) = match event {
                        WatchedReplay::Accepted(choice) | WatchedReplay::ReceiptFailed(choice) => {
                            (choice, true)
                        }
                        WatchedReplay::Rejected(choice) => (choice, false),
                    };
                    if !self.owns_watch_change(&choice.owner) {
                        continue;
                    }
                    let check = if receipt_failed {
                        WatchNoticeCheck::ReceiptFailed
                    } else {
                        WatchNoticeCheck::Terminal(accepted)
                    };
                    self.watch_notices.replay(
                        &choice,
                        check,
                        &mut self.watch_submissions,
                        &mut self.error_banner,
                    );
                    if accepted && self.detail_view.server_id == choice.owner.server_id {
                        for episode in &mut self.detail_view.episodes {
                            if episode.server_id == choice.owner.server_id
                                && episode.id == choice.item_id
                            {
                                episode.is_watched = choice.watched;
                            }
                        }
                    }
                    if accepted && let Some(detail) = &mut self.detail_view.detail {
                        self.detail_reads.confirm_watched(
                            &mut detail.item,
                            &choice.owner.server_id,
                            &choice.item_id,
                            choice.watched,
                        );
                    }
                    if self.detail_view.server_id == choice.owner.server_id
                        && self.detail_view.item_id == choice.item_id
                    {
                        self.reload_pending_watched();
                        if !receipt_failed {
                            self.detail_view.settle_pending_watch(&choice, false);
                        }
                    }
                    let WatchedChoice {
                        owner,
                        item_id: item,
                        ..
                    } = choice;
                    cx.notify();
                    if !accepted {
                        continue;
                    }
                    let affects_season = self
                        .detail_view
                        .replay_affects_season(&owner.server_id, &item);
                    refresh_season |= affects_season;
                    refresh_detail |= affects_season
                        || (self.detail_view.server_id == owner.server_id
                            && self.detail_view.item_id == item);
                    self.detail_cache.remove(&(owner.server_id.clone(), item));
                    servers.insert(owner.server_id);
                }
                Err(TryRecvError::Lagged(_)) => {
                    // A long suspension can overflow the notification buffer.
                    // Re-read current data without applying cross-profile values.
                    self.detail_cache.clear();
                    self.reload_pending_watched();
                    self.watch_notices.recheck();
                    servers.extend(self.servers.iter().map(|server| server.id.clone()));
                    refresh_detail = true;
                    refresh_season = true;
                }
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
        self.reconcile_watch_journal(cx);
        if servers.is_empty() {
            return;
        }
        if refresh_detail {
            self.detail_cache.remove(&(
                self.detail_view.server_id.clone(),
                self.detail_view.item_id.clone(),
            ));
        }
        if (refresh_detail || refresh_season)
            && !matches!(self.selection, Destination::MediaDetail { .. })
        {
            if refresh_detail {
                self.detail_reads = Default::default();
            }
            self.detail_view
                .defer_watched_refresh(refresh_detail, refresh_season);
        } else {
            if refresh_detail {
                self.retry_full_detail(cx);
            }
            if refresh_season && let Some(season) = self.detail_view.selected_season_id.clone() {
                self.select_season(self.detail_view.server_id.clone(), season, cx);
            }
        }
        for server in &servers {
            self.library_cache.expire_after_change(
                server,
                &self.library_view.server_id,
                self.library_snapshot.as_mut(),
                &mut self.pending_library_snapshot,
            );
        }
        if servers.contains(&self.library_view.server_id) {
            if matches!(self.selection, Destination::Library { .. }) {
                self.refresh_library(cx);
            } else {
                self.cancel_library_load();
                self.library_view.defer_refresh();
            }
        }
        self.refresh_all(cx);
    }

    pub fn set_watched(&mut self, item: MediaItem, next: bool, cx: &mut Context<Self>) {
        let engine = Arc::clone(&self.engine);
        let Some(owner) = self.active_profile.as_ref().and_then(|profile| {
            crate::state::mutation_owner(&self.servers, &profile.id, &item.server_id)
        }) else {
            self.error_banner =
                Some("This server is no longer available for the current profile.".into());
            cx.notify();
            return;
        };
        let Some(queue) = &self.progress_queue else {
            return;
        };
        let Ok(change) = engine.prepare_watched_change(owner.clone(), item.id.clone(), next) else {
            self.error_banner = Some("Could not update watched status. Please try again.".into());
            cx.notify();
            return;
        };
        // A replay can finish before the queued callback runs. Register its
        // durable request ID before submitting anything to the worker.
        let choice = WatchedChoice {
            request_id: change.request_id.clone(),
            owner: owner.clone(),
            item_id: item.id.clone(),
            watched: next,
        };
        // The previous request may still be queued if recovery fails before
        // this submission reaches the journal.
        self.watch_submissions.start(choice.clone());
        let pending = queue.watched(engine, change);
        let profile_generation = self.profile_generation;
        cx.spawn(async move |weak, cx| {
            let result = pending.await;
            let _ = weak.update(cx, |app, cx| {
                if app.profile_generation != profile_generation || !app.owns_watch_change(&owner) {
                    app.watch_submissions.finish(&choice, false);
                    return;
                }
                // The serialized writer publishes recovery events before
                // completing the new edit. Apply them first so the newer
                // direct confirmation wins even between two UI ticks.
                app.refresh_watched_replays(cx);
                app.reload_pending_watched();
                let confirmed = matches!(
                    result,
                    Ok(WatchedOutcome::Accepted(_) | WatchedOutcome::ReceiptFailed)
                );
                let queued = matches!(result, Ok(WatchedOutcome::Queued));
                let replaced = app.watch_submissions.replaced(&choice);
                let check = if queued {
                    app.watch_submissions.queued(&choice)
                } else {
                    app.watch_submissions.finish(&choice, confirmed)
                };
                let Some(check) = check else { return };
                app.watch_notices.recheck();
                if !replaced
                    && (matches!(result, Ok(WatchedOutcome::Accepted(_)))
                        || ((queued || confirmed)
                            && matches!(check, WatchNoticeCheck::Terminal(_))))
                {
                    app.detail_view.settle_pending_watch(&choice, true);
                }
                let warning = match result {
                    Ok(WatchedOutcome::Accepted(warning)) => warning,
                    // A late confirmation still updates the provider state,
                    // but its receipt cannot displace a newer pending choice.
                    Ok(WatchedOutcome::ReceiptFailed) if replaced => None,
                    Ok(WatchedOutcome::ReceiptFailed) | Ok(WatchedOutcome::Queued) => {
                        let check = if confirmed && check == WatchNoticeCheck::Queued {
                            WatchNoticeCheck::ReceiptFailed
                        } else {
                            check
                        };
                        if !matches!(check, WatchNoticeCheck::Terminal(_)) {
                            app.detail_view.install_pending_choice(&choice);
                        }
                        app.watch_notices.queue(choice, check);
                        if queued {
                            cx.notify();
                            return;
                        }
                        None
                    }
                    Ok(WatchedOutcome::InvalidInput(message)) => {
                        app.error_banner = Some(message);
                        cx.notify();
                        return;
                    }
                    Ok(WatchedOutcome::Rejected) | Err(_) => {
                        app.error_banner =
                            Some("Could not update watched status. Please try again.".into());
                        cx.notify();
                        return;
                    }
                };
                if let Some(message) = warning {
                    app.error_banner = Some(format!("Watched status updated. {message}"));
                }
                app.detail_reads.confirm(&item, Some(next), None);
                app.detail_cache
                    .remove(&(item.server_id.clone(), item.id.clone()));
                if let Some(d) = &mut app.detail_view.detail
                    && d.item.server_id == item.server_id
                    && d.item.id == item.id
                {
                    d.item.is_watched = next;
                }
                app.expire_item_library(&item.server_id);
                app.refresh_all(cx);
            });
        })
        .detach();
    }

    fn expire_item_library(&mut self, server_id: &str) {
        self.library_cache.expire_after_change(
            server_id,
            &self.library_view.server_id,
            self.library_snapshot.as_mut(),
            &mut self.pending_library_snapshot,
        );
    }

    pub(crate) fn plex_item_updated(&mut self, item: &MediaItem, cx: &mut Context<Self>) {
        self.expire_plex_item(&item.server_id, &item.id, false, cx);
        self.refresh_all(cx);
    }

    fn expire_plex_item(
        &mut self,
        server: &str,
        id: &str,
        metadata_changed: bool,
        cx: &mut Context<Self>,
    ) {
        if metadata_changed
            && self
                .media_menu
                .as_ref()
                .is_some_and(|menu| menu.depends_on(server, id))
        {
            // Dropping the lookup handle also invalidates late responses.
            self.media_menu = None;
        }
        self.detail_cache
            .remove(&(server.to_owned(), id.to_owned()));
        if metadata_changed
            && self.detail_view.server_id == server
            && self.detail_view.item_id == id
        {
            // Retire overview and full reads before they can refill the cache.
            self.detail_reads = Default::default();
            if matches!(&self.selection, Destination::MediaDetail { server_id, item_id }
                if server_id == server && item_id == id)
            {
                self.retry_detail_overview(cx);
                // Keep the old catalog view through navigation pruning, but
                // detach its actions until the new metadata confirms the ID.
                self.detail_view.catalog_key = None;
            } else {
                // A later Back must open a new visit even for the same item.
                self.detail_view = Default::default();
            }
        }
        self.expire_item_library(server);
        if matches!(&self.selection, Destination::Library { server_id, .. } if server_id == server)
        {
            self.refresh_library(cx);
        }
    }

    pub fn toggle_favorite(&mut self, item: MediaItem, cx: &mut Context<Self>) {
        let next = !item.is_favorite;
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let Some(owner) = self.active_profile.as_ref().and_then(|profile| {
            crate::state::mutation_owner(&self.servers, &profile.id, &item.server_id)
        }) else {
            self.error_banner =
                Some("This server is no longer available for the current profile.".into());
            cx.notify();
            return;
        };
        let iid = item.id.clone();
        let profile_generation = self.profile_generation;
        cx.spawn(async move |weak, cx| {
            let result = tk
                .spawn(async move { engine.set_favorite_for_owner(owner, iid, next).await })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.profile_generation != profile_generation {
                    return;
                }
                if !matches!(result, Ok(Ok(()))) {
                    app.error_banner =
                        Some("Could not update favorite status. Please try again.".into());
                    cx.notify();
                    return;
                }
                app.detail_reads.confirm(&item, None, Some(next));
                app.detail_cache
                    .remove(&(item.server_id.clone(), item.id.clone()));
                if let Some(d) = &mut app.detail_view.detail
                    && d.item.server_id == item.server_id
                    && d.item.id == item.id
                {
                    d.item.is_favorite = next;
                }
                app.expire_item_library(&item.server_id);
                cx.notify();
            });
        })
        .detach();
    }

    // ---- Video & Audio Playback ----

    fn advance_playback(&mut self) {
        self.preparing_queue = None;
        if let Some(request) = self.link_lookup.take() {
            request.abort();
        }
        self.playback_generation = self.playback_generation.wrapping_add(1);
    }

    pub fn play_by_id(
        &mut self,
        server_id: String,
        item_id: String,
        fallback_title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !RoomMedia::permits_launch(None, self.engine.wt_state().as_ref()) {
            self.error_banner = Some("The host controls room playback.".into());
            cx.notify();
            return;
        }
        self.cancel_opening_video();
        if let Some(v) = &self.active_video
            && v.transitioning
        {
            self.resume_after_failed_transition();
        }
        self.advance_playback();
        let generation = self.playback_generation;
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let sid = server_id.clone();
        let iid = item_id.clone();
        cx.spawn_in(window, async move |weak, cx| {
            let det = tk
                .spawn(async move { engine.get_media_playback_detail(sid, iid).await })
                .await;
            let _ = weak.update_in(cx, |app, window, cx| {
                if app.playback_generation != generation {
                    return;
                }
                if let Ok(Ok(detail)) = det {
                    app.play_item(detail.item, None, window, cx);
                } else {
                    app.error_banner = Some(format!("Failed to load {fallback_title}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn play_item(
        &mut self,
        item: MediaItem,
        version_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match item.media_type {
            MediaType::Track => self.play_audio_tracks(vec![item], 0, window, cx),
            MediaType::Album => self.play_album(item, window, cx),
            MediaType::Artist => self.open_detail(item.server_id, item.id, cx),
            _ => {
                let room_media = self
                    .active_video
                    .as_ref()
                    .filter(|v| {
                        self.playback_restore.is_some()
                            && version_id.as_ref() == Some(&v.session.version_id)
                            && v.item.id == item.id
                            && v.item.server_id == item.server_id
                    })
                    .and_then(|v| v.room_media.clone())
                    .filter(|media| media.is_current(self.engine.wt_state().as_ref()));
                self.play_video(
                    item,
                    version_id,
                    None,
                    room_media.map(VideoLaunch::Follow).unwrap_or_default(),
                    window,
                    cx,
                );
            }
        }
    }

    fn play_album(&mut self, album: MediaItem, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(detail) = &self.detail_view.detail
            && detail.item.server_id == album.server_id
            && detail.item.id == album.id
        {
            let tracks = crate::playback::album_tracks(&detail.children);
            if !tracks.is_empty() {
                self.play_audio_tracks(tracks, 0, window, cx);
                return;
            }
        }
        let engine = self.engine.clone();
        let tk = self.tokio.clone();
        self.album_generation = self.album_generation.wrapping_add(1);
        let album_generation = self.album_generation;
        let generation = self.audio_generation;
        let playback = self.playback_generation;
        cx.spawn_in(window, async move |weak, cx| {
            let result = tk
                .spawn(async move { engine.get_media_overview(album.server_id, album.id).await })
                .await;
            let _ = weak.update_in(cx, |app, window, cx| {
                if app.album_generation != album_generation
                    || app.audio_generation != generation
                    || app.playback_generation != playback
                {
                    return;
                }
                let tracks = result
                    .ok()
                    .and_then(Result::ok)
                    .map(|d| crate::playback::album_tracks(&d.children))
                    .unwrap_or_default();
                if tracks.is_empty() {
                    app.error_banner =
                        Some("Could not load playable tracks for this album.".into());
                    cx.notify();
                } else {
                    app.play_audio_tracks(tracks, 0, window, cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn play_queued(
        &mut self,
        id: u64,
        advance: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(entry) = self
            .video_queue
            .entries()
            .iter()
            .find(|entry| entry.id == id)
        {
            self.play_video(
                entry.item.clone(),
                None,
                None,
                VideoLaunch::queued(id, advance, self.engine.wt_state().as_ref()),
                window,
                cx,
            );
        }
    }

    pub(crate) fn visible_error(&self) -> Option<&str> {
        self.error_banner
            .as_deref()
            .or_else(|| self.video_queue.failure_message())
    }

    fn video_open_failed(
        &mut self,
        launch: &VideoLaunch,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let VideoLaunch::Queued { id, .. } = launch {
            self.video_queue.failed(*id, message);
        } else {
            self.error_banner = Some(message);
        }
        if self.opening_video.is_some() {
            self.cancel_opening_video();
        } else {
            self.resume_after_failed_transition();
        }
        // An explicit choice in Up Next should never start a different title.
        // Automatic and manual Next can continue the current series once.
        let successor = self
            .active_video
            .as_ref()
            .and_then(|v| v.session.next_item.as_ref());
        if let Some((next, continuation)) = launch.session_fallback(successor)
            && self.can_advance_video()
        {
            self.play_video(next.clone(), None, None, continuation, window, cx);
        }
        cx.notify();
    }

    pub(crate) fn play_together(
        &mut self,
        item: MediaItem,
        target: RoomMedia,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.play_video(item, None, None, VideoLaunch::Together(target), window, cx);
    }

    fn play_video(
        &mut self,
        item: MediaItem,
        version_id: Option<String>,
        prepared: Option<cinlum_core::PlaybackSessionInfo>,
        launch: VideoLaunch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !launch.permits(self.engine.wt_state().as_ref()) {
            self.playback_restore = None;
            self.error_banner = Some("The host controls room playback.".into());
            cx.notify();
            return;
        }
        self.cancel_opening_video();
        let room_media = match &launch {
            VideoLaunch::Follow(media) => Some(media.clone()),
            _ => None,
        };
        // A saved library can wait; don't compete with starting a video for server bandwidth.
        if self.library_view.is_refreshing {
            self.library_generation = self.library_generation.wrapping_add(1);
            if let Some(request) = self.library_load_abort.take() {
                request.abort();
            }
            self.library_view.is_refreshing = false;
        }
        let item = if version_id.is_none() && room_media.is_none() {
            let mut selected = crate::state::media_copy_ref(&item);
            for copy in &item.alternate_copies {
                if cinlum_core::services::versions::resolution_rank(copy.resolution.as_deref())
                    > cinlum_core::services::versions::resolution_rank(
                        selected.resolution.as_deref(),
                    )
                {
                    selected = copy.clone();
                }
            }
            crate::state::DetailPlaybackChoice {
                resolution: selected.resolution.clone(),
                copy: selected,
                version_id: None,
                format: String::new(),
            }
            .item(&item)
        } else {
            item
        };
        // A media change keeps the overlay, renderer, PiP and last frame alive.
        self.advance_playback();
        if matches!(launch, VideoLaunch::Queued { .. }) {
            self.preparing_queue = Some(launch.clone());
        }
        let continuation =
            self.active_video
                .as_ref()
                .map(|v| crate::player_actions::PlaybackRestore {
                    server_id: item.server_id.clone(),
                    item_id: item.id.clone(),
                    position_ms: None,
                    requested_quality: None,
                    playing: true,
                    volume: v.volume,
                    muted: v.is_muted,
                    speed: v.speed,
                    zoom: v.zoom,
                    fit: v.fit_mode,
                    audio_delay_ms: v.audio_delay_ms,
                    subtitle_delay_ms: v.subtitle_delay_ms,
                    subtitle_position: v.subtitle_position,
                });
        if let Some(v) = &mut self.active_video {
            v.transitioning = true;
            v.stall.waiting = None;
            v.transition_transport = Default::default();
            v.is_buffering = true;
            if let Some(player) = &v.player {
                player.set_flag("pause", true);
            }
        }
        cx.notify();
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let sid = item.server_id.clone();
        let iid = item.id.clone();
        let generation = self.playback_generation;
        let restore = self
            .playback_restore
            .take()
            .filter(|r| r.server_id == sid && r.item_id == iid)
            .or(continuation);
        let quality = restore
            .as_ref()
            .and_then(|r| r.replacement_quality(&sid, &iid))
            .unwrap_or(self.settings.transcode_quality);

        cx.spawn_in(window, async move |weak, cx| {
            let res = tk
                .spawn(async move {
                    let (detail, mut session, plex_part) = match prepared {
                        Some(session) => (None, session, None),
                        None => {
                            engine
                                .prepare_video_with_part(sid, iid, version_id, quality)
                                .await?
                        }
                    };
                    let resolved_item = detail.as_ref().map(|d| d.item.clone()).unwrap_or(item);
                    if let Some(position) = restore.as_ref().and_then(|r| r.position_ms) {
                        session.resume_position_ms = position;
                    }
                    Ok::<_, cinlum_core::CinlumError>((
                        resolved_item,
                        detail,
                        session,
                        restore,
                        plex_part,
                    ))
                })
                .await;

            let _ = weak.update_in(cx, |app, window, cx| {
                if app.playback_generation != generation {
                    return;
                }
                app.preparing_queue = None;
                if launch.was_removed(&app.video_queue) {
                    app.resume_previous_video();
                    cx.notify();
                    return;
                }
                let current = app.engine.wt_state();
                if !launch.permits(current.as_ref()) {
                    app.resume_after_failed_transition();
                    cx.notify();
                    return;
                }
                match res {
                    Ok(Ok((resolved_item, detail, mut session, restore, plex_part))) => {
                        if let Err(error) = crate::state::RoomPublication::validate_replacement(
                            current.as_ref(),
                            room_media.as_ref(),
                            &resolved_item,
                        ) {
                            app.reject_room_item(&launch, error, window, cx);
                            return;
                        }
                        if let Some(room) = current.as_ref().filter(|_| room_media.is_some()) {
                            if room.cinlum_server_id.as_ref() == Some(&resolved_item.server_id)
                                && room.cinlum_item_id.as_ref() == Some(&resolved_item.id)
                                && room.cinlum_version_id.as_ref().is_some_and(|id| {
                                    id != &session.version_id
                                        || detail.as_ref().is_some_and(|detail| {
                                            !RoomMedia::version_available(
                                                &resolved_item,
                                                &detail.versions,
                                                id,
                                            )
                                        })
                                })
                            {
                                app.resume_after_failed_transition();
                                app.error_banner =
                                    Some("The room’s selected version is unavailable.".into());
                                if let Some(media) = &room_media {
                                    media.report(&app.engine, "idle", Some("unmatched"));
                                }
                                cx.notify();
                                return;
                            }
                            session.resume_position_ms =
                                room.position_ms.saturating_add(room.local_offset_ms).max(0);
                        }
                        if resolved_item.media_type == MediaType::Track {
                            if !RoomMedia::permits_launch(None, current.as_ref()) {
                                app.resume_after_failed_transition();
                                app.error_banner = Some("The host controls room playback.".into());
                                cx.notify();
                                return;
                            }
                            app.play_audio_tracks(vec![resolved_item], 0, window, cx);
                            return;
                        }
                        let selected_audio_id = session
                            .audio_streams
                            .iter()
                            .find(|s| s.is_selected)
                            .or_else(|| session.audio_streams.first())
                            .map(|s| s.id.clone());
                        let selected_subtitle_id = session
                            .subtitle_streams
                            .iter()
                            .find(|s| s.is_selected)
                            .map(|s| s.id.clone());

                        let audio_ord = selected_audio_id
                            .as_deref()
                            .and_then(|aid| session.audio_streams.iter().position(|s| s.id == aid));
                        let embedded_subs: Vec<&MediaStream> = session
                            .subtitle_streams
                            .iter()
                            .filter(|s| !s.is_external)
                            .collect();
                        let sel_sub_obj = selected_subtitle_id
                            .as_deref()
                            .and_then(|sid| session.subtitle_streams.iter().find(|s| s.id == sid));
                        let sub_ord = sel_sub_obj.and_then(|sub| {
                            if sub.is_external {
                                None
                            } else {
                                embedded_subs.iter().position(|s| s.id == sub.id)
                            }
                        });
                        let ext_sub = sel_sub_obj
                            .filter(|s| s.is_external)
                            .and_then(|s| s.external_url.as_deref())
                            .filter(|url| !url.is_empty());

                        let (selected_subtitle_id, pending_subtitle) =
                            if sel_sub_obj.is_some_and(|s| s.is_external) {
                                if ext_sub.is_none() {
                                    app.error_banner =
                                        Some("The selected subtitle has no source.".into());
                                }
                                (
                                    None,
                                    selected_subtitle_id
                                        .filter(|_| ext_sub.is_some())
                                        .map(|id| (id, false)),
                                )
                            } else {
                                (selected_subtitle_id, None)
                            };
                        // EOF consumes the confirmed clock, and a queue retry may
                        // interrupt a nonseekable stream. Keep the paused player
                        // intact in both cases until the replacement succeeds.
                        let previous_player = app
                            .active_video
                            .as_ref()
                            .filter(|v| {
                                !v.ended_notified && !matches!(launch, VideoLaunch::Queued { .. })
                            })
                            .and_then(|v| v.player.clone());
                        // Keep the current track running until the paused video confirms FILE_LOADED.
                        let staged = stage_video_open(
                            app.active_video.is_some(),
                            app.active_audio.is_some(),
                            &launch,
                        );
                        let loaded =
                            if let Some(player) = previous_player.filter(|p| !p.is_loading()) {
                                player
                                    .load_video(
                                        &session,
                                        &app.settings,
                                        audio_ord,
                                        sub_ord,
                                        ext_sub,
                                        staged,
                                    )
                                    .map(|_| player)
                            } else {
                                MpvPlayer::start_video(
                                    &session,
                                    &app.settings,
                                    audio_ord,
                                    sub_ord,
                                    ext_sub,
                                    staged,
                                )
                            };
                        if staged && let Err(error) = &loaded {
                            if let Some(media) = &room_media {
                                media.report(&app.engine, "idle", Some("unmatched"));
                            }
                            app.video_open_failed(
                                &launch,
                                format!("Playback failed: {error}"),
                                window,
                                cx,
                            );
                            return;
                        }
                        let (player, error) = match loaded {
                            Ok(player) => (Some(player), None),
                            Err(error) => (None, Some(error.to_string())),
                        };
                        let video = ActiveVideoState {
                            plex_part,
                            reopening: false,
                            stall: Default::default(),
                            pending_publication: None,
                            room_media,
                            quality,
                            transitioning: false,
                            transition_transport: Default::default(),
                            menu_trigger: None,
                            menu_anchor: Default::default(),
                            duration_ms: resolved_item.duration_ms,
                            current_time_ms: session.resume_position_ms,
                            item: resolved_item,
                            detail,
                            session,
                            player,
                            current_frame: None,
                            video_aspect: None,
                            is_playing: error.is_none(),
                            is_buffering: error.is_none(),
                            volume: 1.0,
                            is_muted: false,
                            speed: 1.0,
                            zoom: 1.0,
                            fit_mode: crate::state::VideoFit::Fit,
                            panel: None,
                            audio_delay_ms: 0,
                            subtitle_delay_ms: 0,
                            subtitle_position: 100,
                            audio_devices: vec![],
                            audio_device: "auto".into(),
                            queue: vec![],
                            sleep_deadline: None,
                            sleep_at_end: false,
                            pending_surface_click: None,
                            buffered_until_ms: 0,
                            active_skip_key: None,
                            cancelled_auto_skip: HashSet::new(),
                            dismissed_skips: HashSet::new(),
                            seek_dragging: false,
                            volume_dragging: false,
                            volume_frame_pending: false,
                            seek_preview_ms: None,
                            seek_preview_x: 0.0,
                            bif: None,
                            bif_preview_index: None,
                            bif_preview: None,
                            online_subtitles: vec![],
                            subtitle_criteria: None,
                            video_requests: crate::state::VideoRequests::new(generation),
                            subtitle_search_busy: false,
                            subtitle_search_complete: false,
                            subtitle_search_error: None,
                            selected_audio_id,
                            selected_subtitle_id,
                            pending_subtitle,
                            subtitle_revision: 0,
                            show_controls: true,
                            show_audio_menu: false,
                            show_sub_menu: false,
                            show_chapters_menu: false,
                            last_interaction: Instant::now(),
                            playback_feedback: None,
                            osd_toast: None,
                            toast_expires_at: None,
                            scrub_bounds: Arc::new(Mutex::new(None)),
                            volume_bounds: Arc::new(Mutex::new(None)),
                            error,
                            confirmed_ms: None,
                            discord_playing: None,
                            last_reported_ms: -1,
                            ended_notified: false,
                            active_skip: None,
                            auto_skip_started_epoch_ms: None,
                        };
                        let opening = OpeningVideo {
                            video,
                            restore,
                            launch,
                        };
                        if staged {
                            app.opening_video = Some(opening);
                        } else {
                            app.activate_video(opening, window, cx);
                        }
                    }
                    Ok(Err(e)) => {
                        if let Some(media) = &room_media {
                            media.report(&app.engine, "idle", Some("unmatched"));
                        }
                        app.video_open_failed(&launch, format!("Playback failed: {e}"), window, cx);
                    }
                    Err(e) => {
                        if let Some(media) = &room_media {
                            media.report(&app.engine, "idle", Some("unmatched"));
                        }
                        app.video_open_failed(
                            &launch,
                            format!("Playback task error: {e}"),
                            window,
                            cx,
                        );
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn opening_player(&self) -> Option<&Arc<MpvPlayer>> {
        self.opening_video.as_ref()?.video.player.as_ref()
    }

    fn poll_opening_video(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The previous player is already paused while Plex prepares metadata.
        // Retire that generation on the next frame, even if the request stalls.
        if let Some(launch) = &self.preparing_queue
            && (launch.was_removed(&self.video_queue)
                || !launch.permits(self.engine.wt_state().as_ref()))
        {
            self.advance_playback();
            self.resume_previous_video();
            cx.notify();
            return;
        }
        let Some(opening) = &mut self.opening_video else {
            return;
        };
        if opening.launch.was_removed(&self.video_queue) {
            self.cancel_opening_video();
            cx.notify();
            return;
        }
        let current = self.engine.wt_state();
        if !opening.launch.permits(current.as_ref()) {
            self.cancel_opening_video();
            cx.notify();
            return;
        }
        if let Err(error) = crate::state::RoomPublication::validate_replacement(
            current.as_ref(),
            opening.video.room_media.as_ref(),
            &opening.video.item,
        ) {
            let launch = opening.launch.clone();
            self.reject_room_item(&launch, error, window, cx);
            return;
        }
        let Some(player) = &opening.video.player else {
            return;
        };
        let stats = player.poll_stats();
        let loading = player.is_loading();
        let timed_out = opening
            .video
            .stall
            .timed_out(Instant::now(), loading.then_some(0));
        if loading && !timed_out {
            return;
        }
        if let Some(error) = stats
            .error
            .or_else(|| timed_out.then(|| "Stream opening timed out.".into()))
        {
            if let Some(media) = &opening.video.room_media {
                media.report(&self.engine, "idle", Some("unmatched"));
            }
            let launch = opening.launch.clone();
            self.video_open_failed(&launch, format!("Playback failed: {error}"), window, cx);
        } else if let Some(opening) = self.opening_video.take() {
            self.activate_video(opening, window, cx);
        }
    }

    fn reopen_video(
        v: &mut ActiveVideoState,
        settings: &AppSettings,
        fresh: bool,
        thumbnail: bool,
    ) -> anyhow::Result<()> {
        let old = v.player.as_ref().expect("reopening an active player");
        let mut session = v.session.clone();
        session.resume_position_ms = v.confirmed_ms.unwrap_or(session.resume_position_ms);
        let audio = session
            .audio_streams
            .iter()
            .position(|s| Some(&s.id) == v.selected_audio_id.as_ref());
        let subtitle = session
            .subtitle_streams
            .iter()
            .filter(|s| !s.is_external)
            .position(|s| Some(&s.id) == v.selected_subtitle_id.as_ref());
        let sidecar = session
            .subtitle_streams
            .iter()
            .find(|s| s.is_external && Some(&s.id) == v.selected_subtitle_id.as_ref())
            .and_then(|s| s.external_url.as_deref());
        let player = if fresh || old.is_loading() {
            old.stop_immediately();
            MpvPlayer::start_video(&session, settings, audio, subtitle, sidecar, true)
        } else {
            old.load_video(&session, settings, audio, subtitle, sidecar, true)
                .map(|_| old.clone())
        }?;
        player.set_double("volume", v.volume * 100.0);
        player.set_flag("mute", v.is_muted);
        player.set_double("speed", v.speed);
        player.set_double("audio-delay", v.audio_delay_ms as f64 / 1000.0);
        player.set_double("sub-delay", v.subtitle_delay_ms as f64 / 1000.0);
        v.pending_subtitle = if sidecar.is_some() {
            v.selected_subtitle_id.take().map(|id| (id, false))
        } else {
            None
        };

        player.set_double("sub-pos", v.subtitle_position as f64);
        player.set_string("audio-device", &v.audio_device);
        player.set_video_fit(v.fit_mode, thumbnail);
        v.player = Some(player);
        v.reopening = true;
        v.stall.waiting = None;
        Ok(())
    }

    fn cancel_opening_video(&mut self) {
        let Some(opening) = self.opening_video.take() else {
            return;
        };
        let Some(v) = &mut self.active_video else {
            return;
        };
        if let (Some(old), Some(new)) = (&v.player, &opening.video.player)
            && Arc::ptr_eq(old, new)
        {
            // The handle was reused. Reopen the previous session at its last
            // confirmed position without changing the displayed item or quality.
            if let Err(error) = Self::reopen_video(
                v,
                &self.settings,
                false,
                self.mini_player.is_some() || self.pip_window.is_some(),
            ) {
                v.player = None;
                v.reopening = false;
                self.engine.clear_discord_presence();
                v.error
                    .get_or_insert_with(|| format!("Could not resume previous video: {error}"));
                v.transitioning = false;
                v.is_buffering = false;
                return;
            }
        }
        // Removing a queue entry is intentional. Use the same native rollback
        // as a rejected open, without showing a playback failure.
        if opening.launch.was_removed(&self.video_queue) {
            self.resume_previous_video();
        } else {
            self.resume_after_failed_transition();
        }
    }

    fn activate_video(
        &mut self,
        opening: OpeningVideo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Use the very same room state for validation and publication.
        // The engine also checks its identity and epoch on the actual send.
        let current = self.engine.wt_state();
        if !opening.launch.permits(current.as_ref()) {
            self.opening_video = Some(opening);
            self.cancel_opening_video();
            cx.notify();
            return;
        }
        if let Err(error) = crate::state::RoomPublication::validate_replacement(
            current.as_ref(),
            opening.video.room_media.as_ref(),
            &opening.video.item,
        ) {
            let launch = opening.launch.clone();
            self.opening_video = Some(opening);
            self.reject_room_item(&launch, error, window, cx);
            return;
        }
        self.stop_audio(cx);
        let OpeningVideo {
            launch,
            mut video,
            mut restore,
        } = opening;
        let activated_quality = restore
            .as_ref()
            .and_then(|r| r.replacement_quality(&video.item.server_id, &video.item.id));
        crate::playback::order_chapters(&mut video.session.chapters);
        // Sleep may have been changed or cancelled while the stream was loading.
        if let Some(previous) = &self.active_video {
            if activated_quality.is_some() {
                video.cancelled_auto_skip = crate::state::replacement_cancellations(
                    &previous.item,
                    &video.item,
                    &previous.cancelled_auto_skip,
                );
            }
            video.sleep_deadline = previous.sleep_deadline;
            video.sleep_at_end =
                previous.sleep_at_end && crate::state::same_video_item(&previous.item, &video.item);
            if let Some(target) = &mut restore {
                target.refresh_transport(
                    previous.transition_transport,
                    previous.is_playing,
                    previous.volume,
                    previous.is_muted,
                );
                target.speed = previous.speed;
                target.zoom = previous.zoom;
                target.fit = previous.fit_mode;
                target.audio_delay_ms = previous.audio_delay_ms;
                target.subtitle_delay_ms = previous.subtitle_delay_ms;
                target.subtitle_position = previous.subtitle_position;
            }
        }
        let previous_frame = self
            .active_video
            .as_mut()
            .and_then(|v| v.current_frame.take());
        self.submit_progress(
            self.active_video
                .as_ref()
                .and_then(|v| Progress::video(v, "stopped")),
        );

        self.secondary.wt_state = current;
        if let Some(wt) = &self.secondary.wt_state
            && wt.is_connected
        {
            if video.room_media.is_none()
                && wt.is_host
                && wt.can_control
                && video.item.media_type != MediaType::Channel
            {
                video.pending_publication = Some(crate::state::RoomPublication::new(wt));
                if video.error.is_none()
                    && video.player.as_ref().is_some_and(|p| !p.is_loading())
                    && let Err(error) = publish_room_video(&self.engine, &mut video)
                {
                    Self::set_video_toast(&mut video, error.to_string());
                    self.error_banner = Some(error.to_string());
                }
            } else if let Some(media) = &video.room_media {
                media.report(&self.engine, "ready", Some("matched"));
            }
        }

        // A staged open can still roll back until activation. Retire the old
        // activity here and publish the replacement on its first running clock.
        if self.active_video.is_some() {
            self.engine.clear_discord_presence();
        }

        // Queued opens always stage until libmpv confirms FILE_LOADED.
        self.video_queue.activated(&launch);
        self.media_menu = None;
        video.current_frame = previous_frame;
        self.active_video = Some(video);
        if let Some(quality) = activated_quality {
            self.settings.transcode_quality = quality;
            self.persist_settings(cx);
        }
        self.initialize_player_controls(restore, window, cx);
        if self
            .active_video
            .as_ref()
            .is_some_and(|v| v.subtitle_revision != 0)
        {
            self.remember_video_tracks();
        }
        if let Some(room) = self.secondary.wt_state.as_ref().filter(|r| r.is_connected)
            && let Some(video) = &mut self.active_video
            && video
                .room_media
                .as_ref()
                .is_some_and(|m| m.is_current(Some(room)))
        {
            video.speed = room.playback_rate;
            video.is_playing = room.is_playing;
            if let Some(player) = &video.player {
                player.command(&[
                    "seek",
                    &format!(
                        "{:.3}",
                        room.position_ms.saturating_add(room.local_offset_ms).max(0) as f64
                            / 1000.0
                    ),
                    "absolute",
                ]);
                player.set_double("speed", room.playback_rate);
                player.set_flag("pause", !room.is_playing);
            }
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn reject_room_item(
        &mut self,
        launch: &VideoLaunch,
        error: cinlum_core::CinlumError,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Permission loss cancels separately. Only an item-specific refusal
        // marks a queued title for retry and allows Next to try the successor.
        self.video_open_failed(launch, error.to_string(), window, cx);
        if let Some(video) = &mut self.active_video {
            Self::set_video_toast(video, error.to_string());
        }
    }

    fn resume_after_failed_transition(&mut self) {
        if let Some(v) = &mut self.active_video {
            let message = if v.ended_notified {
                "Could not start the next video."
            } else {
                "Could not switch media. Continuing the previous video."
            };
            Self::set_video_toast(v, message);
        }
        self.resume_previous_video();
    }

    fn resume_previous_video(&mut self) {
        if let Some(v) = &mut self.active_video {
            v.transitioning = false;
            v.is_buffering = false;
            if !v.ended_notified
                && let Some(player) = &v.player
            {
                v.is_playing = v.transition_transport.playing(v.is_playing, false);
                player.set_flag("pause", !v.is_playing);
            }
        }
    }

    pub fn close_video_player(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.opening_video = None;
        if self.mini_player.take().is_some() {
            window.focus(&self.focus_handle, cx);
        }
        self.advance_playback();
        self.video_return_from_pip(cx);
        #[cfg(target_os = "macos")]
        {
            self.attached_video_player = None;
            self.last_ambient_rgba = None;
            self.last_native_has_frame = false;
            if let Some(surface) = &self.video_surface {
                surface.clear();
            }
        }
        if let Some(mut v) = self.active_video.take() {
            if let Some(old_frame) = v.current_frame.take() {
                let _ = window.drop_image(old_frame);
            }
            self.submit_progress(Progress::video(&v, "stopped"));
            self.library_cache.expire_after_change(
                &v.item.server_id,
                &self.library_view.server_id,
                self.library_snapshot.as_mut(),
                &mut self.pending_library_snapshot,
            );
            if let Some(player) = &v.player {
                player.stop_immediately();
            }
            drop(v.player);
            if let Some(media) = &v.room_media {
                media.report(
                    &self.engine,
                    "idle",
                    Some(RoomMedia::idle_match(v.error.is_none())),
                );
            }
            self.engine.clear_discord_presence();
            self.refresh_all(cx);
        }
        cx.notify();
    }

    pub fn video_touch_hud(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = &mut self.active_video {
            let was_hidden = !v.show_controls;
            v.show_controls = true;
            v.last_interaction = Instant::now();
            if was_hidden {
                cx.notify();
            }
        }
    }

    pub(crate) fn set_video_toast(v: &mut ActiveVideoState, msg: impl Into<String>) {
        v.osd_toast = Some(msg.into());
        v.toast_expires_at = Some(Instant::now() + Duration::from_millis(1600));
        v.show_controls = true;
        v.last_interaction = Instant::now();
    }

    pub fn video_toggle_play_pause(&mut self, cx: &mut Context<Self>) {
        if !self.can_control_video() {
            return;
        }
        let mut report = None;
        if let Some(v) = &mut self.active_video {
            let next_pause = v.is_playing;
            if v.transitioning {
                // Both streams stay paused until activation or rollback.
                v.transition_transport.set(!next_pause);
            } else if let Some(p) = &v.player {
                p.set_flag("pause", next_pause);
            }
            v.is_playing = !next_pause;
            v.playback_feedback = Some(crate::state::PlaybackFeedback {
                playing: v.is_playing,
                started: Instant::now(),
            });
            v.osd_toast = None;
            v.toast_expires_at = None;
            v.show_controls = true;
            v.last_interaction = Instant::now();
            report = Progress::video(v, if v.is_playing { "playing" } else { "paused" });
            if self
                .secondary
                .wt_state
                .as_ref()
                .is_some_and(|r| r.is_connected)
            {
                if v.is_playing {
                    self.engine.wt_play();
                } else {
                    self.engine.wt_pause(v.current_time_ms);
                }
            }
        }
        self.submit_progress(report);
        cx.notify();
    }

    pub fn video_seek_to_ms(&mut self, target_ms: i64, cx: &mut Context<Self>) -> bool {
        let permitted = self.can_control_video();
        let Some(v) = &mut self.active_video else {
            return false;
        };
        let Some(player) = &v.player else {
            return false;
        };
        let target = crate::playback::bounded_seek(target_ms, v.duration_ms);
        if !crate::playback::accept_seek(permitted, v.transitioning, v.error.is_some(), || {
            player
                .try_command(&[
                    "seek",
                    &format!("{:.3}", target as f64 / 1000.0),
                    "absolute",
                ])
                .is_ok()
        }) {
            return false;
        }
        v.dismissed_skips.clear();
        v.auto_skip_started_epoch_ms = None;
        v.current_time_ms = target;
        v.osd_toast = None;
        v.toast_expires_at = None;
        v.show_controls = true;
        v.last_interaction = Instant::now();
        if self
            .secondary
            .wt_state
            .as_ref()
            .is_some_and(|r| r.is_connected)
        {
            self.engine.wt_seek(target);
        }
        cx.notify();
        true
    }

    pub fn video_seek_relative(&mut self, delta_secs: f64, cx: &mut Context<Self>) {
        let Some(v) = &self.active_video else { return };
        let target = v
            .current_time_ms
            .saturating_add((delta_secs * 1000.0) as i64);
        if self.video_seek_to_ms(target, cx)
            && let Some(v) = &mut self.active_video
        {
            Self::set_video_toast(v, format!("{:+}s", delta_secs as i32));
        }
    }

    pub fn video_toggle_mute(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = &mut self.active_video {
            v.is_muted = !v.is_muted;
            if let Some(p) = &v.player {
                p.set_flag("mute", v.is_muted);
            }
            Self::set_video_toast(v, if v.is_muted { "Muted" } else { "Unmuted" });
            cx.notify();
        }
    }

    fn send_video_volume(v: &mut ActiveVideoState) {
        v.volume_frame_pending = false;
        if let Some(p) = &v.player {
            p.set_double("volume", v.volume * 100.0);
            p.set_flag("mute", v.is_muted);
        }
    }

    pub fn video_set_volume(&mut self, vol: f64, cx: &mut Context<Self>) {
        if let Some(v) = &mut self.active_video {
            v.volume = vol.clamp(0.0, 1.0);
            v.is_muted = v.volume <= 0.005;
            Self::send_video_volume(v);
            Self::set_video_toast(v, format!("Volume {}%", (v.volume * 100.0) as i32));
            cx.notify();
        }
    }

    pub fn video_drag_volume(
        &mut self,
        x: gpui::Pixels,
        finish: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(v) = self.active_video.as_mut().filter(|v| v.volume_dragging) else {
            return false;
        };
        v.last_interaction = Instant::now();
        let bounds = *v.volume_bounds.lock().unwrap();
        let mut volume = v.volume;
        if let Some(b) = bounds.filter(|b| b.size.width > px(0.0)) {
            let ratio = f32::from(x - b.origin.x) / f32::from(b.size.width);
            volume = f64::from(ratio.clamp(0.0, 1.0));
        }
        if finish {
            v.volume_dragging = false;
            self.video_set_volume(volume, cx);
            return true;
        }
        if v.volume == volume && v.is_muted == (volume <= 0.005) {
            return true;
        }
        v.volume = volume;
        v.is_muted = volume <= 0.005;
        cx.notify();
        // Coalesce pointer samples into one mpv update per frame. Release flushes
        // synchronously, so a queued callback cannot overwrite the final value.
        if !v.volume_frame_pending {
            v.volume_frame_pending = true;
            let owner = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                let _ = owner.update(cx, |app, _| {
                    if let Some(v) = &mut app.active_video
                        && v.volume_frame_pending
                    {
                        Self::send_video_volume(v);
                    }
                });
            });
        }
        true
    }

    pub fn video_adjust_volume(&mut self, delta: f64, cx: &mut Context<Self>) {
        let next = self
            .active_video
            .as_ref()
            .map(|v| v.volume + delta)
            .unwrap_or(1.0);
        self.video_set_volume(next, cx);
    }

    pub fn video_select_audio(
        &mut self,
        stream_id: String,
        ordinal: usize,
        title: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(v) = &mut self.active_video {
            v.selected_audio_id = Some(stream_id);
            v.show_audio_menu = false;
            if let Some(p) = &v.player {
                p.set_string("aid", &(ordinal + 1).to_string());
            }
            Self::set_video_toast(v, format!("Audio: {title}"));
            self.remember_video_tracks();
            cx.notify();
        }
    }

    pub fn video_select_subtitle(&mut self, stream: Option<MediaStream>, cx: &mut Context<Self>) {
        if let Some(opening) = &mut self.opening_video {
            if stream.is_none() {
                if opening.video.select_subtitle(None, true).is_err() {
                    self.error_banner = Some("Could not turn off subtitles.".into());
                } else {
                    opening.video.subtitle_revision =
                        opening.video.subtitle_revision.wrapping_add(1);
                }
                cx.notify();
            }
            return;
        }
        if let Some(v) = &mut self.active_video {
            if v.transitioning {
                return;
            }
            v.subtitle_revision = v.subtitle_revision.wrapping_add(1);
            v.show_sub_menu = false;
            if v.select_subtitle(stream.as_ref(), true).is_err() {
                Self::set_video_toast(v, "Could not apply subtitle selection.");
            } else if v.pending_subtitle.is_none() {
                let msg = match stream {
                    Some(st) => format!("Subtitles: {}", st.display_title),
                    None => "Subtitles Off".into(),
                };
                Self::set_video_toast(v, msg);
                self.remember_video_tracks();
            }
            cx.notify();
        }
    }

    pub fn video_skip_active_marker(&mut self, cx: &mut Context<Self>) {
        if let Some(prompt) = self
            .active_video
            .as_ref()
            .and_then(|v| v.active_skip.clone())
            && self.video_seek_to_ms(prompt.target_ms, cx)
            && let Some(v) = &mut self.active_video
        {
            v.active_skip = None;
            Self::set_video_toast(v, format!("Skipped ({})", prompt.label));
        }
    }

    // ---- Audio / Audiobook Playback ----

    pub fn play_audio_tracks(
        &mut self,
        tracks: Vec<MediaItem>,
        start_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_audio_queue(tracks, start_index, None, window, cx);
    }

    fn start_audio_queue(
        &mut self,
        tracks: Vec<MediaItem>,
        start_index: usize,
        offline: Option<cinlum_core::PlaybackSessionInfo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if tracks.is_empty() {
            return;
        }
        // Closing video advances the generation used by a pending room lookup.
        if !RoomMedia::permits_launch(None, self.engine.wt_state().as_ref()) {
            self.error_banner = Some("The host controls room playback.".into());
            cx.notify();
            return;
        }
        self.close_video_player(window, cx);
        self.stop_audio(cx);
        let idx = start_index.min(tracks.len() - 1);
        self.active_audio = Some(ActiveAudioState {
            offline_session: offline,
            progress_owner: None,
            queue: tracks,
            current_index: idx,
            player: None,
            current_time_ms: 0,
            duration_ms: 0,
            is_playing: false,
            lyrics: vec![],
            show_lyrics: false,
            confirmed_ms: None,
            last_reported_ms: -1,
            error: None,
        });
        self.load_current_audio_track(cx);
    }

    fn load_current_audio_track(&mut self, cx: &mut Context<Self>) {
        let offline = self
            .active_audio
            .as_ref()
            .and_then(|a| a.offline_session.clone());
        let Some(track) = self
            .active_audio
            .as_ref()
            .and_then(|a| a.current_track())
            .cloned()
        else {
            return;
        };
        self.audio_generation = self.audio_generation.wrapping_add(1);
        let generation = self.audio_generation;
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let sid = track.server_id.clone();
        let iid = track.id.clone();
        let fetch_lyrics = offline.is_none();

        cx.spawn(async move |weak, cx| {
            let res = tk
                .spawn(async move {
                    if let Some(session) = offline {
                        return Ok(session);
                    }
                    engine
                        .start_playback_session(
                            sid,
                            iid,
                            None,
                            cinlum_core::TranscodeQuality::Original,
                        )
                        .await
                })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if !app.active_audio.as_ref().is_some_and(|audio| {
                    audio.matches_track(app.audio_generation, generation, &track)
                }) {
                    return;
                }
                if let Some(a) = &mut app.active_audio {
                    let started = res
                        .map_err(|e| e.to_string())
                        .and_then(|result| result.map_err(|e| e.to_string()))
                        .and_then(|session| {
                            MpvPlayer::start_audio(&session, &app.settings)
                                .map(|player| (session, player))
                                .map_err(|e| e.to_string())
                        });
                    match started {
                        Ok((session, p)) => {
                            a.progress_owner = session.progress_owner;
                            a.duration_ms = track.duration_ms;
                            a.current_time_ms = session.resume_position_ms;
                            a.last_reported_ms = -1;
                            a.player = Some(p);
                            a.is_playing = true;
                            a.error = None;
                            if fetch_lyrics {
                                let engine = app.engine.clone();
                                let tk = app.tokio.clone();
                                cx.spawn(async move |weak, cx| {
                                    let sid = track.server_id.clone();
                                    let iid = track.id.clone();
                                    let Ok(Ok(lyrics)) = tk
                                        .spawn(
                                            async move { engine.get_track_lyrics(sid, iid).await },
                                        )
                                        .await
                                    else {
                                        return;
                                    };
                                    let _ = weak.update(cx, |app, cx| {
                                        if let Some(audio) = &mut app.active_audio
                                            && audio.player.is_some()
                                            && audio.matches_track(
                                                app.audio_generation,
                                                generation,
                                                &track,
                                            )
                                        {
                                            audio.lyrics = lyrics;
                                            cx.notify();
                                        }
                                    });
                                })
                                .detach();
                            }
                        }
                        Err(error) => {
                            a.error = Some(error.clone());
                            app.error_banner = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn audio_toggle_play_pause(&mut self, cx: &mut Context<Self>) {
        if let Some(a) = &mut self.active_audio
            && a.player.is_none()
            && a.error.is_some()
        {
            if a.error == self.error_banner {
                self.error_banner = None;
            }
            if !a.retry_failed_track() {
                return;
            }
            self.load_current_audio_track(cx);
            cx.notify();
        } else if let Some(a) = &mut self.active_audio
            && let Some(p) = &a.player
        {
            let next_pause = a.is_playing;
            p.set_flag("pause", next_pause);
            a.is_playing = !next_pause;
            self.report_audio_transport();
            cx.notify();
        }
    }

    pub(crate) fn report_audio_transport(&self) {
        self.submit_progress(
            self.active_audio
                .as_ref()
                .and_then(|a| Progress::audio(a, if a.is_playing { "playing" } else { "paused" })),
        );
    }

    pub fn audio_next(&mut self, cx: &mut Context<Self>) {
        self.step_audio(1, cx);
    }

    pub fn audio_prev(&mut self, cx: &mut Context<Self>) {
        self.step_audio(-1, cx);
    }

    fn step_audio(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let Some(next) = self
            .active_audio
            .as_ref()
            .and_then(|a| audio_step_index(a.current_index, a.queue.len(), delta))
        else {
            return false;
        };
        let Some(mut audio) = self.finish_audio_track(cx) else {
            return false;
        };
        audio.select_track(next);
        self.active_audio = Some(audio);
        self.load_current_audio_track(cx);
        true
    }

    pub fn stop_audio(&mut self, cx: &mut Context<Self>) {
        self.finish_audio_track(cx);
    }

    fn finish_audio_track(&mut self, cx: &mut Context<Self>) -> Option<ActiveAudioState> {
        self.audio_generation = self.audio_generation.wrapping_add(1);
        let mut a = self.active_audio.take()?;
        self.submit_progress(Progress::audio(&a, "stopped"));
        if let Some(player) = a.player.take() {
            player.stop_immediately();
        }
        cx.notify();
        Some(a)
    }

    // ---- Search, Explore, Playlists, Live TV, Downloads ----

    pub fn run_search(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).text().to_string();
        self.schedule_search(query, false, cx);
    }

    pub fn schedule_search(&mut self, query: String, debounce: bool, cx: &mut Context<Self>) {
        // Dropping the owner cancels its debounce and the JoinSet of HTTP requests.
        // A generation check alone only hid old results while old searches kept running.
        self.search_task = None;
        self.search_generation = self.search_generation.wrapping_add(1);
        let generation = self.search_generation;
        let query = query.trim().to_string();
        self.search_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        self.secondary.search_query = query.clone();
        self.secondary.search_results = None;
        self.secondary.clear_catalog_search();
        self.secondary.search_error = None;
        self.secondary.search_loading = !query.is_empty();
        cx.notify();
        if query.is_empty() {
            return;
        }
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let servers: Vec<_> = self
            .servers
            .iter()
            .map(|s| (s.id.clone(), s.name.clone()))
            .collect();
        self.search_task = Some(cx.spawn(async move |weak, cx| {
            if debounce {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
            }
            if !weak
                .read_with(cx, |app, _| app.search_generation == generation)
                .unwrap_or(false)
            {
                return;
            }
            let mut requests = tokio::task::JoinSet::new();
            for (index, (id, name)) in servers.iter().enumerate() {
                let engine = Arc::clone(&engine);
                let query = query.clone();
                let id = id.clone();
                let name = name.clone();
                requests.spawn_on(
                    async move {
                        (
                            name,
                            engine
                                .search_server(id, query)
                                .await
                                .map(|rows| (index, rows)),
                        )
                    },
                    &tk,
                );
            }
            let mut received = 0;
            // Rebuild each display in server order from all provider aliases.
            let mut raw = std::collections::BTreeMap::new();
            let mut failed = Vec::new();
            while let Some(response) = requests.join_next().await {
                let response = match response {
                    Ok((name, result)) => result.map_err(|error| {
                        failed.push(name);
                        error.to_string()
                    }),
                    Err(error) => {
                        failed.push("Unknown server".into());
                        Err(format!("Search task failed: {error}"))
                    }
                };
                received += 1;
                let current = weak
                    .update(cx, |app, cx| {
                        if app.search_generation != generation {
                            return false;
                        }
                        app.secondary.search_loading = received < servers.len();
                        match response {
                            Ok((index, mut result)) => {
                                failed.append(&mut result.failed_servers);
                                raw.insert(index, result);
                                app.secondary.search_results = Some(crate::state::search_display(
                                    raw.iter()
                                        .map(|(&index, rows)| (servers[index].0.as_str(), rows)),
                                ));
                                app.secondary.search_error = None;
                            }
                            Err(error) => {
                                if raw.is_empty() {
                                    app.secondary.search_error = Some(error.to_string());
                                }
                            }
                        }
                        if let Some(results) = &mut app.secondary.search_results {
                            results.failed_servers.clone_from(&failed);
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !current {
                    return;
                }
            }
            if servers.is_empty() {
                let _ = weak.update(cx, |app, cx| {
                    if app.search_generation == generation {
                        app.secondary.search_loading = false;
                        app.secondary.search_results = Some(crate::state::SearchDisplay::default());
                        cx.notify();
                    }
                });
            }
        }));
    }

    pub fn open_person(
        &mut self,
        source: Option<String>,
        person: cinlum_core::PersonCredit,
        cx: &mut Context<Self>,
    ) {
        let key = crate::state::person_detail_key(source.as_deref(), &person);
        self.navigate(Destination::PersonDetail { key: key.clone() }, cx);
        let lookup_id = self.detail_lookup_id.wrapping_add(1);
        if let Some(view) = self.person_views.get_mut(&key) {
            if !view.begin_lookup(lookup_id) {
                return;
            }
        } else {
            self.person_views.insert(
                key.clone(),
                crate::state::PersonViewState {
                    detail: cinlum_core::PersonDetail {
                        person: person.clone(),
                        biography: None,
                        birthday: None,
                        birthplace: None,
                        movies: vec![],
                        shows: vec![],
                        known_for: vec![],
                        library_incomplete: false,
                    },
                    source_server: source.clone(),
                    lookup_id,
                    loading: true,
                    error: None,
                },
            );
        }
        self.detail_lookup_id = lookup_id;
        cx.notify();
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let profile = self.active_profile.as_ref().map(|p| p.id.clone());
        cx.spawn(async move |weak, cx| {
            let response = tk
                .spawn(async move { engine.get_person_detail(source, person).await })
                .await
                .map_err(|e| e.to_string())
                .and_then(|result| result.map_err(|e| e.to_string()));
            let _ = weak.update(cx, |app, cx| {
                if app.active_profile.as_ref().map(|p| p.id.clone()) != profile {
                    return;
                }
                if let Some(view) = app.person_views.get_mut(&key) {
                    view.finish_lookup(lookup_id, response);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_catalog(&mut self, mut item: cinlum_core::CatalogItem, cx: &mut Context<Self>) {
        let key = format!("{:?}:{:?}:{}", item.source, item.media_type, item.id);
        if item.source == cinlum_core::CatalogSource::PlexDiscover {
            if let Some(saved) = self.secondary.watchlist_membership(&item) {
                item.in_watchlist = saved;
            } else {
                self.load_explore(cx);
            }
        }
        if let Some(view) = self
            .catalog_views
            .get_mut(&key)
            .filter(|v| !v.watchlist_busy)
        {
            view.detail.item.in_watchlist = item.in_watchlist;
        }
        self.navigate(Destination::CatalogDetail { key: key.clone() }, cx);
        if self.open_local_catalog(&key, cx) {
            return;
        }
        self.catalog_views
            .entry(key.clone())
            .or_insert_with(|| crate::state::CatalogViewState::new(item));
        self.refresh_catalog(key, cx);
    }

    pub fn refresh_catalog(&mut self, key: String, cx: &mut Context<Self>) {
        let Some(view) = self.catalog_views.get_mut(&key).filter(|v| !v.loading) else {
            return;
        };
        self.detail_lookup_id = self.detail_lookup_id.wrapping_add(1);
        let lookup_id = self.detail_lookup_id;
        let revision = self.seerr_requests.begin_read();
        let config = self.seerr_requests.generation;
        let generation = self.profile_generation;
        let item = view.begin_lookup(lookup_id);
        cx.notify();
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let profile = self.active_profile.as_ref().map(|p| p.id.clone());
        cx.spawn(async move |weak, cx| {
            let response = tk
                .spawn(async move { engine.get_catalog_detail_with_lookup(item).await })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.profile_generation != generation
                    || app.active_profile.as_ref().map(|p| p.id.clone()) != profile
                {
                    return;
                }
                if let Some(view) = app.catalog_views.get_mut(&key) {
                    if view.lookup_id != Some(lookup_id) || config != app.seerr_requests.generation
                    {
                        return;
                    }
                    view.loading = false;
                    match response {
                        Ok(Ok((mut detail, complete))) => {
                            let tmdb = detail
                                .item
                                .external_ids
                                .tmdb
                                .as_ref()
                                .and_then(|id| id.parse().ok());
                            if let (Some(profile), Some(id)) = (&profile, tmdb) {
                                app.seerr_requests.reconcile(
                                    profile,
                                    detail.item.media_type,
                                    id,
                                    revision,
                                    app.seerr_requests.configured()
                                        && detail.metadata_error.is_none(),
                                    &mut detail.item.seerr_status,
                                );
                            }
                            view.accept_lookup(detail, complete, &app.seerr_requests);
                        }
                        Ok(Err(e)) => view.error = Some(e.to_string()),
                        Err(e) => view.error = Some(e.to_string()),
                    }
                }
                if app.selection == (Destination::CatalogDetail { key: key.clone() }) {
                    app.open_local_catalog(&key, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_local_catalog(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let item = self
            .catalog_views
            .get(key)
            .and_then(|view| {
                view.detail.local_items.iter().max_by_key(|item| {
                    std::iter::once(item.badges.resolution.as_deref())
                        .chain(
                            item.alternate_copies
                                .iter()
                                .map(|c| c.resolution.as_deref()),
                        )
                        .map(cinlum_core::services::versions::resolution_rank)
                        .max()
                        .unwrap_or(0)
                })
            })
            .cloned();
        let Some(item) = item else {
            return false;
        };
        self.open_detail_with_history(
            item.server_id,
            item.id,
            crate::state::HistoryMode::Preserve,
            Some(key.to_string()),
            cx,
        );
        true
    }

    fn sync_explore_member(&mut self) -> bool {
        let member = self
            .active_profile
            .as_ref()
            .and_then(|profile| self.engine.explore_member(&profile.id).ok().flatten());
        if !self.secondary.set_explore_member(member) {
            return false;
        }
        for view in self
            .catalog_views
            .values_mut()
            .filter(|v| v.detail.item.source == cinlum_core::CatalogSource::PlexDiscover)
        {
            view.detail.item.in_watchlist = false;
        }
        true
    }

    fn resolve_loaded_watchlist(&mut self, member: &str) {
        if let Some(mut menu) = self.media_menu.take() {
            menu.resolve_member(self, member);
            self.media_menu = Some(menu);
        }
        if self.detail_view.catalog_key.is_none()
            && self
                .detail_view
                .watchlist_association
                .as_ref()
                .is_some_and(|a| a.member() == member)
            && let Some(item) = self
                .detail_view
                .detail
                .as_ref()
                .map(|detail| detail.item.clone())
        {
            self.resolve_detail_watchlist(&item);
        }
    }

    pub(crate) fn load_watchlist(
        &mut self,
        association: Option<WatchlistAssociation>,
        cx: &mut Context<Self>,
    ) {
        self.sync_explore_member();
        let Some(association) =
            association.filter(|a| self.secondary.secondary_member(Some(a.member())).is_some())
        else {
            if !self.secondary.explore_loaded {
                self.load_explore(cx);
            }
            return;
        };
        let key = association.member().to_owned();
        if !self.secondary.begin_other_watchlist(&key) {
            return;
        }
        let engine = self.engine.clone();
        let tk = self.tokio.clone();
        let generation = self.profile_generation;
        let member_generation = self.secondary.member_generation;
        cx.spawn(async move |weak, cx| {
            let result = tk
                .spawn(async move { engine.watchlist_for_association(&association).await })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.profile_generation != generation
                    || app.secondary.member_generation != member_generation
                {
                    return;
                }
                app.secondary
                    .finish_other_watchlist(&key, result.ok().and_then(Result::ok));
                app.resolve_loaded_watchlist(&key);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_catalog_watchlist(
        &mut self,
        mut item: cinlum_core::CatalogItem,
        profile: String,
        saved: bool,
        association: Option<WatchlistAssociation>,
        cx: &mut Context<Self>,
    ) {
        if self.active_profile.as_ref().map(|p| &p.id) != Some(&profile) || self.profile_loading {
            return;
        }
        if self.sync_explore_member() {
            self.load_watchlist(association, cx);
            cx.notify();
            return;
        }
        let key = views::media_menu::catalog_key(&item);
        let Some(member) = association
            .as_ref()
            .map(WatchlistAssociation::member)
            .or(self.secondary.explore_member.as_deref())
            .map(str::to_owned)
        else {
            return;
        };
        let Some(view) = self.catalog_views.get_mut(&key) else {
            return;
        };
        if view.watchlist_busy
            || self
                .secondary
                .watchlist_membership_for(&item, Some(&member))
                != Some(saved)
        {
            return;
        }
        view.watchlist_busy = true;
        let add = !saved;
        let target = item.clone();
        cx.notify();
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let generation = self.profile_generation;
        let submitted = profile.clone();
        let submitted_member = member.clone();
        cx.spawn(async move |weak, cx| {
            let response = tk
                .spawn(async move {
                    engine
                        .toggle_resolved_watchlist(
                            submitted,
                            &target,
                            add,
                            association.as_ref(),
                            &submitted_member,
                        )
                        .await
                })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.profile_generation != generation
                    || app.active_profile.as_ref().map(|p| &p.id) != Some(&profile)
                {
                    return;
                }
                if let Some(view) = app.catalog_views.get_mut(&key) {
                    view.watchlist_busy = false;
                }
                match response {
                    Ok(Ok(())) => {
                        item.in_watchlist = add;
                        app.toast = Some(
                            if add {
                                WATCHLIST_ADDED
                            } else {
                                WATCHLIST_REMOVED
                            }
                            .into(),
                        );
                        app.watchlist_toast_deadline =
                            Some(Instant::now() + Duration::from_secs(3));
                        if app.secondary.explore_member.as_deref() != Some(&member) {
                            app.secondary.update_other_watchlist(&member, &item);
                        } else {
                            for view in app.catalog_views.values_mut().filter(|v| {
                                v.detail.item.id == item.id && v.detail.item.source == item.source
                            }) {
                                view.detail.item.in_watchlist = add;
                            }
                            app.secondary.update_watchlist(item);
                        }
                    }
                    Ok(Err(e)) => app.error_banner = Some(e.to_string()),
                    Err(e) => app.error_banner = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn load_playlists(&mut self, cx: &mut Context<Self>) {
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let profile_generation = self.profile_generation;
        let refresh = self.secondary.playlist_refresh.start(1);
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let res = tk.spawn(async move { engine.playlists_with_failures().await }).await;
            let _ = weak.update(cx, |app, cx| {
                if app.profile_generation != profile_generation
                    || !app.secondary.playlist_refresh.finish(refresh)
                {
                    return;
                }
                match res {
                    Ok(Ok((mut items, failed))) => {
                        if !failed.is_empty() {
                            items.extend(app.secondary.playlists.drain(..).filter(|row| failed.contains(&row.server_id)));
                            app.secondary.playlist_refresh.error = Some("Some servers did not respond. Their previous playlists are retained.".into());
                        }
                        app.secondary.playlists = items;
                    }
                    Ok(Err(e)) => app.secondary.playlist_refresh.error = Some(e.to_string()),
                    Err(e) => app.secondary.playlist_refresh.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_visible_explore(&mut self, cx: &mut Context<Self>) {
        if !self.secondary.explore_loaded
            && matches!(
                self.selection,
                Destination::Explore | Destination::Search | Destination::Discover
            )
        {
            self.load_explore(cx);
        }
    }

    pub fn load_explore(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.active_profile.as_ref().map(|p| p.id.clone()) else {
            return;
        };
        self.sync_explore_member();
        if self.secondary.explore_loading {
            return;
        }
        self.secondary.explore_loading = true;
        self.secondary.explore_error = None;
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let generation = self.profile_generation;
        let started = (
            self.secondary.member_generation,
            self.seerr_requests.generation,
        );
        cx.spawn(async move |weak, cx| {
            let submitted = profile.clone();
            let response = tk
                .spawn(async move { engine.explore_with_member(&submitted).await })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.profile_generation != generation
                    || app.active_profile.as_ref().map(|p| &p.id) != Some(&profile)
                    || app.secondary.member_generation != started.0
                {
                    return;
                }
                if app.sync_explore_member() {
                    app.load_explore(cx);
                    cx.notify();
                    return;
                }
                let result = response
                    .map_err(|e| e.to_string())
                    .and_then(|result| result.map_err(|e| e.to_string()))
                    .and_then(|(member, feed)| {
                        if member == app.secondary.explore_member {
                            Ok(feed)
                        } else {
                            Err("Plex member changed. Try again.".into())
                        }
                    });
                if let Some(ids) =
                    app.secondary
                        .finish_explore(started, app.seerr_requests.generation, result)
                {
                    for view in app.catalog_views.values_mut().filter(|v| {
                        v.detail.item.source == cinlum_core::CatalogSource::PlexDiscover
                            && !v.watchlist_busy
                    }) {
                        view.detail.item.in_watchlist = ids.contains(&view.detail.item.id);
                    }
                }
                if let Some(member) = app.secondary.explore_member.clone() {
                    app.resolve_loaded_watchlist(&member);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn search_explore_catalog(&mut self, cx: &mut Context<Self>) {
        let query = self.secondary.search_query.clone();
        if query.is_empty() || self.secondary.catalog_search_loading {
            return;
        }
        let generation = self.search_generation;
        let config = self.seerr_requests.generation;
        self.secondary.catalog_search_loading = true;
        self.secondary.catalog_search_error = None;
        cx.notify();
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        cx.spawn(async move |weak, cx| {
            let response = tk
                .spawn(async move { engine.search_catalog(query).await })
                .await;
            let _ = weak.update(cx, |app, cx| {
                let current = (app.search_generation, app.seerr_requests.generation);
                let result = response
                    .map_err(|e| e.to_string())
                    .and_then(|result| result.map_err(|e| e.to_string()));
                if app
                    .secondary
                    .finish_catalog_search((generation, config), current, result)
                {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn requestable_id(&self, key: &str, lookup_id: u64) -> Option<i64> {
        if self.profile_loading || !self.seerr_requests.matches_settings(&self.settings) {
            return None;
        }
        self.catalog_views.get(key)?.requestable_id(
            lookup_id,
            &self.seerr_requests,
            &self.active_profile.as_ref()?.id,
        )
    }

    pub fn requesting_seerr(&self, kind: MediaType, id: i64) -> bool {
        self.secondary.catalog_request_busy || self.seerr_requests.submitting(kind, id)
    }

    pub fn request_seerr(&mut self, key: &str, lookup_id: u64, cx: &mut Context<Self>) {
        let Some(profile) = self.active_profile.as_ref().map(|p| p.id.clone()) else {
            return;
        };
        let Some(id) = self.requestable_id(key, lookup_id) else {
            return;
        };
        if self.secondary.catalog_request_busy {
            return;
        }
        let submitted = profile.clone();
        let detail = &self.catalog_views[key].detail;
        let title = detail.item.title.clone();
        let payload = SeerrRequestPayload {
            tmdb_id: id,
            media_type: detail.item.media_type,
            is_4k: false,
            seasons: detail.seasons.clone(),
            server_id: None,
            profile_id: None,
            root_folder: None,
        };
        let expected = self.settings.clone();
        let config = self.seerr_requests.generation;
        let Some(target) = self
            .seerr_requests
            .reserve(&profile, payload.media_type, id)
        else {
            return;
        };
        self.secondary.catalog_request_busy = true;
        cx.notify();
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let profile_generation = self.profile_generation;
        cx.spawn(async move |weak, cx| {
            let res = tk
                .spawn(async move {
                    engine
                        .request_on_seerr_if_current(submitted, payload, &expected)
                        .await
                })
                .await;
            let _ = weak.update(cx, |app, cx| {
                app.seerr_requests.finish(target, matches!(res, Ok(Ok(()))));
                cx.notify();
                if app.active_profile.as_ref().is_none_or(|p| p.id != profile) {
                    return;
                }
                if app.profile_generation != profile_generation
                    || app.seerr_requests.generation != config
                {
                    return;
                }
                app.secondary.catalog_request_busy = false;
                match res {
                    Ok(Ok(_)) => app.toast = Some(format!("Requested \"{title}\" on Seerr")),
                    Ok(Err(e)) => app.error_banner = Some(e.to_string()),
                    Err(e) => app.error_banner = Some(e.to_string()),
                }
            });
        })
        .detach();
    }

    pub fn channel_unavailable(
        &self,
        channel: &cinlum_core::LiveTvChannel,
    ) -> Option<&'static str> {
        let plex = self
            .servers
            .iter()
            .any(|s| s.id == channel.server_id && s.server_type == ServerType::Plex);
        crate::state::channel_unavailable(plex, channel)
    }

    pub fn play_channel(
        &mut self,
        channel: cinlum_core::LiveTvChannel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .servers
            .iter()
            .any(|s| s.id == channel.server_id && s.server_type == ServerType::Plex)
        {
            self.play_by_id(channel.server_id, channel.id, channel.name, window, cx);
            return;
        }
        if let Some(reason) = self.channel_unavailable(&channel) {
            self.error_banner = Some(reason.into());
            cx.notify();
            return;
        }
        if !RoomMedia::permits_launch(None, self.engine.wt_state().as_ref()) {
            self.error_banner = Some("The host controls room playback.".into());
            cx.notify();
            return;
        }
        self.cancel_opening_video();
        if let Some(v) = &self.active_video
            && v.transitioning
        {
            self.resume_after_failed_transition();
        }
        self.advance_playback();
        let generation = self.playback_generation;
        let engine = self.engine.clone();
        let tk = self.tokio.clone();
        cx.spawn_in(window, async move |weak, cx| {
            let result = tk
                .spawn(async move { engine.tune_plex_channel(channel).await })
                .await;
            let _ = weak.update_in(cx, |app, window, cx| {
                if app.playback_generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(prepared)) => {
                        if let Some(detail) = prepared.detail {
                            app.play_video(
                                detail.item,
                                None,
                                Some(prepared.session),
                                VideoLaunch::Direct,
                                window,
                                cx,
                            );
                        } else {
                            app.error_banner =
                                Some("Plex did not return a playable channel.".into());
                        }
                    }
                    Ok(Err(e)) => app.error_banner = Some(format!("Could not tune channel: {e}")),
                    Err(e) => app.error_banner = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn load_live_tv(&mut self, cx: &mut Context<Self>) {
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let profile_generation = self.profile_generation;
        let refresh = self.secondary.live_refresh.start(1);
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let res = tk
                .spawn(async move {
                    let ch = engine.get_live_tv_lineup().await;
                    let dvr = engine.get_dvr_schedule().await;
                    (ch, dvr)
                })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.profile_generation != profile_generation
                    || !app.secondary.live_refresh.finish(refresh)
                {
                    return;
                }
                match res {
                    Ok((channels, recordings)) => {
                        match channels {
                            Ok(mut lineup) => {
                                if !lineup.failed_server_ids.is_empty() {
                                    lineup.retain_failed_channels(app.secondary.live_channels.drain(..));
                                    app.secondary.live_refresh.error = Some("Some servers or tuners did not respond. Their previous channels are retained.".into());
                                }
                                app.secondary.live_channels = lineup.channels;
                            }
                            Err(e) => app.secondary.live_refresh.error = Some(e.to_string()),
                        }
                        app.secondary.refresh_dvr(recordings.ok());
                    }
                    Err(e) => {
                        app.secondary.live_refresh.error = Some(e.to_string());
                        app.secondary.refresh_dvr(None);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn load_downloads(&mut self, cx: &mut Context<Self>) {
        self.secondary
            .refresh_downloads(self.engine.list_downloads());
        self.secondary.sync_rules = self.engine.list_sync_rules().unwrap_or_default();
        cx.notify();
    }

    pub fn enqueue_download_version(
        &mut self,
        item: MediaItem,
        version_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = self.active_profile.as_ref().map(|p| p.id.clone()) else {
            return;
        };
        let title = item.title.clone();
        let Some(children) = self.detail_view.download_children(&item) else {
            self.resolve_album_copy(cx);
            return;
        };
        let targets = crate::playback::download_targets(item, version_id, children);
        if targets.is_empty() {
            self.error_banner = Some("This album has no downloadable tracks.".into());
            cx.notify();
            return;
        }
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let generation = self.profile_generation;
        cx.spawn(async move |weak, cx| {
            let total = targets.len();
            let mut failed = 0;
            let mut first_error = None;
            for (item, version) in targets {
                let engine = engine.clone();
                let profile = profile.clone();
                let result = tk
                    .spawn(async move {
                        engine
                            .enqueue_download_for_profile(profile, item, version)
                            .await
                    })
                    .await;
                if !weak
                    .read_with(cx, |app, _| app.profile_generation == generation)
                    .unwrap_or(false)
                {
                    return;
                }
                let error = match result {
                    Ok(Ok(_)) => continue,
                    Ok(Err(error)) => error.to_string(),
                    Err(error) => error.to_string(),
                };
                failed += 1;
                first_error.get_or_insert(error);
            }
            let _ = weak.update(cx, |app, cx| {
                if app.profile_generation != generation {
                    return;
                }
                if let Some(error) = first_error {
                    app.error_banner = Some(if total == 1 {
                        error
                    } else {
                        format!("Could not queue {failed} of {total} tracks from {title}. {error}")
                    });
                } else {
                    app.toast = Some(format!("Queued download: {title}"));
                }
                app.load_downloads(cx);
            });
        })
        .detach();
    }

    pub fn play_download(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let result = self.engine.list_downloads().ok().and_then(|rows| {
            let profile = self.active_profile.as_ref()?;
            let row = rows
                .into_iter()
                .find(|row| row.id == id && row.profile_id == profile.id)?;
            let server = self
                .servers
                .iter()
                .find(|server| server.id == row.server_id);
            Progress::download_session(
                &self.engine,
                row,
                server,
                self.active_audio
                    .as_ref()
                    .and_then(|a| Progress::audio(a, "stopped")),
                self.active_video
                    .as_ref()
                    .and_then(|v| Progress::video(v, "stopped")),
            )
        });
        let Some((item, session)) = result else {
            self.error_banner = Some("This downloaded file is no longer available.".into());
            cx.notify();
            return;
        };
        if item.media_type == MediaType::Track {
            self.start_audio_queue(vec![item], 0, Some(session), window, cx);
        } else {
            self.play_video(item, None, Some(session), VideoLaunch::Direct, window, cx);
        }
    }

    pub fn delete_download(&mut self, id: String, cx: &mut Context<Self>) {
        if let Err(error) = self.engine.delete_download(id.clone()) {
            self.secondary
                .download_removal_errors
                .insert(id, format!("Could not remove download: {error}"));
            cx.notify();
            return;
        }
        self.secondary.download_removal_errors.remove(&id);
        self.secondary.downloads.retain(|row| row.id != id);
        self.load_downloads(cx);
    }

    // ---- Watch Together ----

    pub fn leave_room(&mut self, end: bool, cx: &mut Context<Self>) {
        self.secondary.room_request = None;
        self.room_generation = self.room_generation.wrapping_add(1);
        self.observed_media = None;
        if end {
            self.engine.wt_end_room();
        } else {
            self.engine.wt_leave_room();
        }
        self.sync_wt_state(cx);
    }

    pub fn sync_wt_state(&mut self, cx: &mut Context<Self>) {
        self.secondary
            .sync_room(&mut self.video_queue, self.engine.wt_state());
        self.secondary
            .refresh_rooms(self.engine.wt_list_recent_rooms());
        cx.notify();
    }

    fn poll_watch_together(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let events = self.engine.wt_drain_events();
        let current = self.engine.wt_state();
        let view_changed =
            crate::state::room_view_changed(self.secondary.wt_state.as_ref(), current.as_ref());
        self.secondary.sync_room(&mut self.video_queue, current);
        for event in &events {
            match event.kind.as_str() {
                "warning" | "error" | "closed" => {
                    self.error_banner = Some(
                        event
                            .message
                            .clone()
                            .unwrap_or_else(|| "Watch Together disconnected.".into()),
                    );
                }
                _ => {}
            }
        }
        // Reconcile the current epoch even when its notification was coalesced or dropped.
        let room = self
            .secondary
            .wt_state
            .as_ref()
            .filter(|r| RoomMedia::available(r));
        let media = room.map(RoomMedia::from_room);
        if media != self.observed_media {
            self.observed_media = media.clone();
            if let (Some(room), Some(media)) = (room, media) {
                if let Some(video) = &mut self.active_video
                    && !video.transitioning
                    && video.error.is_none()
                    && video.player.as_ref().is_some_and(|p| !p.is_loading())
                    && media.matches_session(&video.item, &video.session)
                {
                    media.report(&self.engine, "ready", Some("matched"));
                    video.room_media = Some(media);
                } else if !room.is_host {
                    self.open_wt_room_media(room.clone(), window, cx);
                }
            }
        }
        // Follow the current timeline, including actionless barrier releases and
        // elapsed time during a late join. Action messages alone leave a client
        // permanently behind when opening the player takes a few seconds.
        if let (Some(room), Some(video)) = (&self.secondary.wt_state, &mut self.active_video)
            && RoomMedia::available(room)
            && !video.transitioning
            && video.error.is_none()
            && video
                .room_media
                .as_ref()
                .is_some_and(|media| media.is_current(Some(room)))
            && let Some(player) = &video.player
            && !player.is_loading()
        {
            let target = room.position_ms.saturating_add(room.local_offset_ms).max(0);
            let drift = target.abs_diff(video.current_time_ms);
            if drift > 1500 || (!room.is_playing && drift > 200) {
                player.command(&[
                    "seek",
                    &format!("{:.3}", target as f64 / 1000.0),
                    "absolute+exact",
                ]);
            }
            if video.speed != room.playback_rate {
                video.speed = room.playback_rate;
                player.set_double("speed", room.playback_rate);
            }
            if video.is_playing != room.is_playing {
                video.is_playing = room.is_playing;
                player.set_flag("pause", !room.is_playing);
                let report =
                    Progress::video(video, if room.is_playing { "playing" } else { "paused" });
                self.submit_progress(report);
            }
        }
        if view_changed || !events.is_empty() {
            cx.notify();
        }
    }

    pub fn wt_create_room(&mut self, cx: &mut Context<Self>) {
        if self.secondary.creating_room() {
            return;
        }
        let name = self
            .wt_display_name_input
            .read(cx)
            .text()
            .trim()
            .to_string();
        let display = if name.is_empty() { "Host".into() } else { name };
        let allow_all = self.wt_allow_everyone;
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let reservation = match engine.wt_prepare_room(None, None) {
            Ok(id) => id,
            Err(error) => {
                self.error_banner = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        self.secondary.room_request = Some(crate::state::RoomRequest::Creating);
        cx.notify();
        self.room_generation = self.room_generation.wrapping_add(1);
        let request = self.room_generation;
        let profile_generation = self.profile_generation;
        cx.spawn(async move |weak, cx| {
            let res = tk
                .spawn(async move {
                    engine
                        .wt_connect_room(reservation, display, allow_all, false)
                        .await
                })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.profile_generation != profile_generation || app.room_generation != request {
                    return;
                }
                app.secondary.room_request = None;
                cx.notify();
                if !app.engine.wt_request_latest(reservation)
                    || (matches!(&res, Ok(Ok(_))) && !app.engine.wt_request_current(reservation))
                {
                    return;
                }
                match res {
                    Ok(Ok(room)) => {
                        app.secondary.wt_state = Some(room);
                        app.secondary
                            .refresh_rooms(app.engine.wt_list_recent_rooms());
                    }
                    Ok(Err(e)) => app.error_banner = Some(e.to_string()),
                    Err(e) => app.error_banner = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn wt_join_room(
        &mut self,
        code_override: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.join_on_relay(code_override, None, window, cx);
    }

    pub fn join_on_relay(
        &mut self,
        code_override: Option<String>,
        relay: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let code = code_override
            .unwrap_or_else(|| self.wt_room_code_input.read(cx).text().trim().to_string());
        let saved_relay = relay.is_none();
        let (join, reservation) =
            match prepare_join(&self.engine, code, relay, self.secondary.pending_join()) {
                Ok(Some(request)) => request,
                Ok(None) => return,
                Err(error) => {
                    self.error_banner = Some(error.to_string());
                    cx.notify();
                    return;
                }
            };
        let name = self
            .wt_display_name_input
            .read(cx)
            .text()
            .trim()
            .to_string();
        let display = if name.is_empty() {
            "Guest".into()
        } else {
            name
        };
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        self.secondary.room_request = Some(crate::state::RoomRequest::Joining {
            destination: join,
            saved_relay,
        });
        cx.notify();
        self.room_generation = self.room_generation.wrapping_add(1);
        let request = self.room_generation;
        let profile_generation = self.profile_generation;
        cx.spawn_in(window, async move |weak, cx| {
            let res = tk
                .spawn(async move {
                    engine
                        .wt_connect_room(reservation, display, false, false)
                        .await
                })
                .await;
            let _ = weak.update_in(cx, |app, window, cx| {
                if app.profile_generation != profile_generation || app.room_generation != request {
                    return;
                }
                app.secondary.room_request = None;
                cx.notify();
                if !app.engine.wt_request_latest(reservation)
                    || (matches!(&res, Ok(Ok(_))) && !app.engine.wt_request_current(reservation))
                {
                    return;
                }
                match res {
                    Ok(Ok(room)) => {
                        app.secondary.wt_state = Some(room);
                        app.secondary
                            .refresh_rooms(app.engine.wt_list_recent_rooms());
                        app.poll_watch_together(window, cx);
                    }
                    Ok(Err(e)) => app.error_banner = Some(e.to_string()),
                    Err(e) => app.error_banner = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_wt_room_media(
        &mut self,
        room: WatchTogetherRoomState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let media = RoomMedia::from_room(&room);
        if !media.is_current(self.engine.wt_state().as_ref()) {
            return;
        }
        let direct = room
            .cinlum_server_id
            .clone()
            .zip(room.cinlum_item_id.clone());
        let server = direct
            .as_ref()
            .and_then(|(sid, _)| self.servers.iter().find(|s| s.id == *sid).cloned());
        let engine = self.engine.clone();
        let tk = self.tokio.clone();
        let generation = self.playback_generation;
        let profile = self.profile_generation;
        cx.spawn_in(window, async move |weak, cx| {
            let result = tk
                .spawn(async move {
                    if let Some((sid, iid)) = direct.clone() {
                        let version = room.cinlum_version_id.clone();
                        if let Some(row) = engine
                            .completed_download(sid.clone(), iid.clone(), version.clone())
                            .ok()
                            .flatten()
                            && let Some((item, mut session)) =
                                crate::playback::download_session(row, server.as_ref(), |_, _| 0)
                        {
                            // A legacy row can have the edition encoded only in its scoped ID.
                            if let Some(id) = &version {
                                session.version_id.clone_from(id);
                            }
                            return Ok::<_, cinlum_core::CinlumError>(Some((
                                item,
                                version,
                                Some(session),
                            )));
                        }
                        if server.is_some()
                            && let Ok(detail) = engine.get_media_playback_detail(sid, iid).await
                            && version.as_ref().is_none_or(|id| {
                                RoomMedia::version_available(&detail.item, &detail.versions, id)
                            })
                        {
                            return Ok(Some((detail.item, version, None)));
                        }
                        // A known server can be unreachable, or no longer carry this copy.
                        // Continue with the same identity checks as an unknown source.
                    }
                    let Some(title) = room
                        .current_title
                        .clone()
                        .filter(|t| !t.trim().is_empty())
                        .or_else(|| {
                            let ids = room.current_external_ids.as_ref()?;
                            ids.imdb
                                .clone()
                                .or_else(|| ids.tmdb.clone())
                                .or_else(|| ids.tvdb.clone())
                        })
                    else {
                        return Ok(None);
                    };
                    let results = match direct {
                        Some((sid, iid)) => engine.search_room_copies(title, sid, iid).await?,
                        None => engine.search_all_servers(title).await?,
                    };
                    Ok(crate::state::matching_room_item(&room, &results)
                        .map(|item| (item, None, None)))
                })
                .await;
            let _ = weak.update_in(cx, |app, window, cx| {
                if generation != app.playback_generation
                    || profile != app.profile_generation
                    || !media.is_current(app.engine.wt_state().as_ref())
                {
                    return;
                }
                match result {
                    Ok(Ok(Some((item, version, session)))) => app.play_video(
                        item,
                        version,
                        session,
                        VideoLaunch::Follow(media),
                        window,
                        cx,
                    ),
                    Ok(Ok(None)) => {
                        media.report(&app.engine, "idle", Some("unmatched"));
                        app.error_banner = Some(
                            "Room media could not be matched uniquely in your libraries.".into(),
                        );
                    }
                    Ok(Err(error)) => {
                        media.report(&app.engine, "idle", Some("unmatched"));
                        app.error_banner = Some(error.to_string());
                    }
                    Err(error) => {
                        media.report(&app.engine, "idle", Some("unmatched"));
                        app.error_banner = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---- Plex Server Admin ----

    pub fn can_manage_server(&self, id: &str) -> bool {
        self.servers
            .iter()
            .any(|s| s.id == id && s.server_type == ServerType::Plex && s.is_owned)
    }

    pub fn load_admin_dashboard(&mut self, silent: bool, cx: &mut Context<Self>) {
        let Destination::ServerControls { server_id } = &self.selection else {
            return;
        };
        if !self.can_manage_server(server_id)
            || (silent && (self.secondary.admin_refresh.loading() || self.dialog_request.loading()))
        {
            return;
        }
        self.last_admin_poll = Instant::now();
        let live_libraries = self
            .secondary
            .admin_snapshot
            .as_ref()
            .filter(|snap| {
                silent && snap.server_id == *server_id && self.secondary.admin_error.is_none()
            })
            .map(|snap| snap.libraries.clone());
        let target = self.selection.clone();
        let srv_id = server_id.clone();

        let request = self.secondary.admin_refresh.start(1);
        let generation = self.profile_generation;
        if !silent {
            self.secondary.admin_error = None;
            cx.notify();
        }

        let profile_id = self.active_profile.as_ref().map(|p| p.id.clone());
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        cx.spawn(async move |weak, cx| {
            enum Update {
                Full(cinlum_core::AdminDashboardSnapshot),
                Live(Vec<cinlum_core::AdminActiveSession>),
            }
            let live = live_libraries.is_some();
            let res = tk
                .spawn(async move {
                    if let Some(libraries) = live_libraries {
                        engine
                            .admin_active_sessions(&srv_id, &libraries)
                            .await
                            .map(Update::Live)
                    } else {
                        engine.admin_get_dashboard(srv_id).await.map(Update::Full)
                    }
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = weak.update(cx, |app, cx| {
                if app.profile_generation != generation
                    || !app.secondary.admin_refresh.finish(request)
                    || app.selection != target
                    || app.active_profile.as_ref().map(|p| p.id.clone()) != profile_id
                {
                    return;
                }

                match res {
                    Ok(Update::Full(snap)) => {
                        app.secondary.admin_snapshot = Some(snap);
                        app.secondary.admin_error = None;
                    }
                    Ok(Update::Live(sessions)) => {
                        if let Some(snap) = &mut app.secondary.admin_snapshot {
                            snap.active_sessions = sessions;
                        }
                    }
                    Err(_) if live => {
                        app.secondary.admin_refresh.error = Some(
                            "Now Playing could not refresh. Showing the last known sessions."
                                .into(),
                        );
                    }
                    Err(e) => app.secondary.dashboard_refresh_failed(false, e),
                }
                app.secondary.sync_profile_sections(app.modal.as_mut());
                cx.notify();
            });
        })
        .detach();
    }

    pub fn admin_terminate_session(
        &mut self,
        server_id: String,
        session_id: String,
        user_name: String,
        cx: &mut Context<Self>,
    ) {
        let reason = self
            .admin_terminate_reason_input
            .read(cx)
            .text()
            .to_string();
        self.modal = None;
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let target = self.selection.clone();
        let profile = self.active_profile.as_ref().map(|p| p.id.clone());
        cx.spawn(async move |weak, cx| {
            let res = tk
                .spawn(async move {
                    engine
                        .admin_terminate_session(server_id, session_id, reason)
                        .await
                })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.selection != target
                    || app.active_profile.as_ref().map(|p| p.id.clone()) != profile
                {
                    return;
                }
                match res {
                    Ok(Ok(())) => {
                        app.secondary.admin_status =
                            Some(format!("Stopped stream for {user_name}."));
                        app.load_admin_dashboard(false, cx);
                    }
                    Ok(Err(e)) => app.secondary.admin_error = Some(e.to_string()),
                    Err(e) => app.secondary.admin_error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn admin_update_user_access(
        &mut self,
        server_id: String,
        user_id: String,
        update: AdminUserAccessUpdate,
        user_name: String,
        cx: &mut Context<Self>,
    ) {
        let Some(ActiveModal::EditUserAccess {
            server_id: original_server,
            user,
            ..
        }) = &self.modal
        else {
            return;
        };
        if self.dialog_request.loading() {
            return;
        }
        if original_server != &server_id
            || user.user_id != user_id
            || user.shared_server_id.as_deref().unwrap_or_default() != update.shared_server_id
            || !self.secondary.share_unchanged(&server_id, user)
        {
            self.profile_error = Some(
                "Library access changed or could not be loaded. Refresh and reopen this profile."
                    .into(),
            );
            cx.notify();
            return;
        }
        if update.library_section_ids.is_empty() {
            self.profile_error = Some("Select at least one library to share.".into());
            cx.notify();
            return;
        }
        let original = user.clone();
        let request = self.dialog_request.start(1);
        cx.notify();
        self.profile_error = None;
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let target = self.selection.clone();
        let profile = self.active_profile.as_ref().map(|p| p.id.clone());
        cx.spawn(async move |weak, cx| {
            let res = tk
                .spawn(async move {
                    // The Plex share API exposes no revision on a dashboard row.
                    // Re-read the full baseline before replacing its permissions.
                    let current = engine.admin_get_dashboard(server_id.clone()).await?;
                    SecondaryData::verify_share(current, &server_id, &original)?;
                    if update.shared_server_id.is_empty() {
                        engine
                            .admin_create_user_share_with_access(server_id, user_id, update)
                            .await
                    } else {
                        engine.admin_update_user_access(server_id, update).await
                    }
                })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if !app.dialog_request.finish(request)
                    || !matches!(app.modal, Some(ActiveModal::EditUserAccess { .. }))
                    || app.selection != target
                    || app.active_profile.as_ref().map(|p| p.id.clone()) != profile
                {
                    return;
                }
                match res {
                    Ok(Ok(())) => {
                        app.modal = None;
                        app.secondary.admin_status =
                            Some(format!("Updated library access for {user_name}."));
                        app.load_admin_dashboard(false, cx);
                    }
                    Ok(Err(e)) => app.profile_error = Some(e.to_string()),
                    Err(e) => app.profile_error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn admin_create_managed_user(
        &mut self,
        server_id: String,
        name: String,
        section_ids: Vec<i64>,
        cx: &mut Context<Self>,
    ) {
        let Some(ActiveModal::CreateManagedUser {
            server_id: id,
            sections: Some(sections),
            selected_sections,
        }) = &self.modal
        else {
            return;
        };
        if self.dialog_request.loading()
            || *id != server_id
            || section_ids.len() != selected_sections.len()
            || !section_ids.iter().all(|id| selected_sections.contains(id))
        {
            return;
        }
        let original = sections.clone();
        if section_ids.is_empty() {
            self.profile_error = Some("Select at least one library to share.".into());
            cx.notify();
            return;
        }
        // A poll started before submission must not overwrite the new catalog.
        self.secondary.admin_refresh.start(0);
        let generation = self.profile_generation;
        let request = self.dialog_request.start(1);
        cx.notify();
        self.profile_error = None;
        let pin = self.admin_pin_input.read(cx).text().to_string();
        let pin = if pin.is_empty() { None } else { Some(pin) };
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let name_c = name.clone();
        let target = self.selection.clone();
        let profile = self.active_profile.as_ref().map(|p| p.id.clone());
        cx.spawn(async move |weak, cx| {
            let reader = engine.clone();
            let server = server_id.clone();
            let fresh = tk.spawn(async move { reader.admin_get_dashboard(server).await }).await;
            let Ok(Some(request)) = weak.update(cx, |app, cx| {
                if !app.dialog_request.finish(request)
                    || app.profile_generation != generation
                    || !matches!(&app.modal, Some(ActiveModal::CreateManagedUser { server_id:id, .. }) if id == &server_id)
                    || app.selection != target
                    || app.active_profile.as_ref().map(|p| p.id.clone()) != profile
                    || !app.can_manage_server(&server_id)
                {
                    return None;
                }
                cx.notify();
                let Ok(Ok(snapshot)) = fresh else {
                    app.profile_error = Some("Could not verify the libraries. Try again before creating this profile.".into());
                    return None;
                };
                if snapshot.server_id != server_id {
                    app.profile_error = Some("Could not verify libraries for this server.".into());
                    return None;
                }
                let validation = validate_profile_libraries(&original, &section_ids, &snapshot);
                app.secondary.admin_snapshot = Some(snapshot);
                app.secondary.sync_profile_sections(app.modal.as_mut());
                if let Err(message) = validation {
                    app.profile_error = Some(message);
                    return None;
                }
                Some(app.dialog_request.start(1))
            }) else { return };
            let res = tk
                .spawn(async move {
                    engine
                        .admin_create_managed_user_with_pin(server_id, name, section_ids, pin)
                        .await
                })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if !app.dialog_request.finish(request)
                    || app.profile_generation != generation
                    || !matches!(app.modal, Some(ActiveModal::CreateManagedUser { .. }))
                    || app.selection != target
                    || app.active_profile.as_ref().map(|p| p.id.clone()) != profile
                {
                    return;
                }
                match res {
                    Ok(Ok(())) => {
                        app.modal = None;
                        app.admin_pin_input.update(cx, |i, cx| i.set_value("", cx));
                        app.secondary.admin_status =
                            Some(format!("Created managed profile \"{name_c}\"."));
                        app.load_admin_dashboard(false, cx);
                    }
                    Ok(Err(error)) if creation_needs_refresh(&error) => {
                        app.modal = None;
                        app.admin_pin_input.update(cx, |i, cx| i.set_value("", cx));
                        app.admin_new_user_input
                            .update(cx, |i, cx| i.set_value("", cx));
                        app.error_banner = Some(match error {
                            cinlum_core::CinlumError::ManagedUserCreationUncertain { .. } =>
                                format!("{error} Check the refreshed list for {name_c} before trying again. If present, finish setup using Set PIN and Manage Libraries."),
                            _ => format!("{error} Finish setup for {name_c} using Set PIN and Manage Libraries."),
                        });
                        app.load_admin_dashboard(false, cx);
                    }
                    Ok(Err(e)) => app.profile_error = Some(e.to_string()),
                    Err(e) => app.profile_error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn admin_save_profile_pin(
        &mut self,
        server_id: String,
        profile_uuid: String,
        remove: bool,
        cx: &mut Context<Self>,
    ) {
        if self.dialog_request.loading()
            || !matches!(self.modal, Some(ActiveModal::ManageProfilePin { .. }))
        {
            return;
        }
        let pin = self.admin_pin_input.read(cx).text().to_string();
        if !remove && (pin.len() != 4 || !pin.bytes().all(|b| b.is_ascii_digit())) {
            self.profile_error = Some("A Plex PIN must contain exactly four digits.".into());
            cx.notify();
            return;
        }
        let current = self.admin_current_pin_input.read(cx).text().to_string();
        let current = if current.is_empty() {
            None
        } else {
            Some(current)
        };
        let new_pin = if remove { None } else { Some(pin) };
        let request = self.dialog_request.start(1);
        cx.notify();
        self.profile_error = None;
        let engine = Arc::clone(&self.engine);
        let runtime = self.tokio.clone();
        let target = self.selection.clone();
        let profile = self.active_profile.as_ref().map(|p| p.id.clone());
        cx.spawn(async move |weak, cx| {
            let result = runtime
                .spawn(async move {
                    engine
                        .admin_set_profile_pin(server_id, profile_uuid, new_pin, current)
                        .await
                })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if !app.dialog_request.finish(request)
                    || !matches!(app.modal, Some(ActiveModal::ManageProfilePin { .. }))
                    || app.selection != target
                    || app.active_profile.as_ref().map(|p| p.id.clone()) != profile
                {
                    return;
                }
                app.admin_pin_input.update(cx, |i, cx| i.set_value("", cx));
                app.admin_current_pin_input
                    .update(cx, |i, cx| i.set_value("", cx));
                match result {
                    Ok(Ok(())) => {
                        app.modal = None;
                        app.secondary.admin_status = Some("Plex PIN updated.".into());
                        app.load_admin_dashboard(false, cx);
                    }
                    Ok(Err(error)) => app.profile_error = Some(error.to_string()),
                    Err(error) => app.profile_error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn admin_delete_managed_user(
        &mut self,
        server_id: String,
        user_id: String,
        name: String,
        cx: &mut Context<Self>,
    ) {
        self.modal = None;
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let target = self.selection.clone();
        let profile = self.active_profile.as_ref().map(|p| p.id.clone());
        cx.spawn(async move |weak, cx| {
            let res = tk
                .spawn(async move { engine.admin_delete_managed_user(server_id, user_id).await })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.selection != target
                    || app.active_profile.as_ref().map(|p| p.id.clone()) != profile
                {
                    return;
                }
                match res {
                    Ok(Ok(())) => {
                        app.secondary.admin_status =
                            Some(format!("Deleted managed profile \"{name}\"."));
                        app.load_admin_dashboard(false, cx);
                    }
                    Ok(Err(e)) => app.secondary.admin_error = Some(e.to_string()),
                    Err(e) => app.secondary.admin_error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn admin_scan_library(
        &mut self,
        server_id: String,
        library_id: String,
        force: bool,
        title: String,
        cx: &mut Context<Self>,
    ) {
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let target = self.selection.clone();
        let profile = self.active_profile.as_ref().map(|p| p.id.clone());
        cx.spawn(async move |weak, cx| {
            let res = tk
                .spawn(async move {
                    engine
                        .admin_scan_library(server_id, library_id, force)
                        .await
                })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.selection != target
                    || app.active_profile.as_ref().map(|p| p.id.clone()) != profile
                {
                    return;
                }
                match res {
                    Ok(Ok(())) => {
                        app.secondary.admin_status = Some(if force {
                            format!("Refreshing metadata for {title}...")
                        } else {
                            format!("Scanning {title}...")
                        });
                    }
                    Ok(Err(e)) => app.secondary.admin_error = Some(e.to_string()),
                    Err(e) => app.secondary.admin_error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn confirm_empty_trash(&mut self, cx: &mut Context<Self>) {
        let Some(ActiveModal::ConfirmEmptyTrash {
            server_id,
            library_id,
            title,
        }) = &self.modal
        else {
            return;
        };
        if !matches!(&self.selection,Destination::ServerControls {server_id:current} if current==server_id)
            || !self.can_manage_server(server_id)
        {
            return;
        }
        let (server_id, library_id, title) = (server_id.clone(), library_id.clone(), title.clone());
        self.close_modal(cx);
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let target = self.selection.clone();
        let profile = self.active_profile.as_ref().map(|p| p.id.clone());
        cx.spawn(async move |weak, cx| {
            let res = tk
                .spawn(async move { engine.admin_empty_trash(server_id, library_id).await })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.selection != target
                    || app.active_profile.as_ref().map(|p| p.id.clone()) != profile
                {
                    return;
                }
                match res {
                    Ok(Ok(())) => {
                        app.secondary.admin_status = Some(format!("Emptied trash for {title}."))
                    }
                    Ok(Err(e)) => app.secondary.admin_error = Some(e.to_string()),
                    Err(e) => app.secondary.admin_error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn admin_run_maintenance(
        &mut self,
        server_id: String,
        action: String,
        cx: &mut Context<Self>,
    ) {
        self.secondary.admin_busy_action = Some(action.clone());
        self.secondary.admin_error = None;
        cx.notify();

        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let act_c = action.clone();
        let target = self.selection.clone();
        let profile = self.active_profile.as_ref().map(|p| p.id.clone());
        cx.spawn(async move |weak, cx| {
            let res = tk
                .spawn(async move { engine.admin_run_maintenance(server_id, action).await })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.selection != target
                    || app.active_profile.as_ref().map(|p| p.id.clone()) != profile
                {
                    return;
                }
                app.secondary.admin_busy_action = None;
                match res {
                    Ok(Ok(())) => {
                        app.secondary.admin_status = Some(if act_c == "optimize" {
                            "Database optimization started in background.".into()
                        } else {
                            "Bundle cleanup started in background.".into()
                        });
                    }
                    Ok(Err(e)) => app.secondary.admin_error = Some(e.to_string()),
                    Err(e) => app.secondary.admin_error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---- Auth, Servers, Profiles & Settings ----

    pub fn source_name(&self, server: &ServerConnection) -> String {
        match self
            .plex_accounts
            .iter()
            .find(|a| a.server_ids.contains(&server.id))
        {
            Some(account) => format!(
                "{} · {} / {}",
                server.name, account.account_name, account.member_name
            ),
            None => server.name.clone(),
        }
    }

    pub fn close_modal(&mut self, cx: &mut Context<Self>) {
        // Plex may already have created the user while PIN and share setup is pending.
        if !self
            .dialog_request
            .can_dismiss(self.modal.as_ref(), self.profile_loading)
        {
            return;
        }
        self.dialog_request.start(0);
        self.admin_pin_input
            .update(cx, |input, cx| input.set_value("", cx));
        self.admin_current_pin_input
            .update(cx, |input, cx| input.set_value("", cx));
        self.plex_task = None;
        self.plex_auth = PlexAuthFlow::default();
        self.server_pass_input
            .update(cx, |input, cx| input.set_value("", cx));
        self.profile_pin_input
            .update(cx, |input, cx| input.set_value("", cx));
        self.profile_name_input
            .update(cx, |input, cx| input.set_value("", cx));
        self.pending_link.clear();
        self.profile_target = None;
        self.modal = None;
        cx.notify();
    }

    pub fn open_add_server(&mut self, cx: &mut Context<Self>) {
        if !self
            .dialog_request
            .can_dismiss(self.modal.as_ref(), self.profile_loading)
        {
            return;
        }
        self.close_modal(cx);
        self.modal = Some(ActiveModal::AddServer);
    }

    pub fn start_plex_oauth(&mut self, owner: Option<String>, cx: &mut Context<Self>) {
        if self.plex_auth.is_polling {
            return;
        }
        self.open_add_server(cx);
        self.connect_kind = ServerConnectKind::Plex;
        self.plex_auth.is_polling = true;
        self.plex_auth.status = Some(
            if owner.is_some() {
                "Loading Plex profiles…"
            } else {
                "Opening Plex sign-in…"
            }
            .into(),
        );
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        // Dropping this task on Close or a provider change discards pending authorization.
        self.plex_task = Some(cx.spawn(async move |weak, cx| {
            let result: Result<_, String> = async {
                if let Some(owner) = owner {
                    return tk
                        .spawn(async move { engine.edit_plex_link(owner).await })
                        .await
                        .map_err(|e| e.to_string())?
                        .map_err(|e| e.to_string());
                }
                let e = Arc::clone(&engine);
                let pin = tk
                    .spawn(async move { e.plex_start_pin_auth().await })
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                let _ = weak.update(cx, |app, cx| {
                    app.plex_auth.auth_url = Some(pin.auth_url.clone());
                    app.plex_auth.status = Some("Complete sign-in in your browser…".into());
                    cx.open_url(&pin.auth_url);
                    cx.notify();
                });
                for _ in 0..90 {
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                    let e = Arc::clone(&engine);
                    let pin_id = pin.pin_id;
                    if let Some(link) = tk
                        .spawn(async move { e.poll_plex_link(pin_id).await })
                        .await
                        .map_err(|e| e.to_string())?
                        .map_err(|e| e.to_string())?
                    {
                        return Ok(link);
                    }
                }
                Err("Plex sign-in expired. Try again.".into())
            }
            .await;
            let _ = weak.update(cx, |app, cx| {
                app.plex_auth = PlexAuthFlow::default();
                if !matches!(app.modal, Some(ActiveModal::AddServer)) {
                    return;
                }
                match result {
                    Ok(link) => {
                        app.profile_error = None;
                        app.modal = Some(ActiveModal::LinkPlexMember(
                            crate::state::PendingPlexLink(link),
                        ));
                    }
                    Err(error) => app.plex_auth.error = Some(error),
                }
                cx.notify();
            });
        }));
    }

    pub fn connect_jellyfin_or_emby(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.modal, Some(ActiveModal::AddServer)) {
            return;
        }
        let request = self.dialog_request.start(1);
        let kind = self.connect_kind;
        let generation = self.profile_generation;
        self.plex_auth.error = None;
        cx.notify();
        let url = self.server_url_input.read(cx).text().trim().to_string();
        let user = self.server_user_input.read(cx).text().trim().to_string();
        let pass = self.server_pass_input.read(cx).text().to_string();
        let srv_type = if self.connect_kind == ServerConnectKind::Jellyfin {
            ServerType::Jellyfin
        } else {
            ServerType::Emby
        };
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        cx.spawn(async move |weak, cx| {
            let res = tk
                .spawn(async move {
                    engine
                        .connect_jellyfin_or_emby(url, user, pass, srv_type)
                        .await
                })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if !app.dialog_request.finish(request)
                    || app.profile_generation != generation
                    || !matches!(app.modal, Some(ActiveModal::AddServer))
                    || app.connect_kind != kind
                {
                    if matches!(res, Ok(Ok(_))) {
                        app.refresh_all(cx);
                    }
                    return;
                }
                match res {
                    Ok(Ok(srv)) => {
                        app.modal = None;
                        app.toast = Some(format!("Connected {}", srv.name));
                        app.server_pass_input
                            .update(cx, |input, cx| input.set_value("", cx));
                        app.reset_profile_state(cx);
                    }
                    Ok(Err(e)) => app.plex_auth.error = Some(e.to_string()),
                    Err(e) => app.plex_auth.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn remove_server(&mut self, server_id: String, cx: &mut Context<Self>) {
        if let Err(error) = self.engine.remove_server(server_id.clone()) {
            self.error_banner = Some(format!("Could not remove server: {error}"));
            cx.notify();
            return;
        }
        self.video_queue.remove_server(&server_id);
        // Disconnecting cannot cancel a write already sent to Plex. Keep
        // pending requests and fresh-lookup markers for the same machine on
        // reconnect. Retire views keyed only by server and item IDs.
        self.media_menu = None;
        self.detail_cache
            .retain(|(server, _), _| server != &server_id);
        if self.detail_view.server_id == server_id {
            self.detail_reads = Default::default();
            self.detail_view = Default::default();
        }
        if self
            .party_selection
            .as_ref()
            .is_some_and(|i| i.server_id == server_id)
        {
            self.party_selection = None;
        }
        self.server_home_snapshots.remove(&server_id);
        self.startup_libraries.remove_server(&server_id);
        let mut evicted = self.library_cache.remove_server(&server_id);
        if self.library_view.server_id == server_id {
            self.cancel_library_load();
            self.library_cache_scope = None;
            evicted.extend(self.pending_library_snapshot.take());
            evicted.extend(self.library_snapshot.take());
            self.library_view = LibraryViewState::default();
        }
        crate::library_cache::drop_off_main_thread(&self.tokio, evicted);
        self.refresh_all(cx);
        self.rebuild_aggregated_home();
    }

    fn reset_profile_state(&mut self, cx: &mut Context<Self>) {
        self.media_menu = None;
        // A successful switch clears the outgoing views, but a write can
        // still be in flight when its owner switches back. Completed writes
        // already expired disk pages and remain marked for a fresh lookup.
        self.pending_plex_metadata
            .retain(|_, entry| !entry.deferred);
        self.video_queue.clear();
        self.party_selection = None;
        self.watchlist_filter = None;
        self.profile_generation = self.profile_generation.wrapping_add(1);
        self.watch_replay.next = None;
        self.watch_submissions = WatchSubmissions::default();
        self.watch_notices = WatchNotices::default();
        if is_watch_notice(self.toast.as_deref()) {
            self.toast = None;
        }
        self.servers.clear();
        self.server_home_snapshots.clear();
        self.detail_cache.clear();
        self.detail_reads = Default::default();
        self.libraries.clear();
        self.all_hubs.clear();
        self.server_statuses.clear();
        self.person_views.clear();
        self.catalog_views.clear();
        self.seerr_requests
            .retain_catalog_statuses(&self.catalog_views);
        self.detail_copy_groups.clear();
        self.nav_history.clear();
        self.selection = Destination::Home;
        self.row_scrolls.borrow_mut().clear();
        self.search_task = None;
        self.search_generation = self.search_generation.wrapping_add(1);
        self.cancel_library_load();
        self.startup_libraries = Default::default();
        let mut evicted = self.library_cache.clear_evicting();
        self.library_cache = Default::default();
        self.library_cache_scope = None;
        evicted.extend(self.pending_library_snapshot.take());
        evicted.extend(self.library_snapshot.take());
        crate::library_cache::drop_off_main_thread(&self.tokio, evicted);
        self.library_view = LibraryViewState::default();
        self.detail_view = DetailViewState::default();
        self.observed_media = None;
        self.secondary = SecondaryData::default();
        self.playback_restore = None;
        self.search_input
            .update(cx, |input, cx| input.set_value("", cx));
        let previous_name = self
            .active_profile
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_default();
        self.profiles = self.engine.list_profiles().unwrap_or_default();
        self.active_profile = self.engine.active_profile().ok();
        let display = self.wt_display_name_input.read(cx).text().to_string();
        if display.trim().is_empty()
            || display == previous_name
            || display == "Default"
            || display == "Viewer"
        {
            let name = self
                .active_profile
                .as_ref()
                .map(|p| p.name.clone())
                .unwrap_or_default();
            self.wt_display_name_input
                .update(cx, |input, cx| input.set_value(name, cx));
        }
        if self.active_profile.is_none() && !self.profiles.is_empty() {
            self.modal = Some(ActiveModal::ProfileSwitcher);
        }
        self.settings = self.engine.get_settings().unwrap_or_default();
        self.seerr_requests.update_settings(&self.settings);
        self.settings_unsaved = false;
        self.failed_service_save = None;
        self.refresh_home(true, cx);
        self.restore_remote(cx);
        self.settings_trakt_input.update(cx, |i, cx| {
            i.set_value(
                self.settings.trakt_client_id.clone().unwrap_or_default(),
                cx,
            )
        });
        self.seerr_http_consent
            .clone_from(&self.settings.seerr_http_allowed_url);
        self.settings_seerr_url_input.update(cx, |i, cx| {
            i.set_value(self.settings.seerr_url.clone().unwrap_or_default(), cx)
        });
        self.settings_seerr_key_input.update(cx, |i, cx| {
            i.set_value(self.settings.seerr_api_key.clone().unwrap_or_default(), cx)
        });
        self.settings_relay_input.update(cx, |i, cx| {
            i.set_value(self.settings.watch_together_relay_url.clone(), cx)
        });
        self.secondary
            .refresh_downloads(self.engine.list_downloads());
        self.secondary
            .refresh_rooms(self.engine.wt_list_recent_rooms());
        self.hydrate_cached_home();
        self.queue_startup_libraries();
    }

    pub fn open_profile_chooser(&mut self, cx: &mut Context<Self>) {
        if !self
            .dialog_request
            .can_dismiss(self.modal.as_ref(), self.profile_loading)
        {
            return;
        }
        self.show_pairing = false;
        self.close_modal(cx);
        self.profile_error = None;
        self.modal = Some(ActiveModal::ProfileSwitcher);
        self.profiles = self.engine.list_profiles().unwrap_or_default();
        cx.notify();
    }

    pub fn create_local_profile(&mut self, cx: &mut Context<Self>) {
        if self.profile_loading || !matches!(self.modal, Some(ActiveModal::ProfileSwitcher)) {
            return;
        }
        let name = self.profile_name_input.read(cx).text().to_string();
        match self.engine.create_profile(name, None, None, None) {
            Ok(profile) => {
                self.profiles.push(profile.clone());
                self.switch_profile(profile.id, None, cx);
            }
            Err(error) => {
                self.profile_error = Some(error.to_string());
                cx.notify();
            }
        }
    }

    pub fn select_profile(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.profile_loading {
            return;
        }
        let profile = match &self.modal {
            Some(ActiveModal::LinkPlexMember(link)) => {
                link.0.profiles().into_iter().find(|p| p.id == id)
            }
            Some(ActiveModal::ProfileSwitcher) => {
                self.profiles.iter().find(|p| p.id == id).cloned()
            }
            _ => None,
        };
        let Some(profile) = profile else { return };
        self.pending_link.select(&id);
        if profile.is_active {
            self.modal = None;
            cx.notify();
            return;
        }
        self.profile_error = None;
        self.profile_target = profile.is_pin_protected.then_some(profile.clone());
        self.profile_pin_input
            .update(cx, |input, cx| input.set_value("", cx));
        if profile.is_pin_protected {
            window.focus(&self.profile_pin_input.read(cx).focus_handle(cx), cx);
            cx.notify();
        } else {
            self.switch_profile(id, None, cx);
        }
    }

    pub fn submit_profile_pin(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.profile_target.as_ref() else {
            return;
        };
        let pin = self.profile_pin_input.read(cx).text().to_string();
        self.switch_profile(target.id.clone(), Some(pin), cx);
    }

    #[cfg(feature = "debug-bridge")]
    pub(crate) fn has_deferred_plex_metadata(&self) -> bool {
        self.pending_plex_metadata
            .values()
            .any(|entry| entry.deferred)
    }

    pub(crate) fn profile_switch_failed(&mut self, error: String, cx: &mut Context<Self>) {
        self.profile_loading = false;
        self.profile_error = Some(error);
        let mut completed = Vec::new();
        self.pending_plex_metadata.retain(|(_, id), entry| {
            if entry.deferred {
                completed.push((entry.scope.clone(), id.clone()));
            }
            !entry.deferred
        });
        for (scope, id) in completed {
            self.refresh_plex_metadata(&scope, &id, cx);
        }
    }

    pub fn switch_profile(&mut self, id: String, pin: Option<String>, cx: &mut Context<Self>) {
        if self.profile_loading {
            return;
        }
        let pending = match &self.modal {
            Some(ActiveModal::LinkPlexMember(link)) => Some(Arc::clone(&link.0)),
            Some(ActiveModal::ProfileSwitcher) => None,
            _ => return,
        };
        self.pending_link.select(&id);
        let handle = self.main_window;
        self.profile_loading = true;
        self.profile_error = None;
        let engine = Arc::clone(&self.engine);
        let runtime = self.tokio.clone();
        cx.spawn(async move |weak, cx| {
            let result = runtime
                .spawn(async move {
                    if let Some(link) = pending {
                        engine.select_plex_member(link, id, pin).await
                    } else {
                        engine
                            .switch_profile_authenticated(id, pin)
                            .await
                            .map(|_| ())
                    }
                })
                .await;
            let _ = handle.update(cx, |_, window, cx| {
                weak.update(cx, |app, cx| {
                    app.profile_pin_input
                        .update(cx, |input, cx| input.set_value("", cx));
                    match result {
                        Ok(Ok(())) => {
                            app.profile_loading = false;
                            // The UI still holds the outgoing profile for final progress.
                            app.stop_profile_playback(cx);
                            let mut pending = std::mem::take(&mut app.pending_link);
                            app.close_modal(cx);
                            app.reset_profile_state(cx);
                            app.refresh_profile_avatars(cx);
                            if let Some(action) = pending.unlocked(app.active_profile.as_ref()) {
                                app.perform_link(action, window, cx);
                            }
                        }
                        Ok(Err(error)) => app.profile_switch_failed(error.to_string(), cx),
                        Err(error) => app.profile_switch_failed(error.to_string(), cx),
                    }
                    cx.notify();
                })
            });
        })
        .detach();
        cx.notify();
    }

    fn stop_profile_playback(&mut self, cx: &mut Context<Self>) {
        self.opening_video = None;
        self.profile_generation = self.profile_generation.wrapping_add(1);
        self.stop_audio(cx);
        self.advance_playback();
        self.video_return_from_pip(cx);
        self.mini_player = None;
        if let Some(video) = self.active_video.take() {
            self.submit_progress(Progress::video(&video, "stopped"));
            if let Some(frame) = video.current_frame {
                let handle = self.main_window;
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, _| window.drop_image(frame));
                });
            }
            if let Some(player) = &video.player {
                player.stop_immediately();
            }
            drop(video.player);
            self.engine.clear_discord_presence();
            if let Some(media) = &video.room_media {
                media.report(&self.engine, "idle", Some(RoomMedia::idle_match(false)));
            }
        }
    }

    pub fn avatar_for_url(
        &self,
        identity: &str,
        url: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        let cached = self.images.avatar(identity);
        if cached.is_none()
            && let Some(url) = url
        {
            self.refresh_avatar(identity, url, false, cx);
        }
        cached
    }

    fn refresh_avatar(&self, identity: &str, url: &str, force: bool, cx: &mut Context<Self>) {
        if !self.images.claim_avatar(identity, force) {
            return;
        }
        let images = Arc::clone(&self.images);
        let runtime = self.tokio.clone();
        let identity = identity.to_string();
        let url = url.to_string();
        cx.spawn(async move |weak, cx| {
            let cache = Arc::clone(&images);
            let key = identity.clone();
            let _ = runtime
                .spawn(async move { cache.load_cached_avatar(&key).await })
                .await;
            let _ = weak.update(cx, |_, cx| cx.notify());
            let _ = runtime
                .spawn(async move { images.refresh_avatar(&identity, &url).await })
                .await;
            let _ = weak.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    fn refresh_profile_avatars(&self, cx: &mut Context<Self>) {
        for profile in &self.profiles {
            if let Some(url) = &profile.avatar_url {
                self.refresh_avatar(
                    &format!(
                        "plex-profile:{}",
                        profile.plex_home_uuid.as_deref().unwrap_or(&profile.id)
                    ),
                    url,
                    true,
                    cx,
                );
            }
        }
    }

    pub fn set_plex_proxy_trust(&mut self, key: &str, trusted: bool, cx: &mut Context<Self>) {
        let routes = &mut self.settings.disabled_plex_timeline_proxies;
        if trusted {
            routes.retain(|route| route != key);
        } else if !routes.iter().any(|route| route == key) {
            routes.push(key.to_owned());
        }
        if self.persist_settings(cx) && trusted {
            self.watch_replay.next = None;
        }
    }

    pub fn persist_settings(&mut self, cx: &mut Context<Self>) -> bool {
        let result = save_profile_settings(&self.engine, &self.settings, self.profile_loading);
        self.settings_unsaved = result.is_err();
        cx.notify();
        if let Err(error) = result {
            self.error_banner = Some(format!("Could not save settings: {error}"));
            return false;
        }
        self.settings_saved(cx);
        true
    }

    fn settings_saved(&mut self, cx: &mut Context<Self>) {
        if self.seerr_requests.update_settings(&self.settings) {
            self.secondary.invalidate_seerr();
            self.refresh_visible_explore(cx);
            for view in self.catalog_views.values_mut() {
                view.invalidate_lookup();
            }
            // Refresh the visible page now and history entries when revisited.
            if let Destination::CatalogDetail { key } = &self.selection {
                self.refresh_catalog(key.clone(), cx);
            }
        }
        if self
            .error_banner
            .as_ref()
            .is_some_and(|e| e.starts_with("Could not save settings:"))
        {
            self.error_banner = None;
        }
        if self.settings.companion_remote_enabled != self.remote_pairing.is_some() {
            self.restore_remote(cx);
        }
    }

    fn service_form(&self, cx: &Context<Self>) -> ServiceForm {
        ServiceForm {
            seerr_url: self.settings_seerr_url_input.read(cx).text().trim().into(),
            seerr_key: self.settings_seerr_key_input.read(cx).text().trim().into(),
            consent: self.seerr_http_consent.clone(),
            trakt: self.settings_trakt_input.read(cx).text().trim().into(),
            relay: self.settings_relay_input.read(cx).text().trim().into(),
        }
    }

    pub fn services_unsaved(&self) -> bool {
        self.failed_service_save.is_some()
    }

    pub fn can_retry_services(&self, cx: &Context<Self>) -> bool {
        self.failed_service_save
            .as_ref()
            .is_some_and(|failed| *failed == self.service_form(cx))
    }

    pub fn retry_services(&mut self, cx: &mut Context<Self>) {
        let Some(failed) = &self.failed_service_save else {
            return;
        };
        let form = self.service_form(cx);
        if let Some(candidate) = failed.retry(&form, &self.settings) {
            self.commit_service_settings(form, candidate, cx);
        }
    }

    pub fn save_service_settings(&mut self, cx: &mut Context<Self>) {
        let form = self.service_form(cx);
        let candidate = form.candidate(&self.settings);
        self.commit_service_settings(form, candidate, cx);
    }

    fn commit_service_settings(
        &mut self,
        form: ServiceForm,
        candidate: AppSettings,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        if let Err(error) = save_profile_settings(&self.engine, &candidate, self.profile_loading) {
            self.failed_service_save = Some(form);
            self.error_banner = Some(format!("Could not save settings: {error}"));
            self.toast = None;
            return;
        }
        let blocked = crate::state::http_seerr_target(&form.seerr_url).is_some()
            && candidate.seerr_http_allowed_url.is_none()
            && !form.seerr_key.is_empty();
        self.settings = candidate;
        self.failed_service_save = None;
        self.settings_unsaved = false;
        self.settings_saved(cx);
        self.toast = Some(if blocked {
            "Settings saved. Seerr is inactive until you use HTTPS or allow HTTP for this address."
                .into()
        } else {
            "Saved service settings".into()
        });
    }

    pub fn toggle_sidebar_hidden(&mut self, key: &str, cx: &mut Context<Self>) {
        let legacy_key = key
            .strip_prefix("lib::")
            .or_else(|| key.strip_prefix("nav::"));
        if self
            .settings
            .hidden_sidebar_items
            .iter()
            .any(|x| x == key || Some(x.as_str()) == legacy_key)
        {
            self.settings
                .hidden_sidebar_items
                .retain(|x| x != key && Some(x.as_str()) != legacy_key);
        } else {
            self.settings.hidden_sidebar_items.push(key.to_string());
        }
        self.persist_settings(cx);
    }

    pub fn move_sidebar_library(&mut self, order_key: &str, delta: isize, cx: &mut Context<Self>) {
        let mut keys: Vec<String> = ordered_libraries(&self.libraries, &self.settings)
            .into_iter()
            .map(|l| format!("{}::{}", l.server_id, l.id))
            .collect();
        if let Some(idx) = keys.iter().position(|k| k == order_key) {
            let target =
                (idx as isize + delta).clamp(0, keys.len().saturating_sub(1) as isize) as usize;
            keys.swap(idx, target);
            self.settings.sidebar_library_order = keys;
            self.persist_settings(cx);
        }
    }

    pub fn toggle_home_section_hidden(&mut self, sec_id: &str, cx: &mut Context<Self>) {
        if let Some(pos) = self
            .settings
            .hidden_home_sections
            .iter()
            .position(|x| x == sec_id)
        {
            self.settings.hidden_home_sections.remove(pos);
        } else {
            self.settings.hidden_home_sections.push(sec_id.to_string());
        }
        self.persist_settings(cx);
    }

    pub fn move_home_section(&mut self, sec_id: &str, delta: isize, cx: &mut Context<Self>) {
        let mut ids: Vec<String> = ordered_home_hubs(&self.all_hubs, &self.settings)
            .into_iter()
            .map(|h| crate::state::home_section_id(&h))
            .collect();
        if let Some(idx) = ids.iter().position(|k| k == sec_id) {
            let target =
                (idx as isize + delta).clamp(0, ids.len().saturating_sub(1) as isize) as usize;
            ids.swap(idx, target);
            self.settings.home_section_order = ids;
            self.persist_settings(cx);
        }
    }

    fn replace_link(&mut self) {
        self.pending_link.clear();
        if let Some(request) = self.link_lookup.take() {
            request.abort();
        }
    }

    pub(crate) fn handle_deep_link(
        &mut self,
        raw: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .dialog_request
            .can_dismiss(self.modal.as_ref(), self.profile_loading)
        {
            crate::push_deep_link(raw.to_owned());
            return;
        }
        if let Some(url) = crate::cinlum_link(raw) {
            let query: HashMap<_, _> = url
                .query_pairs()
                .into_owned()
                .filter(|(_, v)| !v.trim().is_empty())
                .collect();
            let target =
                match url.host_str().unwrap_or_default() {
                    "admin" => {
                        self.close_video_player(window, cx);
                        self.settings_tab = SettingsTab::Servers;
                        Some(Destination::Settings)
                    }
                    "stop" => {
                        self.replace_link();
                        self.close_video_player(window, cx);
                        self.stop_audio(cx);
                        return;
                    }
                    "home" => Some(Destination::Home),
                    "discover" => {
                        self.search_input
                            .update(cx, |input, cx| input.set_value("", cx));
                        self.schedule_search(String::new(), false, cx);
                        Some(Destination::Search)
                    }
                    "settings" => {
                        self.settings_tab = match query.get("tab").map(String::as_str) {
                            Some("servers") => SettingsTab::Servers,
                            Some("layout") => SettingsTab::Layout,
                            Some("playback") => SettingsTab::Playback,
                            _ => SettingsTab::General,
                        };
                        Some(Destination::Settings)
                    }
                    "library" => query.get("server").zip(query.get("id")).map(|(s, i)| {
                        Destination::Library {
                            server_id: s.clone(),
                            library_id: i.clone(),
                        }
                    }),
                    "detail" => {
                        if let Some((s, i)) = query.get("server").zip(query.get("id")) {
                            self.replace_link();
                            self.open_detail(s.clone(), i.clone(), cx);
                            return;
                        }
                        None
                    }
                    _ => None,
                };
            if let Some(target) = target {
                self.replace_link();
                self.navigate(target, cx);
                return;
            }
        }
        let Ok(action) = self.engine.parse_deep_link(raw.to_string()) else {
            return;
        };
        let mut pending = crate::links::PendingLink::default();
        match pending.route(action, self.active_profile.as_ref(), &self.profiles) {
            Ok(Some(action)) => {
                self.replace_link();
                self.perform_link(action, window, cx);
            }
            Ok(None) => {
                self.replace_link();
                self.open_profile_chooser(cx);
                self.pending_link = pending;
                self.profile_error =
                    Some("Unlock the requested Cinlum profile to continue.".into());
            }
            Err(message) => {
                self.error_banner = Some(message.into());
                cx.notify();
            }
        }
    }

    fn perform_link(
        &mut self,
        action: DeepLinkAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            DeepLinkAction::Open { .. } => {}
            DeepLinkAction::PlayItem {
                server_id, item_id, ..
            } => {
                self.play_by_id(server_id, item_id, "Deep Link Media".into(), window, cx);
            }
            DeepLinkAction::TuneLiveChannel { .. } | DeepLinkAction::PlayByExternalId { .. } => {
                if !RoomMedia::permits_launch(None, self.engine.wt_state().as_ref()) {
                    self.error_banner = Some("The host controls room playback.".into());
                    cx.notify();
                    return;
                }
                self.cancel_opening_video();
                if let Some(video) = &self.active_video
                    && video.transitioning
                {
                    self.resume_after_failed_transition();
                }
                self.advance_playback();
                let generation = self.playback_generation;
                let profile = self.profile_generation;
                let engine = self.engine.clone();
                let request = self
                    .tokio
                    .spawn(async move { crate::links::resolve(&engine, action).await });
                self.link_lookup = Some(request.abort_handle());
                cx.spawn_in(window, async move |weak, cx| {
                    let result = request.await;
                    let _ = weak.update_in(cx, |app, window, cx| {
                        if generation != app.playback_generation
                            || profile != app.profile_generation
                            || app.link_lookup.take().is_none()
                        {
                            return;
                        }
                        match result {
                            Ok(Ok(crate::links::Target::Media(item))) => {
                                app.play_item(*item, None, window, cx)
                            }
                            Ok(Ok(crate::links::Target::Channel(row))) => {
                                app.play_channel(*row, window, cx)
                            }
                            Ok(Err(error)) => app.error_banner = Some(error.to_string()),
                            Err(error) => {
                                app.error_banner =
                                    Some(format!("Could not open playback link: {error}"))
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }

    fn handle_global_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .dialog_request
            .can_dismiss(self.modal.as_ref(), self.profile_loading)
        {
            return;
        }
        let ks = &event.keystroke;
        if self.media_menu.is_some() {
            views::media_menu::handle_key(self, &ks.key, window, cx);
            cx.stop_propagation();
            return;
        }
        if ks.key == "tab"
            && !ks.modifiers.control
            && !ks.modifiers.platform
            && !ks.modifiers.alt
            && self.modal.is_none()
            && (self.active_video.is_none() || self.mini_player.is_some())
        {
            if ks.modifiers.shift {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            cx.stop_propagation();
            return;
        }
        if ks.key == "escape" && self.detail_view.version_menu_open {
            self.detail_view.version_menu_open = false;
            window.focus(&self.version_picker_focus, cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.active_video.is_some()
            && (self.mini_player.is_none() || self.mini_player_focus.is_focused(window))
        {
            if self
                .subtitle_query_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
                || self
                    .subtitle_language_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
            {
                if ks.key == "escape" {
                    window.focus(&self.focus_handle, cx);
                    self.close_player_menus(cx);
                }
                return;
            }
            if ks.key == "escape" {
                if self.active_video.as_ref().is_some_and(|v| {
                    v.panel.is_some()
                        || v.show_audio_menu
                        || v.show_sub_menu
                        || v.show_chapters_menu
                }) {
                    self.close_player_menus(cx);
                } else if self
                    .active_video
                    .as_ref()
                    .is_some_and(|v| !v.show_controls && v.active_skip.is_some())
                {
                    self.video_cancel_auto_skip(true, cx);
                } else if window.is_fullscreen() {
                    window.toggle_fullscreen();
                } else {
                    self.close_video_player(window, cx);
                }
                cx.stop_propagation();
                return;
            }
            if let Some(action) =
                crate::playback::player_action(&self.settings.hotkeys, &ks.key, ks.modifiers)
                    .map(str::to_owned)
            {
                self.run_player_action(&action, window, cx);
                cx.stop_propagation();
            }
            return;
        }

        if ks.key == "escape" && self.modal.is_some() {
            self.close_modal(cx);
            return;
        }

        if ks.modifiers.platform || ks.modifiers.control {
            match ks.key.as_str() {
                "1" => self.navigate(Destination::Home, cx),
                "2" => self.navigate(Destination::Discover, cx),
                "3" => self.navigate(Destination::Explore, cx),
                "f" => self.navigate(Destination::Search, cx),
                "4" => self.navigate(Destination::LiveTv, cx),
                "5" => self.navigate(Destination::Downloads, cx),
                "6" => self.navigate(Destination::WatchTogether, cx),
                "," => self.navigate(Destination::Settings, cx),
                _ => {}
            }
        }
    }

    // ---- Solid Sidebar (Discord Phoenix inspired) ----

    fn render_sidebar(&self, p: Palette, top_inset: f32, cx: &mut Context<Self>) -> AnyElement {
        let libs = visible_sidebar_libraries(&self.libraries, &self.settings);

        let nav_row = |id: String,
                       label: String,
                       icon_path: &'static str,
                       dest: Destination,
                       cx: &mut Context<Self>| {
            let active = self.selection == dest;
            let icon_col = if active {
                crate::theme::accent_ink(p)
            } else {
                p.text_subtle
            };
            div()
                .id(SharedString::from(id))
                .relative()
                .w_full()
                .h(px(38.0))
                .flex_none()
                .px(px(11.0))
                .rounded(px(9.0))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(10.0))
                .bg(if active {
                    p.accent_soft()
                } else {
                    rgba(0x00000000)
                })
                .hover(|s| if active { s } else { s.bg(p.surface_hover) })
                .text_size(px(14.0))
                .font_weight(if active {
                    gpui::FontWeight::SEMIBOLD
                } else {
                    gpui::FontWeight::MEDIUM
                })
                .text_color(if active { p.text } else { p.text_muted })
                .when(active, |el| {
                    el.child(
                        div()
                            .absolute()
                            .left(px(0.0))
                            .top(px(7.0))
                            .bottom(px(7.0))
                            .w(px(3.0))
                            .rounded_full()
                            .bg(p.accent),
                    )
                })
                .child(views::icon_svg(icon_path, 16.0, icon_col))
                .child(
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(SharedString::from(label)),
                )
                .on_click(cx.listener(move |app, _, _, cx| app.navigate(dest.clone(), cx)))
        };

        let mut list = div()
            .w_full()
            .px(px(10.0))
            .py(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0));
        for shortcut in MAIN_SIDEBAR_SHORTCUTS {
            if is_sidebar_item_visible(shortcut.key, &self.settings) {
                list = list.child(nav_row(
                    shortcut.key.into(),
                    shortcut.title.into(),
                    shortcut.icon,
                    shortcut.destination.clone(),
                    cx,
                ));
            }
        }
        let show_playlists = !self.servers.is_empty()
            && is_sidebar_item_visible(PLAYLISTS_SIDEBAR_SHORTCUT.key, &self.settings);

        if !libs.is_empty() || show_playlists {
            list = list.child(
                div()
                    .px(px(11.0))
                    .pt(px(16.0))
                    .pb(px(5.0))
                    .text_size(px(10.5))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(p.text_subtle)
                    .child("LIBRARIES"),
            );
            for lib in libs {
                let icon = match lib.kind {
                    LibraryKind::Movies => "icons/film.svg",
                    LibraryKind::Shows => "icons/tv.svg",
                    LibraryKind::Music => "icons/music.svg",
                    _ => "icons/folder.svg",
                };
                let dest = Destination::Library {
                    server_id: lib.server_id.clone(),
                    library_id: lib.id.clone(),
                };
                list = list.child(nav_row(
                    format!("nav-lib-{}::{}", lib.server_id, lib.id),
                    if self.servers.len() > 1 {
                        format!("{} — {}", lib.title, lib.server_name)
                    } else {
                        lib.title.clone()
                    },
                    icon,
                    dest,
                    cx,
                ));
            }
            if show_playlists {
                let shortcut = &PLAYLISTS_SIDEBAR_SHORTCUT;
                list = list.child(nav_row(
                    shortcut.key.into(),
                    shortcut.title.into(),
                    shortcut.icon,
                    shortcut.destination.clone(),
                    cx,
                ));
            }
        }

        let more: Vec<_> = MORE_SIDEBAR_SHORTCUTS
            .iter()
            .filter(|shortcut| is_sidebar_item_visible(shortcut.key, &self.settings))
            .collect();
        if !more.is_empty() {
            list = list.child(
                div()
                    .px(px(11.0))
                    .pt(px(16.0))
                    .pb(px(5.0))
                    .text_size(px(10.5))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(p.text_subtle)
                    .child("MORE"),
            );
            for shortcut in more {
                list = list.child(nav_row(
                    shortcut.key.into(),
                    shortcut.title.into(),
                    shortcut.icon,
                    shortcut.destination.clone(),
                    cx,
                ));
            }
        }

        let profile_name = self
            .active_profile
            .as_ref()
            .map(|pr| pr.name.clone())
            .unwrap_or_else(|| "Default".into());

        div()
            .w(px(crate::theme::SIDEBAR_WIDTH))
            .min_w(px(crate::theme::SIDEBAR_WIDTH))
            .max_w(px(crate::theme::SIDEBAR_WIDTH))
            .pt(px(top_inset))
            .h_full()
            .flex_none()
            .bg(p.sidebar)
            .border_r_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .child(velorra::scroll_area(
                "sidebar-scroll",
                &self.sidebar_scroll,
                &self.sidebar_scrollbar,
                list.into_any_element(),
                p,
                cx,
            ))
            .children(self.updates.sidebar(p, cx))
            // Blended profile footer (exact same solid sidebar background, crisp SVG action buttons)
            .child(
                div()
                    .px(px(12.0))
                    .py(px(10.0))
                    .border_t_1()
                    .border_color(p.border)
                    .bg(p.sidebar)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .id("footer-profile-btn")
                            .flex_1()
                            .min_w(px(0.0))
                            .px(px(6.0))
                            .py(px(4.0))
                            .rounded(px(8.0))
                            .hover(|s| s.bg(p.surface_hover))
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.open_profile_chooser(cx);
                            }))
                            .child(views::profile_avatar(
                                self,
                                self.active_profile
                                    .as_ref()
                                    .map(|p| p.id.as_str())
                                    .unwrap_or("local"),
                                &profile_name,
                                self.active_profile
                                    .as_ref()
                                    .and_then(|p| p.avatar_url.as_deref()),
                                28.0,
                                p,
                                cx,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(12.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(SharedString::from(profile_name)),
                            ),
                    )
                    .child(
                        div()
                            .id("footer-add-srv")
                            .w(px(28.0))
                            .h(px(28.0))
                            .rounded(px(7.0))
                            .hover(|s| s.bg(p.surface_hover))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .child(views::icon_svg("icons/plus.svg", 15.0, p.text_muted))
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.open_add_server(cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}

impl Focusable for CinlumApp {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CinlumApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.modal.is_some() || self.profile_loading {
            self.media_menu = None;
        }
        let p = palette_for_window(&self.settings, window);
        set_palette(cx, p);
        #[cfg(target_os = "macos")]
        self.sync_window_controls(window);

        let full_window_video =
            self.active_video.is_some() && self.pip_window.is_none() && self.mini_player.is_none();
        let mini_video =
            self.active_video.is_some() && self.pip_window.is_none() && self.mini_player.is_some();

        #[cfg(target_os = "macos")]
        if full_window_video || mini_video {
            self.sync_main_video_surface(window, cx);
            // Update mpv's render target immediately on window resize so the
            // background render thread arms its 120ms settle timer even while paused.
            let _ = self.pump_video_frame(window);
            if let Some(v) = &self.active_video
                && let Some(surface) = &mut self.video_surface
            {
                surface.sync_layout(
                    crate::mpv_surface::VideoLayoutParams {
                        fit: if mini_video {
                            crate::state::VideoFit::Fit
                        } else {
                            v.fit_mode
                        },
                        zoom: if mini_video { 1.0 } else { v.zoom },
                        video_aspect: v.video_aspect,
                        corner_radius: if mini_video { 10.0 } else { 0.0 },
                    },
                    gpui::rgb(0),
                    cx,
                );
            }
        }

        let drag_height = views::content_drag_height(window);
        let sidebar_inset = if drag_height > 0.0 {
            velorra::WINDOW_TOP_INSET
        } else {
            0.0
        };
        let has_banner = matches!(
            self.selection,
            Destination::MediaDetail { .. } | Destination::CatalogDetail { .. }
        );

        let content = div()
            .id("cinlum-root")
            .when(cx.has_global::<crate::theme::Inter>(), |root| {
                root.font_family("Inter")
            })
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_global_key_down))
            .relative()
            .size_full()
            .bg(if full_window_video {
                gpui::rgb(0x000000)
            } else {
                p.bg
            })
            .text_color(p.text)
            .flex()
            .flex_col()
            // Skip building the occluded browse page while the full-window player covers 100% of it.
            .when(!full_window_video, |root| {
                let main_content = match &self.selection {
                    Destination::Home => views::home::render_home(self, p, cx),
                    Destination::Discover => views::search_explore::render_search(self, p, cx),
                    Destination::Explore => views::search_explore::render_explore(self, p, cx),
                    Destination::Search => views::search_explore::render_search(self, p, cx),
                    Destination::PersonDetail { key } => {
                        views::browse::render_person(self, key, p, cx)
                    }
                    Destination::CatalogDetail { key } => {
                        views::detail::render_catalog_detail(self, key, p, window, cx)
                    }
                    Destination::Library { .. } => views::library::render_library(self, p, cx),
                    Destination::Playlists => views::library::render_playlists(self, p, cx),
                    Destination::LiveTv => views::search_explore::render_live_tv(self, p, cx),
                    Destination::Downloads => views::search_explore::render_downloads(self, p, cx),
                    Destination::WatchTogether => {
                        views::watch_together::render_watch_together(self, p, cx)
                    }
                    Destination::ServerControls { server_id } => {
                        views::admin::render_admin(self, server_id, p, cx)
                    }
                    Destination::Settings => views::settings::render_settings(self, p, cx),
                    Destination::MediaDetail { .. } => {
                        views::detail::render_detail(self, p, window, cx)
                    }
                };
                root.child(
                    div()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .flex()
                        .child(self.render_sidebar(p, sidebar_inset, cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .h_full()
                                .bg(p.bg)
                                .when(!has_banner, |el| el.pt(px(drag_height)))
                                .child(main_content),
                        ),
                )
                // Keep full-size window controls on the left without imposing their
                // height on the content pane. The drag strip stays above scrolling art.
                .when(drag_height > 0.0, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .w(px(crate::theme::SIDEBAR_WIDTH))
                            .h(px(sidebar_inset))
                            .child(velorra::window_titlebar(window, p, |_, cx| cx.quit())),
                    )
                    .child(
                        velorra::window_drag_region("content-drag")
                            .absolute()
                            .top_0()
                            .left(px(crate::theme::SIDEBAR_WIDTH))
                            .right_0()
                            .h(px(drag_height))
                            .block_mouse_except_scroll(),
                    )
                })
                .when_some(
                    views::player::render_music_mini_bar(self, p, cx),
                    |el, bar| el.child(bar),
                )
            })
            // Global toast notification
            .when_some(self.toast.clone(), |el, msg| {
                el.child(toast_banner(
                    "global-toast",
                    msg,
                    p,
                    |app, _, cx| {
                        app.toast = None;
                        cx.notify();
                    },
                    cx,
                ))
            })
            // Full-window GPU video player overlay
            .when(full_window_video, |el| {
                el.child(views::player::render_video_player(self, p, window, cx))
            })
            .when(mini_video, |el| {
                let mini = views::mini_player::render_mini_player(self, window, cx);
                if self.modal.is_some() {
                    el.child(mini)
                } else {
                    el.child(gpui::deferred(mini).with_priority(3))
                }
            })
            // Global error toast
            .when_some(self.visible_error().map(str::to_owned), |el, err| {
                el.child(error_toast_banner(
                    "global-error",
                    format!("Error: {err} (click to dismiss)"),
                    260.0,
                    p,
                    |app, _, cx| {
                        if app.error_banner.take().is_none() {
                            app.video_queue.dismiss_failure();
                        }
                        cx.notify();
                    },
                    cx,
                ))
            })
            // Modal overlay
            .when_some(views::settings::render_modal(self, p, cx), |el, modal| {
                el.child(modal)
            })
            .when_some(
                views::media_menu::render(self, p, window, cx),
                |el, menu| el.child(gpui::deferred(menu).with_priority(5)),
            )
            .child(velorra::window_resize_handles(window));

        #[cfg(target_os = "windows")]
        if !window.is_fullscreen() {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(views::windows_titlebar(window, p, !full_window_video))
                .child(div().flex_1().min_h(px(0.0)).w_full().child(content))
                .into_any_element();
        }
        content.into_any_element()
    }
}

#[cfg(test)]
mod progress_tests {
    use super::{Progress, ProgressQueue};
    use cinlum_core::ProgressOwner;
    use std::time::Duration;
    use tokio::sync::{mpsc, oneshot};

    #[tokio::test]
    async fn replay_runs_at_startup_and_after_reconnect_without_overlapping() {
        let mut replay = super::WatchReplay::default();
        let now = std::time::Instant::now();
        assert!(replay.due(now));
        let dir = tempfile::tempdir().unwrap();
        let engine = cinlum_core::CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let profile = engine.active_profile().unwrap().id;
        replay.request(now, &tokio::runtime::Handle::current(), engine, profile);
        assert!(!replay.due(now + Duration::from_secs(61)));
        replay.worker.take().unwrap().await.unwrap();
        assert!(!replay.due(now + Duration::from_secs(59)));
        assert!(replay.due(now + Duration::from_secs(60)));
        replay.next = None;
        assert!(replay.due(now));
    }

    #[test]
    fn only_a_running_clock_starts_history_and_errors_keep_the_last_sample() {
        let mut confirmed = None;
        let mut stats = crate::mpv::MpvPlaybackStats {
            timeline_ms: Some(55_000),
            ..Default::default()
        };
        assert!(!super::observe_timeline(&mut confirmed, &stats));
        assert_eq!(confirmed, None);
        stats.running = true;
        assert!(super::observe_timeline(&mut confirmed, &stats));
        stats.running = false;
        assert!(!super::observe_timeline(&mut confirmed, &stats));
        stats.running = true;
        stats.timeline_ms = Some(56_000);
        assert!(!super::observe_timeline(&mut confirmed, &stats));
        stats.error = Some("failed".into());
        stats.timeline_ms = Some(0);
        assert!(!super::observe_timeline(&mut confirmed, &stats));
        assert_eq!(confirmed, Some(56_000));
        stats.error = None;
        stats.eof_reached = true;
        stats.running = false;
        stats.duration_ms = 60_000;
        assert!(!super::observe_timeline(&mut confirmed, &stats));
        assert_eq!(confirmed, Some(60_000));
    }

    #[test]
    fn consumed_eof_stays_silent_until_a_running_replay() {
        let mut confirmed = None;
        let mut ended = false;
        let mut stats = crate::mpv::MpvPlaybackStats {
            running: true,
            timeline_ms: Some(200),
            duration_ms: 1000,
            ..Default::default()
        };
        for duration in [1000, 0] {
            stats.duration_ms = duration;
            stats.running = true;
            stats.eof_reached = false;
            assert!(super::observe_video_clock(
                &mut confirmed,
                &mut ended,
                &stats
            ));
            assert!(!ended);
            stats.running = false;
            stats.eof_reached = true;
            assert!(!super::observe_video_clock(
                &mut confirmed,
                &mut ended,
                &stats
            ));
            assert_eq!(
                super::consume_video_eof(&mut confirmed, &mut ended, duration),
                Some(if duration > 0 { duration } else { 200 })
            );
            for eof in [true, true, false] {
                stats.eof_reached = eof;
                assert!(!super::observe_video_clock(
                    &mut confirmed,
                    &mut ended,
                    &stats
                ));
                assert_eq!(confirmed, None);
                assert!(ended);
                assert_eq!(
                    super::consume_video_eof(&mut confirmed, &mut ended, duration),
                    None
                );
            }
        }
    }

    #[tokio::test]
    async fn start_and_unknown_duration_stop_are_never_offline_checkpoints() {
        let dir = tempfile::tempdir().unwrap();
        let engine = cinlum_core::CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let profile_id = engine.active_profile().unwrap().id;
        let (sent, mut received) = mpsc::unbounded_channel();
        let queue = ProgressQueue::new(&tokio::runtime::Handle::current(), move |id, report| {
            assert!(id.is_none());
            sent.send(report).unwrap();
            async {}
        });
        for (state, duration) in [("started", 60_000), ("stopped", 0)] {
            queue.enqueue(
                &engine,
                Progress {
                    owner: ProgressOwner {
                        profile_id: profile_id.clone(),
                        server_id: "server".into(),
                        account: "listener".into(),
                    },
                    item: "track".into(),
                    position: 55_000,
                    duration,
                    state,
                },
            );
        }
        drop(queue);
        assert_eq!(received.recv().await.unwrap().state, "started");
        assert_eq!(received.recv().await.unwrap().state, "stopped");
        let storage =
            cinlum_core::storage::Storage::open(cinlum_core::storage::database_path(dir.path()))
                .unwrap();
        assert!(
            storage
                .take_offline_watch_queue(&profile_id)
                .unwrap()
                .is_empty()
        );
    }

    async fn progress_step<T>(step: &str, work: impl Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(5), work)
            .await
            .unwrap_or_else(|_| panic!("progress fixture timed out waiting for {step}"))
    }

    #[tokio::test]
    async fn desktop_reports_only_the_current_persisted_watch_choice_as_queued() {
        use cinlum_core::storage::{PlexLinkUpdate, Storage, database_path};
        let dir = tempfile::tempdir().unwrap();
        let engine = cinlum_core::CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let profile = engine.active_profile().unwrap();
        let storage = Storage::open(database_path(dir.path())).unwrap();
        let server = serde_json::from_value(serde_json::json!({
            "profile_id": profile.id, "id": "library", "name": "Library",
            "machine_id": "fixture", "server_type": "Plex", "access_token": "fixture",
            "base_url": "http://127.0.0.1:1", "alternate_urls": [],
            "is_owned": false, "is_online": true
        }))
        .unwrap();
        storage
            .commit_plex_link(PlexLinkUpdate {
                local: &profile.id,
                owner: &profile,
                member: &profile,
                account_token: "account",
                member_token: "member",
                servers: &[server],
                expected_revision: None,
            })
            .unwrap();
        let owner = ProgressOwner::from(&engine.list_servers().unwrap()[0]);
        let queue = ProgressQueue::new(&tokio::runtime::Handle::current(), |_, _| async {});
        let mut replays = engine.subscribe_watched_replays();
        let prepare = |watched| {
            engine
                .prepare_watched_change(owner.clone(), "film".into(), watched)
                .unwrap()
        };
        let initial = prepare(true);
        let first_id = initial.request_id.clone();
        let result = queue.watched(engine.clone(), initial);
        assert_eq!(
            progress_step("queued watched change", result)
                .await
                .unwrap(),
            super::WatchedOutcome::Queued
        );
        assert_eq!(engine.sync_offline_watch_states().await.unwrap(), 0);
        assert!(replays.try_recv().is_err());

        assert_eq!(
            engine
                .pending_watched_request(&owner, "film")
                .unwrap()
                .unwrap()
                .request_id,
            first_id
        );
        let mut detail = crate::state::DetailViewState::default();
        assert_eq!(detail.watched_action(false), ("Mark Watched", true));
        detail.pending_watched = engine.pending_watched_choice(&owner, "film").unwrap();
        let (label, next) = detail.watched_action(false);
        assert_eq!((label, next), ("Watched · Pending", false));
        let reversal = prepare(next);
        assert_ne!(reversal.request_id, first_id);
        let result = queue.watched(engine.clone(), reversal);
        assert_eq!(
            progress_step("reversed watched change", result)
                .await
                .unwrap(),
            super::WatchedOutcome::Queued
        );
        detail.pending_watched = engine.pending_watched_choice(&owner, "film").unwrap();
        assert_eq!(detail.watched_action(false), ("Unwatched · Pending", true));
        assert!(replays.try_recv().is_err());

        let stale = prepare(false);
        engine.remove_server(owner.server_id).unwrap();
        let result = queue.watched(engine, stale);
        assert_eq!(
            progress_step("retired watch owner", result).await.unwrap(),
            super::WatchedOutcome::Rejected
        );
    }

    #[tokio::test]
    async fn manual_watch_follows_queued_stop_and_preserves_a_later_stop() {
        use cinlum_core::{ServerConnection, ServerType};
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        use tokio::net::{TcpListener, TcpStream};

        async fn request(
            listener: &TcpListener,
            expected: &str,
            position_ms: Option<i64>,
        ) -> TcpStream {
            progress_step(expected, async {
                let (socket, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(socket);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                assert!(line.starts_with(expected), "{line}");
                let mut length = 0;
                loop {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(size) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = size.trim().parse::<usize>().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).await.unwrap();
                if let Some(position) = position_ms {
                    let event: serde_json::Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(event["ItemId"], "film");
                    assert_eq!(event["PositionTicks"], position * 10_000);
                }
                reader.into_inner()
            })
            .await
        }

        async fn acknowledge(mut stream: TcpStream) {
            progress_step(
                "provider acknowledgement",
                stream.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n"),
            )
            .await
            .unwrap();
        }

        for (kind, later) in [(ServerType::Jellyfin, false), (ServerType::Emby, true)] {
            // Engine startup and synchronous SQLite commits are independent
            // of each individual loopback exchange.
            let dir = tempfile::tempdir().unwrap();
            let engine =
                cinlum_core::CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let server = ServerConnection {
                plex_linked: false,
                server_type: kind,
                id: "library".into(),
                name: "Library".into(),
                profile_id: engine.active_profile().unwrap().id,
                machine_id: "fixture".into(),
                user_id: Some("user".into()),
                access_token: "fixture".into(),
                alternate_urls: vec![],
                base_url: format!("http://{}", listener.local_addr().unwrap()),
                is_owned: false,
                is_online: true,
            };
            let owner = ProgressOwner::from(&server);
            engine.add_manual_server(server).unwrap();
            let writer = engine.clone();
            let (completed, mut deliveries) = mpsc::unbounded_channel();
            let queue =
                ProgressQueue::new(&tokio::runtime::Handle::current(), move |id, report| {
                    let completed = completed.clone();
                    let position = report.position;
                    let delivery = report.deliver(writer.clone(), id);
                    async move {
                        delivery.await;
                        completed.send(position).unwrap();
                    }
                });
            let report = |position, state| {
                queue.enqueue(
                    &engine,
                    Progress {
                        owner: owner.clone(),
                        item: "film".into(),
                        position,
                        duration: 100,
                        state,
                    },
                )
            };
            let resume = || engine.download_resume_position(owner.clone(), "film".into());
            report(0, "started");
            let blocked = request(&listener, "POST /Sessions/Playing ", Some(0)).await;
            report(35, "stopped");
            let change = engine
                .prepare_watched_change(owner.clone(), "film".into(), !later)
                .unwrap();
            let result = queue.watched(engine.clone(), change);
            if later {
                report(60, "stopped");
            }
            drop(queue);
            assert_eq!(resume(), if later { 60 } else { 35 });
            acknowledge(blocked).await;
            acknowledge(request(&listener, "POST /Sessions/Playing/Stopped ", Some(35)).await)
                .await;
            let method = if later { "DELETE" } else { "POST" };
            acknowledge(
                request(
                    &listener,
                    &format!("{method} /Users/user/PlayedItems/film "),
                    None,
                )
                .await,
            )
            .await;
            assert_eq!(
                progress_step("manual watched result", result)
                    .await
                    .unwrap(),
                super::WatchedOutcome::Accepted(None)
            );
            assert_eq!(resume(), if later { 60 } else { 0 });
            if later {
                acknowledge(request(&listener, "POST /Sessions/Playing/Stopped ", Some(60)).await)
                    .await;
            }
            // Wait for delivery and cleanup before reading SQLite again.
            let expected: &[i64] = if later { &[0, 35, 60] } else { &[0, 35] };
            for &position in expected {
                assert_eq!(
                    progress_step("progress delivery", deliveries.recv()).await,
                    Some(position)
                );
            }
            assert_eq!(progress_step("queue close", deliveries.recv()).await, None);
            assert_eq!(resume(), 0);
            let storage = cinlum_core::storage::Storage::open(cinlum_core::storage::database_path(
                dir.path(),
            ))
            .unwrap();
            assert!(
                storage
                    .take_offline_watch_queue(&owner.profile_id)
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[tokio::test]
    async fn offline_audio_and_minimized_video_use_the_retiring_clock_before_stop_is_staged() {
        use cinlum_core::{DownloadItem, DownloadStatus, MediaType};
        let dir = tempfile::tempdir().unwrap();
        let engine = cinlum_core::CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let owner = ProgressOwner {
            profile_id: engine.active_profile().unwrap().id,
            server_id: "server".into(),
            account: "listener".into(),
        };
        let report = |position, state| Progress {
            owner: owner.clone(),
            item: "item".into(),
            position,
            duration: 30_000,
            state,
        };
        let (started, mut calls) = mpsc::unbounded_channel();
        let queue = ProgressQueue::new(&tokio::runtime::Handle::current(), move |id, report| {
            let (release, wait) = oneshot::channel();
            started.send((id, report, release)).unwrap();
            async move { wait.await.unwrap() }
        });
        queue.enqueue(&engine, report(5_000, "playing"));
        let (_id, _, unblock) = calls.recv().await.unwrap();
        let path = std::env::current_exe().unwrap().canonicalize().unwrap();
        for media_type in [MediaType::Track, MediaType::Movie] {
            let row = DownloadItem {
                id: "selected".into(),
                version_id: Some("cut".into()),
                duration_ms: 30_000,
                progress_owner: Some(owner.clone()),
                item_id: "item".into(),
                server_id: owner.server_id.clone(),
                profile_id: owner.profile_id.clone(),
                media_type,
                title: "title".into(),
                subtitle: None,
                thumb_url: None,
                status: DownloadStatus::Completed,
                progress: 1.0,
                downloaded_bytes: 10,
                total_bytes: 10,
                local_path: Some(path.to_string_lossy().into_owned()),
                error_message: None,
            };
            let prepare = |row, stop| {
                let (audio, video) = if media_type == MediaType::Track {
                    (stop, None)
                } else {
                    (None, stop)
                };
                Progress::download_session(&engine, row, None, audio, video).unwrap()
            };
            let (item, session) = prepare(row.clone(), Some(report(9_000, "stopped")));
            assert_eq!(item.view_offset_ms, 9_000);
            assert_eq!(session.resume_position_ms, 9_000);
            assert_eq!(session.version_id, "cut");
            assert_eq!(std::path::Path::new(&session.stream_url), path);
            assert_eq!(
                prepare(row.clone(), Some(report(30_000, "stopped")))
                    .1
                    .resume_position_ms,
                0
            );
            let mut other = report(9_000, "stopped");
            other.owner.account = "other".into();
            assert_eq!(
                prepare(row.clone(), Some(other)).1.resume_position_ms,
                5_000
            );
            let mut other = report(9_000, "stopped");
            other.item = "other".into();
            assert_eq!(
                prepare(row.clone(), Some(other)).1.resume_position_ms,
                5_000
            );
            let mut legacy = row.clone();
            legacy.progress_owner = None;
            assert_eq!(
                prepare(legacy, Some(report(9_000, "stopped")))
                    .1
                    .resume_position_ms,
                0
            );
            // Preparation alone (including a failed transition) cannot commit a Stop.
            assert_eq!(prepare(row, None).1.resume_position_ms, 5_000);
            assert!(calls.is_empty());
        }
        queue.enqueue(&engine, report(9_000, "stopped"));
        assert_eq!(
            engine.download_resume_position(owner.clone(), "item".into()),
            9_000
        );
        unblock.send(()).unwrap();
        let (_, stop, release) = calls.recv().await.unwrap();
        assert_eq!(stop.position, 9_000);
        release.send(()).unwrap();
        drop(queue);
        assert!(calls.recv().await.is_none());
    }

    async fn assert_ordered(callbacks: &[(&str, &str, i64, &'static str)]) {
        use cinlum_core::storage::{Storage, database_path};
        let dir = tempfile::tempdir().unwrap();
        let engine = cinlum_core::CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let profile_id = engine.active_profile().unwrap().id;
        let (started, mut calls) = mpsc::unbounded_channel();
        let queue = ProgressQueue::new(&tokio::runtime::Handle::current(), move |id, report| {
            let (release, wait) = oneshot::channel();
            started.send((id, report, release)).unwrap();
            async move { wait.await.unwrap() }
        });
        let mut reports = callbacks
            .iter()
            .map(|&(account, item, position, state)| Progress {
                owner: ProgressOwner {
                    profile_id: profile_id.clone(),
                    server_id: "server".into(),
                    account: account.into(),
                },
                item: item.into(),
                position,
                duration: 60_000,
                state,
            });
        queue.enqueue(&engine, reports.next().unwrap());
        let mut first = Some(progress_step("first delivery", calls.recv()).await.unwrap());

        // GPUI starts its shutdown timer after the synchronous quit callback.
        // Prove the final write and queue close can finish while the first
        // delivery is still blocked, independent of the runner's disk speed.
        let remaining = reports.collect::<Vec<_>>();
        progress_step(
            "local writes and queue close",
            tokio::task::spawn_blocking(move || {
                for report in remaining {
                    queue.enqueue(&engine, report);
                }
                drop(queue);
                drop(engine);
            }),
        )
        .await
        .unwrap();
        let storage = Storage::open(database_path(dir.path())).unwrap();
        let saved = storage.take_offline_watch_queue(&profile_id).unwrap();
        assert_eq!(saved.len(), 2);
        let last = callbacks.last().unwrap();
        assert_eq!((saved[1].2.as_str(), saved[1].3), (last.1, last.2));
        assert_eq!(saved[0].3, callbacks[1].2);
        progress_step("progress queue drain", async {
            let mut previous = 0;
            for &expected in callbacks {
                let (id, report, release) = match first.take() {
                    Some(first) => first,
                    None => calls.recv().await.unwrap(),
                };
                if let Some(id) = id {
                    assert_ne!(expected.3, "started");
                    assert!(id.id() > previous);
                    previous = id.id();
                } else {
                    assert_eq!(expected.3, "started");
                }
                assert_eq!(
                    (
                        report.owner.account.as_str(),
                        report.item.as_str(),
                        report.position,
                        report.state
                    ),
                    expected
                );
                tokio::task::yield_now().await;
                assert!(calls.is_empty(), "concurrent progress delivery");
                release.send(()).unwrap();
            }
            assert!(calls.recv().await.is_none());
        })
        .await;
    }

    #[tokio::test]
    async fn audio_periodic_report_precedes_same_poll_eof_and_next_track() {
        assert_ordered(&[
            ("listener", "song", 60_000, "paused"),
            ("listener", "song", 60_000, "stopped"),
            ("listener", "next", 0, "started"),
            ("listener", "next", 0, "playing"),
        ])
        .await;
    }

    #[tokio::test]
    async fn video_transition_stop_precedes_replacement_and_quit_drains_final_stop() {
        assert_ordered(&[
            ("original", "episode", 10_000, "playing"),
            ("original", "episode", 13_000, "stopped"),
            ("replacement", "episode", 2_000, "started"),
            ("replacement", "episode", 2_000, "playing"),
            ("replacement", "episode", 3_000, "stopped"),
        ])
        .await;
    }
}
