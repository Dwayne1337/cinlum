uniffi::setup_scaffolding!();
#[cfg(target_os = "android")]
mod android;

pub mod clients;
mod encoding;
pub mod engine;
pub mod error;
pub mod models;
pub mod services;
pub mod storage;

pub use engine::CinlumEngine;
pub use error::CinlumError;
pub use models::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::{dedup, deep_links, lyrics};
    use tempfile::tempdir;

    #[test]
    fn video_selection_defaults_to_details_and_is_profile_scoped() {
        let mut legacy = serde_json::to_value(AppSettings::default()).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("play_on_video_select");
        legacy["hardware_decoding"] = false.into();
        let mut settings: AppSettings = serde_json::from_value(legacy).unwrap();
        assert!(!settings.play_on_video_select && !settings.hardware_decoding);
        let dir = tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into_owned()).unwrap();
        let first = engine.active_profile().unwrap();
        settings.play_on_video_select = true;
        engine.save_settings(settings).unwrap();
        let second = engine
            .create_profile("Other".into(), None, None, None)
            .unwrap();
        engine.switch_profile(second.id, None).unwrap();
        assert!(!engine.get_settings().unwrap().play_on_video_select);
        engine.switch_profile(first.id, None).unwrap();
        assert!(engine.get_settings().unwrap().play_on_video_select);
    }

    #[test]
    fn selection_only_autoplays_individual_videos() {
        use MediaType::*;
        for kind in [Movie, Episode, Clip] {
            assert!(!play_selected_video(kind, false));
            assert!(play_selected_video(kind, true));
        }
        for kind in [
            Show, Season, Folder, Collection, Playlist, Artist, Album, Track, Photo, PhotoAlbum,
            Channel, Unknown,
        ] {
            assert!(!play_selected_video(kind, true));
        }
    }

    #[test]
    fn cache_ahead_preserves_old_profiles_and_round_trips_each_target() {
        let mut legacy = serde_json::to_value(AppSettings::default()).unwrap();
        legacy.as_object_mut().unwrap().remove("cache_ahead");
        legacy["hardware_decoding"] = false.into();
        for value in [legacy.clone(), {
            legacy["cache_ahead"] = "FuturePreset".into();
            legacy
        }] {
            let settings: AppSettings = serde_json::from_value(value).unwrap();
            assert_eq!(settings.cache_ahead, CacheAhead::Automatic);
            assert!(!settings.hardware_decoding);
        }

        let dir = tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into_owned()).unwrap();
        for (target, seconds) in [
            (CacheAhead::ThirtySeconds, Some(30)),
            (CacheAhead::OneMinute, Some(60)),
            (CacheAhead::TwoMinutes, Some(120)),
            (CacheAhead::FiveMinutes, Some(300)),
            (CacheAhead::Automatic, None),
        ] {
            let mut settings = engine.get_settings().unwrap();
            settings.cache_ahead = target;
            engine.save_settings(settings).unwrap();
            assert_eq!(engine.get_settings().unwrap().cache_ahead, target);
            assert_eq!(cache_ahead_seconds(target), seconds);
        }
    }

    #[test]
    fn rewind_limit_preserves_forward_target_and_round_trips() {
        let mut legacy = serde_json::to_value(AppSettings::default()).unwrap();
        legacy["cache_ahead"] = "FiveMinutes".into();
        legacy.as_object_mut().unwrap().remove("cache_behind");
        for value in [legacy.clone(), {
            legacy["cache_behind"] = "FuturePreset".into();
            legacy
        }] {
            let settings: AppSettings = serde_json::from_value(value).unwrap();
            assert_eq!(settings.cache_behind.mib(), 50);
            assert_eq!(settings.cache_ahead, CacheAhead::FiveMinutes);
        }
        let dir = tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into_owned()).unwrap();
        for limit in [
            CacheBehind::Off,
            CacheBehind::Mib25,
            CacheBehind::Mib50,
            CacheBehind::Mib128,
            CacheBehind::Mib256,
            CacheBehind::Mib512,
        ] {
            let mut settings = engine.get_settings().unwrap();
            settings.cache_ahead = CacheAhead::FiveMinutes;
            settings.cache_behind = limit;
            engine.save_settings(settings).unwrap();
            let saved = engine.get_settings().unwrap();
            assert_eq!(saved.cache_behind, limit);
            assert_eq!(saved.cache_ahead, CacheAhead::FiveMinutes);
        }
    }

    #[test]
    fn new_profiles_follow_the_system_and_keep_explicit_theme_choices() {
        let dir = tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into_owned()).unwrap();
        let first = engine.active_profile().unwrap();
        let mut settings = engine.get_settings().unwrap();
        assert_eq!(settings.theme_mode, ThemeMode::System);
        settings.theme_mode = ThemeMode::Dark;
        engine.save_settings(settings).unwrap();
        let guest = engine
            .create_profile("Guest".into(), None, None, None)
            .unwrap();
        engine.switch_profile(guest.id, None).unwrap();
        assert_eq!(engine.get_settings().unwrap().theme_mode, ThemeMode::System);
        engine.switch_profile(first.id, None).unwrap();
        assert_eq!(engine.get_settings().unwrap().theme_mode, ThemeMode::Dark);
    }

    #[test]
    fn test_deep_link_parsing() {
        let open = deep_links::parse_deep_link("cinlum://open?profile=Kids").unwrap();
        assert_eq!(
            open,
            DeepLinkAction::Open {
                profile: Some("Kids".into())
            }
        );

        let play_item = deep_links::parse_deep_link("cinlum://play?server=plex-1&id=42").unwrap();
        assert_eq!(
            play_item,
            DeepLinkAction::PlayItem {
                server_id: "plex-1".into(),
                item_id: "42".into(),
                profile: None
            }
        );

        let play_ext =
            deep_links::parse_deep_link("cinlum://play?type=show&tvdb=81189&mode=shuffle").unwrap();
        assert_eq!(
            play_ext,
            DeepLinkAction::PlayByExternalId {
                media_type: MediaType::Show,
                tmdb: None,
                tvdb: Some("81189".into()),
                imdb: None,
                plex: None,
                mode: "shuffle".into(),
                profile: None,
            }
        );

        let live =
            deep_links::parse_deep_link("cinlum://live?channel=HBO&start=beginning").unwrap();
        assert_eq!(
            live,
            DeepLinkAction::TuneLiveChannel {
                channel: "HBO".into(),
                server_id: None,
                start: "beginning".into(),
                profile: None,
            }
        );
    }

    #[test]
    fn test_synced_lyrics_parsing() {
        let sample = "[00:12.50] First line\n[01:05.25] Second line\nPlain line";
        let lines = lyrics::parse_lyrics(sample);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].timestamp_ms, Some(12_500));
        assert_eq!(lines[0].text, "First line");
        assert_eq!(lines[1].timestamp_ms, Some(65_250));
        assert_eq!(lines[2].timestamp_ms, None);
    }

    #[test]
    fn test_continue_watching_dedup() {
        let make_item = |server_id: &str, id: &str, res: &str| MediaItem {
            library_title: None,
            sort_title: None,
            id: id.into(),
            server_id: server_id.into(),
            server_name: server_id.into(),
            server_type: ServerType::Plex,
            media_type: MediaType::Movie,
            title: "The Matrix".into(),
            subtitle: None,
            summary: None,
            tagline: None,
            year: Some(1999),
            content_rating: None,
            rating: None,
            audience_rating: None,
            duration_ms: 8160000,
            view_offset_ms: 120000,
            is_watched: false,
            is_favorite: false,
            thumb_url: None,
            art_url: None,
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
            genres: vec![],
            badges: MediaBadges {
                resolution: Some(res.into()),
                is_hdr: false,
                is_dolby_vision: false,
                audio_codec: None,
                audio_channels: None,
                is_atmos: false,
            },
            external_ids: ExternalIds {
                tmdb: Some("603".into()),
                tvdb: None,
                imdb: Some("tt0133093".into()),
                plex_guid: None,
            },
            added_at: None,
            alternate_copies: vec![],
        };

        let merged = dedup::deduplicate_continue_watching(vec![
            make_item("plex-home", "100", "4K"),
            make_item("jf-remote", "200", "1080P"),
        ]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].alternate_copies.len(), 1);
        assert_eq!(merged[0].alternate_copies[0].server_id, "jf-remote");
    }

    #[test]
    fn test_engine_storage_profiles_and_settings() {
        let dir = tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into_owned()).unwrap();

        let profiles = engine.list_profiles().unwrap();
        assert_eq!(profiles.len(), 1);
        assert!(profiles[0].is_active);

        let kids = engine
            .create_profile("Kids".into(), None, None, Some("1234".into()))
            .unwrap();
        assert!(kids.is_pin_protected);
        assert!(
            engine
                .switch_profile("Kids".into(), Some("0000".into()))
                .is_err()
        );
        let active = engine
            .switch_profile("Kids".into(), Some("1234".into()))
            .unwrap();
        assert_eq!(active.name, "Kids");

        let mut settings = engine.get_settings().unwrap();
        settings.force_tv_mode = true;
        settings.hdr_enabled = false;
        engine.save_settings(settings).unwrap();

        let exported = engine.export_settings_json().unwrap();
        assert!(exported.contains("\"force_tv_mode\": true"));
        let imported = engine.import_settings_json(exported).unwrap();
        assert!(imported.force_tv_mode);
        assert!(!imported.hdr_enabled);
    }

    #[test]
    fn test_owp_code_normalization_and_relays() {
        use crate::services::watch_together::{
            default_public_relays, format_owp_code, normalize_owp_code, resolve_custom_relay_ws_url,
        };
        assert_eq!(normalize_owp_code("k7m-q2x"), Some("K7MQ2X".into()));
        assert_eq!(normalize_owp_code(" 9ab cde "), Some("9ABCDE".into()));
        assert_eq!(normalize_owp_code("000000"), None); // 0 not in OWP alphabet
        assert_eq!(format_owp_code("k7mq2x"), "K7M-Q2X");

        let relays = default_public_relays();
        assert_eq!(relays.len(), 3);
        assert!(relays[0].prefixes.contains('2')); // NA
        assert!(relays[1].prefixes.contains('9')); // EU
        assert!(relays[2].prefixes.contains('G')); // Asia

        let custom = resolve_custom_relay_ws_url("https://party.example.com/").unwrap();
        assert_eq!(custom.url, "wss://party.example.com/v1/ws");
    }

    #[test]
    fn test_parse_plex_shared_servers_xml() {
        let xml = r#"<MediaContainer size="1">
            <SharedServer id="41132228" username="" userID="582827269" allowSync="1" allowChannels="0" allLibraries="0" filterMovies="contentRating=PG-13">
                <Section id="140137909" key="1" title="Filme" type="movie" shared="1" />
                <Section id="140137912" key="5" title="Filme 4K" type="movie" shared="0" />
            </SharedServer>
        </MediaContainer>"#;
        let map = crate::clients::plex::parse_shared_servers_xml(xml);
        let s = map.get("582827269").unwrap();
        assert_eq!(s.id, "41132228");
        assert!(s.allow_sync);
        assert!(!s.allow_channels);
        assert_eq!(s.filter_movies, "contentRating=PG-13");
        assert_eq!(s.sections.len(), 2);
        assert!(s.sections[0].is_shared);
        assert!(!s.sections[1].is_shared);
    }
}
