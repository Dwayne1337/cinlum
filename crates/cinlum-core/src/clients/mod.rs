mod connection_cache;
pub mod explore;
pub(crate) mod http_policy;
pub mod jellyfin;
pub mod plex;

pub(crate) const PLATFORM: &str = if cfg!(target_os = "android") {
    "Android"
} else if cfg!(target_os = "ios") {
    "iOS"
} else if cfg!(target_os = "tvos") {
    "tvOS"
} else if cfg!(target_os = "windows") {
    "Windows"
} else if cfg!(target_os = "linux") {
    "Linux"
} else {
    "macOS"
};

const DEVICE: &str = if cfg!(target_os = "macos") {
    "Mac"
} else {
    PLATFORM
};
