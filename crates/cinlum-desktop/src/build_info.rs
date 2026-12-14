#[derive(serde::Serialize)]
struct BuildInfo {
    name: &'static str,
    version: &'static str,
    commit: &'static str,
    build: u32,
    channel: &'static str,
    os: &'static str,
    arch: &'static str,
}

// A Windows GUI process normally starts without a console. Attach only
// when stdout is absent or invalid, preserving pipes and redirected files.
#[cfg(windows)]
fn attach_version_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> *mut std::ffi::c_void;
        fn GetFileType(handle: *mut std::ffi::c_void) -> u32;
        fn AttachConsole(process: u32) -> i32;
    }
    const STD_OUTPUT_HANDLE: u32 = -11_i32 as u32;
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    unsafe {
        let handle = GetStdHandle(STD_OUTPUT_HANDLE);
        if handle.is_null() || handle as isize == -1 || GetFileType(handle) == 0 {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

/// Report identity without creating a GUI, profile directory, or network client.
pub fn print(json: bool) {
    #[cfg(windows)]
    attach_version_console();
    let info = BuildInfo {
        name: "Cinlum",
        version: env!("CARGO_PKG_VERSION"),
        commit: option_env!("CINLUM_BUILD_COMMIT").unwrap_or("unknown"),
        build: option_env!("CINLUM_BUILD_NUMBER")
            .unwrap_or("1")
            .parse()
            .expect("build.rs validates the build number"),
        channel: option_env!("CINLUM_BUILD_CHANNEL").unwrap_or("development"),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
    };
    if json {
        println!(
            "{}",
            serde_json::to_string(&info).expect("build identity is valid JSON")
        );
    } else {
        println!(
            "{} {} ({} build {}, {})",
            info.name, info.version, info.channel, info.build, info.commit
        );
    }
}
