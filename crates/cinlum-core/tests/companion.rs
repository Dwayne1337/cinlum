use cinlum_core::CinlumEngine;
use std::net::TcpListener;

#[test]
fn profile_changes_retire_the_remote_only_after_a_successful_switch() {
    let data = tempfile::tempdir().unwrap();
    let engine = CinlumEngine::new(data.path().to_string_lossy().into()).unwrap();
    let original = engine.active_profile().unwrap();
    let guest = engine
        .create_profile("Guest".into(), None, None, None)
        .unwrap();
    let port = TcpListener::bind("0.0.0.0:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let enable = || {
        engine
            .configure_companion_remote(true, port)
            .unwrap()
            .unwrap()
    };
    let session = enable();
    let mut settings = engine.get_settings().unwrap();
    settings.companion_remote_enabled = true;
    settings.companion_remote_port = port;
    engine.save_settings(settings).unwrap();

    assert!(engine.switch_profile("missing".into(), None).is_err());
    assert_eq!(enable(), session);
    engine.switch_profile(guest.id, None).unwrap();
    assert!(!engine.get_settings().unwrap().companion_remote_enabled);
    assert!(engine.drain_remote_commands().is_empty());
    // The disabled guest can reuse the port without waiting for the old listener.
    drop(TcpListener::bind(("0.0.0.0", port)).unwrap());
    engine.switch_profile(original.id, None).unwrap();
    assert!(engine.get_settings().unwrap().companion_remote_enabled);
    assert_ne!(enable(), session);
    engine.configure_companion_remote(false, port).unwrap();
    drop(TcpListener::bind(("0.0.0.0", port)).unwrap());
}
