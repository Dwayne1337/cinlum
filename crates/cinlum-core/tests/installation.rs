use cinlum_core::{
    CinlumEngine,
    services::deep_links,
    storage::{self, Storage},
};
use tempfile::tempdir;

#[test]
fn new_installation_uses_cinlum_database_and_own_link_scheme() {
    let data = tempdir().unwrap();
    let _engine = CinlumEngine::new(data.path().to_string_lossy().into()).unwrap();
    assert!(data.path().join("cinlum.sqlite3").is_file());
    assert!(deep_links::parse_deep_link("cinlum://open?profile=Default").is_ok());
    assert!(deep_links::parse_deep_link("other://open?profile=Default").is_err());
}

#[test]
fn apple_storage_uses_its_own_directory() {
    let root = tempdir().unwrap();
    let expected = root.path().join("Cinlum");
    assert_eq!(storage::apple_data_directory(root.path()), expected);
}

#[test]
fn new_profiles_use_versioned_cinlum_pins_across_restarts() {
    let data = tempdir().unwrap();
    let path = storage::database_path(data.path());
    let profile = Storage::open(&path)
        .unwrap()
        .create_profile("New".into(), None, None, Some("1234".into()))
        .unwrap();
    let saved: String = rusqlite::Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT pin_hash FROM profiles WHERE id = ?1",
            [&profile.id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(saved.starts_with("cinlum-v1:"));
    let reopened = Storage::open(&path).unwrap();
    assert!(reopened.switch_profile(&profile.id, None).is_err());
    assert!(reopened.switch_profile(&profile.id, Some("0000")).is_err());
    assert!(reopened.switch_profile(&profile.id, Some("1234")).is_ok());
}
