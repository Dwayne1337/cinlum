use std::{env, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    for key in [
        "CINLUM_BUILD_COMMIT",
        "CINLUM_BUILD_NUMBER",
        "CINLUM_BUILD_CHANNEL",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    let commit = env::var("CINLUM_BUILD_COMMIT").unwrap_or_else(|_| "unknown".into());
    assert!(
        commit == "unknown"
            || (commit.len() == 40
                && commit
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))),
        "CINLUM_BUILD_COMMIT must be a full lowercase Git SHA"
    );
    let build = env::var("CINLUM_BUILD_NUMBER").unwrap_or_else(|_| "1".into());
    assert!(
        build
            .parse::<u32>()
            .is_ok_and(|number| (1..=2_100_000_000).contains(&number)),
        "CINLUM_BUILD_NUMBER must be a positive Android-compatible build number"
    );
    let channel = env::var("CINLUM_BUILD_CHANNEL").unwrap_or_else(|_| "development".into());
    assert!(
        matches!(channel.as_str(), "stable" | "nightly" | "development"),
        "CINLUM_BUILD_CHANNEL must be stable, nightly, or development"
    );

    let icon =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../assets/cinlum.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let version = env::var("CARGO_PKG_VERSION").unwrap();
        let mut resource = winresource::WindowsResource::new();
        resource
            // GPUI's Windows backend loads the application icon at resource ID 1.
            .set_icon(icon.to_str().expect("Cinlum icon path must be UTF-8"))
            .set("ProductName", "Cinlum")
            .set("FileDescription", "Cinlum native media player")
            .set("InternalName", "Cinlum")
            .set("OriginalFilename", "cinlum.exe")
            .set("ProductVersion", &version)
            .set("FileVersion", &version)
            .set(
                "LegalCopyright",
                "Copyright (C) Cinlum contributors; see COPYRIGHT",
            )
            .set(
                "Comments",
                &format!("Channel: {channel}; build: {build}; commit: {commit}"),
            );
        if channel != "stable" {
            resource.set_version_info(
                winresource::VersionInfo::FILEFLAGS,
                winresource::VersionInfo::VS_FF_PRERELEASE,
            );
        }
        resource
            .compile()
            .expect("Failed to embed Cinlum Windows icon and version metadata");
    }
}
