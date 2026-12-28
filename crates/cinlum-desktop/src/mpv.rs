#[cfg(test)]
#[path = "native_render_tests.rs"]
mod native_render_tests;

use std::ffi::{CStr, CString, c_char, c_double, c_int, c_void};
#[cfg(target_os = "macos")]
use std::sync::atomic::AtomicU32;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use cinlum_core::{AppSettings, PlaybackSessionInfo};
use gpui::RenderImage;
use image::{Frame, RgbaImage};
use libloading::{Library, Symbol};
use smallvec::smallvec;

// The frame pump keeps running during a resize, including while paused. Only
// change the native target once the viewport settles, leaving GPUI to scale
// each arriving frame in the meantime.
struct RenderSize {
    active: (u32, u32),
    pending: Option<((u32, u32), Instant)>,
}

impl RenderSize {
    const SETTLE: Duration = Duration::from_millis(120);

    fn new(width: u32, height: u32) -> Self {
        Self {
            active: (width, height),
            pending: None,
        }
    }

    fn update(&mut self, size: (u32, u32), has_frame: bool, now: Instant) -> bool {
        if size == self.active {
            self.pending = None;
            return false;
        }
        if has_frame {
            match self.pending {
                Some((last, since)) if last == size => {
                    if now.duration_since(since) < Self::SETTLE {
                        return false;
                    }
                }
                _ => {
                    self.pending = Some((size, now));
                    return false;
                }
            }
        }
        self.active = size;
        self.pending = None;
        true
    }

    #[cfg(any(test, target_os = "macos"))]
    fn next_render_deadline(
        &self,
        now: Instant,
        redraw_pending: bool,
        loading: bool,
    ) -> Option<Duration> {
        // FILE_LOADED wakes the renderer. Until then it cannot settle a resize.
        if loading {
            return None;
        }
        let resize = self
            .pending
            .map(|(_, since)| Self::SETTLE.saturating_sub(now.duration_since(since)));
        // A failed target needs a wakeup even if paused. Avoid spinning on persistent failures.
        let retry = redraw_pending.then_some(Duration::from_millis(50));
        resize.into_iter().chain(retry).min()
    }

    #[cfg(target_os = "macos")]
    fn commit_if_settled(&mut self, now: Instant) -> Option<(u32, u32)> {
        let (size, since) = self.pending?;
        if now.duration_since(since) < Self::SETTLE {
            return None;
        }
        self.active = size;
        self.pending = None;
        Some(size)
    }
}

#[test]
fn continuous_resize_only_commits_the_final_size() {
    let mut target = RenderSize::new(1280, 720);
    let mut now = Instant::now();
    assert!(target.update((640, 360), false, now));
    for n in 1..=120 {
        now += Duration::from_millis(16);
        assert!(!target.update((640 + n * 2, 360 + n * 2), true, now));
        assert_eq!(target.active, (640, 360));
    }
    let final_size = (880, 600);
    assert!(!target.update(final_size, true, now + Duration::from_millis(119)));
    now += RenderSize::SETTLE;
    assert!(target.update(final_size, true, now));
    assert!(!target.update(final_size, true, now));
    assert!(!target.update((900, 600), true, now));
    assert!(!target.update(final_size, true, now));
    assert!(target.pending.is_none());
    assert_eq!(target.active, final_size);
}

// ---- libmpv C ABI (client.h, render.h) ----

const MPV_FORMAT_STRING: c_int = 1;
const MPV_FORMAT_NODE: c_int = 6;
const MPV_FORMAT_NODE_ARRAY: c_int = 7;

#[repr(C)]
union MpvNodeValue {
    string: *const c_char,
    list: *mut MpvNodeList,
    // Preserve the ABI's size/alignment on 32-bit platforms too.
    number: c_double,
    integer: i64,
}
#[repr(C)]
struct MpvNode {
    value: MpvNodeValue,
    format: c_int,
}
#[repr(C)]
struct MpvNodeList {
    num: c_int,
    values: *mut MpvNode,
    keys: *mut *mut c_char,
}

const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_DOUBLE: c_int = 5;

const MPV_RENDER_PARAM_INVALID: c_int = 0;
const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;

#[repr(C)]
struct MpvRenderParam {
    param_type: c_int,
    data: *mut c_void,
}

type MpvRenderUpdateFn = unsafe extern "C" fn(*mut c_void);

type FnMpvCreate = unsafe extern "C" fn() -> *mut c_void;
type FnMpvInitialize = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnMpvTerminateDestroy = unsafe extern "C" fn(*mut c_void);
type FnMpvSetOptionString =
    unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
type FnMpvCommandAsync = unsafe extern "C" fn(*mut c_void, u64, *const *const c_char) -> c_int;
type FnMpvSetProperty =
    unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int;
type FnMpvSetPropertyString =
    unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
type FnMpvGetProperty =
    unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int;
type FnMpvGetPropertyString = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char;
type FnMpvFree = unsafe extern "C" fn(*mut c_void);
#[repr(C)]
struct MpvEvent {
    id: c_int,
    error: c_int,
    reply: u64,
    data: *mut c_void,
}
#[repr(C)]
struct MpvEndFile {
    reason: c_int,
    error: c_int,
}
#[repr(C)]
struct MpvLogMessage {
    prefix: *const c_char,
    level: *const c_char,
    text: *const c_char,
    log_level: c_int,
}
type FnMpvWaitEvent = unsafe extern "C" fn(*mut c_void, c_double) -> *const MpvEvent;
type FnMpvRequestLogMessages = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;
type FnMpvErrorString = unsafe extern "C" fn(c_int) -> *const c_char;

type FnMpvRenderContextCreate =
    unsafe extern "C" fn(*mut *mut c_void, *mut c_void, *mut MpvRenderParam) -> c_int;
type FnMpvRenderContextSetUpdateCallback =
    unsafe extern "C" fn(*mut c_void, Option<MpvRenderUpdateFn>, *mut c_void);
type FnMpvRenderContextUpdate = unsafe extern "C" fn(*mut c_void) -> u64;
type FnMpvRenderContextRender = unsafe extern "C" fn(*mut c_void, *mut MpvRenderParam) -> c_int;
type FnMpvRenderContextFree = unsafe extern "C" fn(*mut c_void);

struct LibMpvApi {
    _lib: Library,
    mpv_create: FnMpvCreate,
    mpv_initialize: FnMpvInitialize,
    mpv_terminate_destroy: FnMpvTerminateDestroy,
    mpv_set_option_string: FnMpvSetOptionString,
    mpv_command_async: FnMpvCommandAsync,
    mpv_set_property: FnMpvSetProperty,
    mpv_set_property_string: FnMpvSetPropertyString,
    mpv_get_property: FnMpvGetProperty,
    mpv_get_property_string: FnMpvGetPropertyString,
    mpv_free: FnMpvFree,
    mpv_wait_event: FnMpvWaitEvent,
    mpv_request_log_messages: FnMpvRequestLogMessages,
    mpv_error_string: FnMpvErrorString,
    mpv_render_context_create: FnMpvRenderContextCreate,
    mpv_render_context_set_update_callback: FnMpvRenderContextSetUpdateCallback,
    mpv_render_context_update: FnMpvRenderContextUpdate,
    mpv_render_context_render: FnMpvRenderContextRender,
    mpv_render_context_free: FnMpvRenderContextFree,
}

unsafe impl Send for LibMpvApi {}
unsafe impl Sync for LibMpvApi {}

static LIBMPV: OnceLock<Option<LibMpvApi>> = OnceLock::new();

fn candidate_libmpv_paths() -> Vec<String> {
    let mut paths = Vec::new();
    if let Ok(env_path) = std::env::var("CINLUM_LIBMPV_PATH")
        && !env_path.is_empty()
    {
        paths.push(env_path);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        #[cfg(target_os = "macos")]
        {
            paths.push(
                dir.join("../Frameworks/libmpv.2.dylib")
                    .to_string_lossy()
                    .into(),
            );
            paths.push(dir.join("libmpv.2.dylib").to_string_lossy().into());
        }
        #[cfg(target_os = "windows")]
        {
            paths.push(dir.join("libmpv-2.dll").to_string_lossy().into());
            paths.push(dir.join("mpv-2.dll").to_string_lossy().into());
        }
        #[cfg(target_os = "linux")]
        {
            paths.push(dir.join("libmpv.so.2").to_string_lossy().into());
        }
    }

    #[cfg(target_os = "macos")]
    {
        paths.extend([
            "/opt/homebrew/opt/mpv/lib/libmpv.2.dylib".into(),
            "/opt/homebrew/lib/libmpv.2.dylib".into(),
            "/usr/local/opt/mpv/lib/libmpv.2.dylib".into(),
            "/usr/local/lib/libmpv.2.dylib".into(),
            "libmpv.2.dylib".into(),
        ]);
    }
    #[cfg(target_os = "linux")]
    {
        paths.extend([
            "libmpv.so.2".into(),
            "libmpv.so".into(),
            "/usr/lib/libmpv.so.2".into(),
            "/usr/lib/x86_64-linux-gnu/libmpv.so.2".into(),
            "/usr/lib/aarch64-linux-gnu/libmpv.so.2".into(),
        ]);
    }
    #[cfg(target_os = "windows")]
    {
        paths.extend([
            "libmpv-2.dll".into(),
            "mpv-2.dll".into(),
            "mpv-1.dll".into(),
        ]);
    }
    paths
}

fn load_libmpv() -> Option<&'static LibMpvApi> {
    LIBMPV
        .get_or_init(|| {
            for path in candidate_libmpv_paths() {
                let Ok(lib) = (unsafe { Library::new(&path) }) else {
                    continue;
                };
                unsafe {
                    let Ok(mpv_create) = lib
                        .get::<FnMpvCreate>(b"mpv_create\0")
                        .map(|s: Symbol<FnMpvCreate>| *s)
                    else {
                        continue;
                    };
                    let Ok(mpv_initialize) =
                        lib.get::<FnMpvInitialize>(b"mpv_initialize\0").map(|s| *s)
                    else {
                        continue;
                    };
                    let Ok(mpv_terminate_destroy) = lib
                        .get::<FnMpvTerminateDestroy>(b"mpv_terminate_destroy\0")
                        .map(|s| *s)
                    else {
                        continue;
                    };
                    let Ok(mpv_set_option_string) = lib
                        .get::<FnMpvSetOptionString>(b"mpv_set_option_string\0")
                        .map(|s| *s)
                    else {
                        continue;
                    };
                    let Ok(mpv_command_async) = lib
                        .get::<FnMpvCommandAsync>(b"mpv_command_async\0")
                        .map(|s| *s)
                    else {
                        continue;
                    };
                    let Ok(mpv_set_property) = lib
                        .get::<FnMpvSetProperty>(b"mpv_set_property\0")
                        .map(|s| *s)
                    else {
                        continue;
                    };
                    let Ok(mpv_set_property_string) = lib
                        .get::<FnMpvSetPropertyString>(b"mpv_set_property_string\0")
                        .map(|s| *s)
                    else {
                        continue;
                    };
                    let Ok(mpv_get_property) = lib
                        .get::<FnMpvGetProperty>(b"mpv_get_property\0")
                        .map(|s| *s)
                    else {
                        continue;
                    };
                    let Ok(mpv_get_property_string) = lib
                        .get::<FnMpvGetPropertyString>(b"mpv_get_property_string\0")
                        .map(|s| *s)
                    else {
                        continue;
                    };
                    let Ok(mpv_free) = lib.get::<FnMpvFree>(b"mpv_free\0").map(|s| *s) else {
                        continue;
                    };
                    let Ok(mpv_wait_event) =
                        lib.get::<FnMpvWaitEvent>(b"mpv_wait_event\0").map(|s| *s)
                    else {
                        continue;
                    };
                    let Ok(mpv_request_log_messages) = lib
                        .get::<FnMpvRequestLogMessages>(b"mpv_request_log_messages\0")
                        .map(|s| *s)
                    else {
                        continue;
                    };
                    let Ok(mpv_error_string) = lib
                        .get::<FnMpvErrorString>(b"mpv_error_string\0")
                        .map(|s| *s)
                    else {
                        continue;
                    };
                    let Ok(mpv_render_context_create) = lib
                        .get::<FnMpvRenderContextCreate>(b"mpv_render_context_create\0")
                        .map(|s| *s)
                    else {
                        continue;
                    };
                    let Ok(mpv_render_context_set_update_callback) = lib
                        .get::<FnMpvRenderContextSetUpdateCallback>(
                            b"mpv_render_context_set_update_callback\0",
                        )
                        .map(|s| *s)
                    else {
                        continue;
                    };
                    let Ok(mpv_render_context_update) = lib
                        .get::<FnMpvRenderContextUpdate>(b"mpv_render_context_update\0")
                        .map(|s| *s)
                    else {
                        continue;
                    };
                    let Ok(mpv_render_context_render) = lib
                        .get::<FnMpvRenderContextRender>(b"mpv_render_context_render\0")
                        .map(|s| *s)
                    else {
                        continue;
                    };
                    let Ok(mpv_render_context_free) = lib
                        .get::<FnMpvRenderContextFree>(b"mpv_render_context_free\0")
                        .map(|s| *s)
                    else {
                        continue;
                    };

                    return Some(LibMpvApi {
                        _lib: lib,
                        mpv_create,
                        mpv_initialize,
                        mpv_terminate_destroy,
                        mpv_set_option_string,
                        mpv_command_async,
                        mpv_set_property,
                        mpv_set_property_string,
                        mpv_get_property,
                        mpv_get_property_string,
                        mpv_free,
                        mpv_wait_event,
                        mpv_request_log_messages,
                        mpv_error_string,
                        mpv_render_context_create,
                        mpv_render_context_set_update_callback,
                        mpv_render_context_update,
                        mpv_render_context_render,
                        mpv_render_context_free,
                    });
                }
            }
            None
        })
        .as_ref()
}

pub fn is_libmpv_available() -> bool {
    load_libmpv().is_some()
}

pub fn install_hint() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "Install libmpv via Homebrew: `brew install mpv`"
    }
    #[cfg(target_os = "linux")]
    {
        "Install libmpv via your package manager (e.g. `sudo apt install libmpv2` or `pacman -S mpv`)"
    }
    #[cfg(target_os = "windows")]
    {
        "Place `libmpv-2.dll` next to `cinlum.exe` (or set CINLUM_LIBMPV_PATH)"
    }
}

struct RenderSignal {
    frame_dirty: AtomicBool,
    wake_lock: Mutex<bool>,
    wake_cv: Condvar,
}

impl RenderSignal {
    fn new(initial_dirty: bool) -> Self {
        Self {
            frame_dirty: AtomicBool::new(initial_dirty),
            wake_lock: Mutex::new(initial_dirty),
            wake_cv: Condvar::new(),
        }
    }

    fn notify(&self) {
        let mut woken = self.wake_lock.lock().unwrap_or_else(|e| e.into_inner());
        *woken = true;
        self.wake_cv.notify_one();
    }

    #[cfg(target_os = "macos")]
    fn wait(&self, timeout: Option<Duration>) {
        let mut woken = self.wake_lock.lock().unwrap_or_else(|e| e.into_inner());
        if *woken {
            *woken = false;
            return;
        }
        let mut guard = match timeout {
            Some(dur) => {
                self.wake_cv
                    .wait_timeout(woken, dur)
                    .unwrap_or_else(|e| e.into_inner())
                    .0
            }
            None => self.wake_cv.wait(woken).unwrap_or_else(|e| e.into_inner()),
        };
        *guard = false;
    }
}

unsafe extern "C" fn mpv_sw_update_cb(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    let signal = unsafe { &*(ctx as *const RenderSignal) };
    signal.frame_dirty.store(true, Ordering::Release);
    signal.notify();
}

#[derive(Clone, Debug, Default)]
pub struct MpvPlaybackStats {
    pub timeline_ms: Option<i64>,
    pub running: bool,
    pub current_time_ms: i64,
    pub duration_ms: i64,
    pub is_playing: bool,
    pub is_buffering: bool,
    pub eof_reached: bool,
    pub cache_duration_ms: i64,
    pub error: Option<String>,
    pub audio_passthrough_fallback: bool,
}

#[cfg(feature = "debug-bridge")]
static DEBUG_PLAYERS: Mutex<Vec<std::sync::Weak<MpvPlayer>>> = Mutex::new(Vec::new());

/// Cross-platform libmpv video/audio instance rendering BGRA frames directly for GPUI.
// IDs 0 and 1 belong to fire-and-forget commands and loadfile, respectively.
// Never reset the serial on reload: old replies can still be in the event queue.
#[derive(Default)]
struct SubtitleCommands {
    serial: u64,
    queued: Option<String>,
    waiting: Option<(u64, String)>,
    active: Option<String>,
    result: Option<bool>,
}

impl SubtitleCommands {
    fn replace(&mut self, url: Option<&str>) {
        self.queued = url.filter(|url| !url.is_empty()).map(str::to_owned);
        // Preserve completed and in-flight selections while another sub-add
        // is pending. A new file or a confirmed sid change resets both.
        if self.queued.is_none() {
            self.waiting = None;
            self.active = None;
        }
        self.result = None;
    }

    fn begin(&mut self) -> Option<(u64, String)> {
        if self.waiting.is_some() {
            return None;
        }
        let url = self.queued.take()?;
        self.serial = self.serial.wrapping_add(1).max(2);
        self.waiting = Some((self.serial, url.clone()));
        Some((self.serial, url))
    }

    fn finish(&mut self, serial: u64, select: impl FnOnce() -> bool) {
        if let Some((_, url)) = self.waiting.take_if(|(id, _)| *id == serial) {
            // Retire a superseded sub-add without changing sid. The event loop
            // submits the queued selection as soon as waiting is empty.
            if self.queued.is_some() {
                return;
            }
            let success = select();
            if success {
                self.active = Some(url);
            }
            self.result = Some(success);
        }
    }
}

#[test]
fn subtitle_replies_are_single_use_and_scoped_to_the_latest_selection() {
    let mut commands = SubtitleCommands::default();
    commands.replace(Some("confirmed.srt"));
    let confirmed = commands.begin().unwrap().0;
    commands.finish(confirmed, || true);
    commands.replace(Some("first.srt"));
    let first = commands.begin().unwrap().0;
    commands.replace(Some("second.srt"));
    assert!(commands.begin().is_none());
    commands.finish(first, || panic!("superseded request changed sid"));
    let second = commands.begin().unwrap().0;
    assert_eq!(commands.result, None);
    commands.finish(second, || false);
    commands.finish(second, || true);
    assert_eq!(commands.result.take(), Some(false));
    assert_eq!(commands.active.as_deref(), Some("confirmed.srt"));
    commands.replace(Some("third.srt"));
    let third = commands.begin().unwrap().0;
    commands.finish(third, || true);
    commands.replace(Some("fourth.srt")); // completed but not polled
    let fourth = commands.begin().unwrap().0;
    commands.finish(fourth, || false);
    assert_eq!(commands.active.as_deref(), Some("third.srt"));
    assert_eq!(commands.result.take(), Some(false));
    commands.replace(Some("pending.srt"));
    let pending = commands.begin().unwrap().0;
    commands.replace(None); // Off or embedded sid was applied while sub-add was opening.
    commands.finish(pending, || panic!("stale sidecar changed sid"));
    assert!(commands.waiting.is_none() && commands.active.is_none() && commands.result.is_none());
    commands.replace(Some("queued.srt"));
    commands.replace(None);
    assert!(commands.begin().is_none());
    commands.finish(first, || true);
    assert!(commands.active.is_none());
    assert_eq!(commands.result, None);
}

#[cfg(any(test, target_os = "macos"))]
fn frame_target(target: Option<i32>, dirty: &AtomicBool, redraw: &AtomicBool) -> Option<i32> {
    if target.is_none() {
        // A paused player may never receive another mpv update after a resize.
        redraw.store(true, Ordering::Release);
        dirty.store(true, Ordering::Release);
    }
    target
}

#[test]
fn failed_frame_target_rearms_paused_redraw_until_success() {
    let dirty = AtomicBool::new(false);
    let redraw = AtomicBool::new(false);
    assert_eq!(frame_target(None, &dirty, &redraw), None);
    assert!(dirty.swap(false, Ordering::AcqRel));
    assert!(redraw.swap(false, Ordering::AcqRel));
    assert_eq!(frame_target(Some(7), &dirty, &redraw), Some(7));
    assert!(!dirty.load(Ordering::Acquire) && !redraw.load(Ordering::Acquire));
}

#[test]
fn failed_paused_target_schedules_a_retry_without_another_callback() {
    let mut size = RenderSize::new(640, 360);
    let now = Instant::now();
    let dirty = AtomicBool::new(false);
    let redraw = AtomicBool::new(false);
    let pending = || redraw.load(Ordering::Acquire);
    assert_eq!(size.next_render_deadline(now, pending(), false), None);
    assert_eq!(frame_target(None, &dirty, &redraw), None);
    let retry = size
        .next_render_deadline(now, pending(), false)
        .expect("a paused target failure cannot wait indefinitely for an mpv callback");
    assert!(!retry.is_zero(), "persistent failure must not spin");
    assert!(!size.update((960, 540), true, now));
    let settled = now + RenderSize::SETTLE;
    assert_eq!(
        size.next_render_deadline(settled, pending(), false),
        Some(Duration::ZERO)
    );
    assert_eq!(size.next_render_deadline(settled, false, true), None);
    assert!(size.update((960, 540), true, settled));
    assert!(dirty.swap(false, Ordering::AcqRel));
    assert!(redraw.swap(false, Ordering::AcqRel));
    assert_eq!(frame_target(Some(7), &dirty, &redraw), Some(7));
    assert_eq!(size.next_render_deadline(settled, pending(), false), None);
}

struct RenderCore {
    #[cfg(target_os = "macos")]
    api: &'static LibMpvApi,
    #[cfg(target_os = "macos")]
    handle: *mut c_void,
    render_ctx: *mut c_void,
    signal: Box<RenderSignal>,
    redraw_requested: AtomicBool,
    render_lock: Mutex<()>,
    video_enabled: bool,
    stretch: AtomicBool,
    has_video_frame: AtomicBool,
    media_loading: AtomicBool,
    #[cfg(target_os = "macos")]
    gpu: Option<Mutex<crate::mpv_gl::GlTarget>>,
    #[cfg(target_os = "macos")]
    presenter: Mutex<Option<crate::mpv_surface::MacVideoPresenter>>,
    #[cfg(target_os = "macos")]
    ambient_enabled: AtomicBool,
    #[cfg(target_os = "macos")]
    ambient_rgba: AtomicU32,
    #[cfg(target_os = "macos")]
    shutdown: AtomicBool,
    render_size: Mutex<RenderSize>,
}

// SAFETY: `MpvPlayer::drop` joins the background render thread before freeing
// `render_ctx` and `handle`, so raw pointers stay valid for `RenderCore`'s use.
unsafe impl Send for RenderCore {}
unsafe impl Sync for RenderCore {}

#[cfg(target_os = "macos")]
impl RenderCore {
    fn get_double(&self, name: &str) -> Option<f64> {
        let cname = CString::new(name).ok()?;
        let mut val: c_double = 0.0;
        let res = unsafe {
            (self.api.mpv_get_property)(
                self.handle,
                cname.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut val as *mut c_double) as *mut c_void,
            )
        };
        if res >= 0 { Some(val) } else { None }
    }

    fn set_double(&self, name: &str, val: f64) {
        if let Ok(cname) = CString::new(name) {
            let mut v: c_double = val;
            unsafe {
                (self.api.mpv_set_property)(
                    self.handle,
                    cname.as_ptr(),
                    MPV_FORMAT_DOUBLE,
                    (&mut v as *mut c_double) as *mut c_void,
                );
            }
        }
    }

    fn render_iosurface_frame(
        &self,
        last_ambient: &mut Instant,
    ) -> Option<crate::mpv_gl::SharedIOSurface> {
        if self.media_loading.load(Ordering::Acquire)
            || !self.video_enabled
            || self.render_ctx.is_null()
        {
            return None;
        }
        if let Some((w, h)) = self
            .render_size
            .lock()
            .unwrap()
            .commit_if_settled(Instant::now())
        {
            if self.stretch.load(Ordering::Acquire) {
                self.set_double("video-aspect-override", w as f64 / h.max(1) as f64);
            }
            self.redraw_requested.store(true, Ordering::Release);
            self.signal.frame_dirty.store(true, Ordering::Release);
        }
        if !self.signal.frame_dirty.swap(false, Ordering::AcqRel)
            && !self.redraw_requested.load(Ordering::Acquire)
        {
            return None;
        }
        let _guard = self.render_lock.lock().ok()?;
        let gpu = self.gpu.as_ref()?;
        {
            gpu.lock().ok()?.make_current();
        }
        let flags = unsafe { (self.api.mpv_render_context_update)(self.render_ctx) };
        let has_frame = self.has_video_frame.load(Ordering::Acquire);
        let force_redraw = self.redraw_requested.swap(false, Ordering::AcqRel);
        if (flags & 1) == 0 && !force_redraw {
            return None;
        }
        if !has_frame && self.get_double("video-params/w").unwrap_or(0.0) <= 0.0 {
            return None;
        }
        let (w, h) = self.render_size.lock().unwrap().active;
        if w == 0 || h == 0 {
            return None;
        }

        #[repr(C)]
        struct Fbo {
            id: c_int,
            width: c_int,
            height: c_int,
            format: c_int,
        }
        let mut target = gpu.lock().ok()?;
        let (fbo_id, surface) = match target.surface_target(w, h) {
            Some(pair) => pair,
            None => {
                let _ = frame_target(None, &self.signal.frame_dirty, &self.redraw_requested);
                return None;
            }
        };
        let mut fbo = Fbo {
            id: fbo_id,
            width: w as i32,
            height: h as i32,
            format: 0,
        };
        // OpenGL row 0 maps directly to IOSurface row 0 (top of CALayer.contents),
        // so unflipped mpv FBO output displays right-side up with zero CPU copies.
        let mut flip: c_int = 0;
        let mut params = [
            MpvRenderParam {
                param_type: 3,
                data: (&mut fbo as *mut Fbo).cast(),
            },
            MpvRenderParam {
                param_type: 4,
                data: (&mut flip as *mut c_int).cast(),
            },
            MpvRenderParam {
                param_type: 0,
                data: std::ptr::null_mut(),
            },
        ];
        if unsafe { (self.api.mpv_render_context_render)(self.render_ctx, params.as_mut_ptr()) } < 0
        {
            return None;
        }
        target.commit_surface(surface.clone());
        if self.ambient_enabled.load(Ordering::Relaxed)
            && last_ambient.elapsed() >= Duration::from_millis(250)
        {
            *last_ambient = Instant::now();
            if let Some(color) = target
                .previous_surface()
                .and_then(|prev| prev.sample_ambient_rgba())
            {
                self.ambient_rgba.store(color, Ordering::Relaxed);
            }
        }
        self.has_video_frame.store(true, Ordering::Release);
        Some(surface)
    }

    fn run_render_loop(self: Arc<Self>) {
        let mut last_ambient = Instant::now() - Duration::from_secs(1);
        while !self.shutdown.load(Ordering::Acquire) {
            if let Some(surface) = self.render_iosurface_frame(&mut last_ambient)
                && let Ok(guard) = self.presenter.lock()
                && let Some(presenter) = guard.as_ref()
            {
                presenter.present(surface);
            }
            if self.shutdown.load(Ordering::Acquire) {
                break;
            }
            let timeout = self.render_size.lock().unwrap().next_render_deadline(
                Instant::now(),
                self.redraw_requested.load(Ordering::Acquire),
                self.media_loading.load(Ordering::Acquire),
            );
            self.signal.wait(timeout);
        }
    }
}

pub(crate) fn opaque_video_frame(w: u32, h: u32, mut buf: Vec<u8>) -> Option<Arc<RenderImage>> {
    // Some decoders emit alpha=0 for bgr0.
    for pixel in buf.as_chunks_mut::<4>().0 {
        pixel[3] = 255;
    }
    let img = RgbaImage::from_raw(w, h, buf)?;
    Some(Arc::new(RenderImage::new(smallvec![Frame::new(img)])))
}

pub struct MpvPlayer {
    api: &'static LibMpvApi,
    handle: *mut c_void,
    render: Arc<RenderCore>,
    #[cfg(target_os = "macos")]
    render_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    event_lock: Mutex<()>,
    awaiting_start: AtomicBool,
    audio_output_failed: AtomicBool,
    subtitles: Mutex<SubtitleCommands>,
    playback_error: Mutex<Option<String>>,
    normalization_enabled: AtomicBool,
    passthrough_enabled: AtomicBool,
}

// libmpv's client API is thread safe except for event consumption; event_lock
// keeps each event's borrowed payload alive until we finish reading it. Render
// API calls are independently serialized by render_lock, and Arc ownership
// prevents either native handle from being destroyed during an operation.
unsafe impl Send for MpvPlayer {}
unsafe impl Sync for MpvPlayer {}

// time-pos can temporarily reflect the requested target during a seek.
// Read it only between two settled observations, including on paused guests
// that have never run the progress-reporting clock.
#[cfg(any(test, feature = "debug-bridge"))]
fn settled_position_ms(
    mut seeking: impl FnMut() -> Option<bool>,
    position: impl FnOnce() -> Option<f64>,
) -> Option<i64> {
    if seeking()? {
        return None;
    }
    let seconds = position().filter(|value| value.is_finite())?;
    if seeking()? {
        return None;
    }
    Some((seconds * 1000.0).max(0.0) as i64)
}

#[test]
fn diagnostic_position_waits_for_a_settled_native_clock() {
    // An ignored command leaves mpv at its original position, regardless
    // of the UI immediately showing a target ten seconds ahead.
    let paused = || Some(1.25);
    assert_eq!(settled_position_ms(|| Some(false), paused), Some(1250));
    assert_eq!(settled_position_ms(|| Some(true), || Some(11.25)), None);
    let mut during_read = [false, true].into_iter();
    assert_eq!(
        settled_position_ms(|| during_read.next(), || Some(11.25)),
        None
    );
    assert_eq!(settled_position_ms(|| None, paused), None);
    assert_eq!(settled_position_ms(|| Some(false), || None), None);
    assert_eq!(settled_position_ms(|| Some(false), paused), Some(1250));
    assert_eq!(
        settled_position_ms(|| Some(false), || Some(11.25)),
        Some(11250)
    );
}

impl MpvPlayer {
    pub fn start_video(
        session: &PlaybackSessionInfo,
        settings: &AppSettings,
        initial_audio_ordinal: Option<usize>,
        initial_sub_ordinal: Option<usize>,
        external_sub_url: Option<&str>,
        start_paused: bool,
    ) -> anyhow::Result<Arc<Self>> {
        let api =
            load_libmpv().ok_or_else(|| anyhow::anyhow!("libmpv not found. {}", install_hint()))?;
        let handle = create_player_handle(api)?;

        let set_opt = |k: &str, v: &str| {
            if let (Ok(ck), Ok(cv)) = (CString::new(k), CString::new(v)) {
                unsafe {
                    (api.mpv_set_option_string)(handle, ck.as_ptr(), cv.as_ptr());
                }
            }
        };

        // Native test fixtures must not inherit personal mpv configuration.
        #[cfg(test)]
        set_opt("config", "no");
        set_opt("vo", "libmpv");
        if start_paused {
            set_opt("pause", "yes");
        }
        set_opt(
            "hwdec",
            if settings.hardware_decoding {
                "auto-copy"
            } else {
                "no"
            },
        );
        set_opt("hwdec-codecs", "all");
        set_opt("tone-mapping", "bt.2446a");
        set_opt("hdr-compute-peak", "auto");
        set_opt("keep-open", "yes");
        set_opt("idle", "yes");
        set_opt("sub-auto", "fuzzy");
        set_opt("sub-ass", "yes");
        set_opt("embeddedfonts", "yes");
        set_opt("sub-font-size", &settings.subtitle_font_size.to_string());
        set_opt("sub-color", &settings.subtitle_color_hex);
        set_opt("sub-back-color", &subtitle_background(settings));
        set_opt("ytdl", "no");
        set_opt("terminal", "no");
        // GPUI owns the clipboard. mpv's unused native clipboard backend can
        // retain platform objects for each player, so never initialize it here.
        set_opt("clipboard-backends", "");
        // Configure defaults before loading media so playback starts at the saved
        // volume and speed, without a brief burst at the player's built-in values.
        let defaults = settings.playback_defaults.normalized();
        for (property, value) in [
            ("volume", defaults.volume * 100.0),
            ("speed", defaults.speed),
            ("audio-delay", defaults.audio_delay_ms as f64 / 1000.0),
            ("sub-delay", defaults.subtitle_delay_ms as f64 / 1000.0),
            ("sub-pos", defaults.subtitle_position as f64),
            ("brightness", defaults.brightness),
            ("contrast", defaults.contrast),
            ("saturation", defaults.saturation),
            ("gamma", defaults.gamma),
            (
                "panscan",
                if defaults.fit == cinlum_core::VideoFit::Fill {
                    1.0
                } else {
                    0.0
                },
            ),
        ] {
            set_opt(property, &value.to_string());
        }

        if let Some(aid) = initial_audio_ordinal {
            set_opt("aid", &(aid + 1).to_string());
        }
        if let Some(sid) = initial_sub_ordinal {
            set_opt("sid", &(sid + 1).to_string());
        } else if external_sub_url.is_none() {
            set_opt("sid", "no");
        }

        if settings.loudness_normalization {
            set_opt("af", NORMALIZATION);
        }
        set_opt("audio-spdif", passthrough_codecs(settings));
        apply_playback_options(set_opt, session, settings);

        let err = unsafe { (api.mpv_initialize)(handle) };
        if err < 0 {
            unsafe { (api.mpv_terminate_destroy)(handle) };
            anyhow::bail!("mpv_initialize failed with code {err}");
        }
        if settings.audio_passthrough {
            unsafe {
                (api.mpv_request_log_messages)(handle, c"error".as_ptr());
            }
        }

        #[cfg(target_os = "macos")]
        let mut gpu = crate::mpv_gl::GlTarget::new();
        let mut render_ctx: *mut c_void = std::ptr::null_mut();
        #[cfg(target_os = "macos")]
        if gpu.is_some() {
            #[repr(C)]
            struct GlInit {
                get_proc: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
                ctx: *mut c_void,
            }
            let mut init = GlInit {
                get_proc: crate::mpv_gl::get_proc_address,
                ctx: std::ptr::null_mut(),
            };
            let api_type = CString::new("opengl").unwrap();
            let mut params = [
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_API_TYPE,
                    data: api_type.as_ptr() as *mut c_void,
                },
                MpvRenderParam {
                    param_type: 2,
                    data: (&mut init as *mut GlInit).cast(),
                },
                MpvRenderParam {
                    param_type: 0,
                    data: std::ptr::null_mut(),
                },
            ];
            let error = unsafe {
                (api.mpv_render_context_create)(&mut render_ctx, handle, params.as_mut_ptr())
            };
            if error < 0 {
                gpu = None;
                render_ctx = std::ptr::null_mut();
            }
        }
        if render_ctx.is_null() {
            let api_type = CString::new("sw").unwrap();
            let mut params = [
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_API_TYPE,
                    data: api_type.as_ptr() as *mut c_void,
                },
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_INVALID,
                    data: std::ptr::null_mut(),
                },
            ];
            let error = unsafe {
                (api.mpv_render_context_create)(&mut render_ctx, handle, params.as_mut_ptr())
            };
            if error < 0 || render_ctx.is_null() {
                unsafe { (api.mpv_terminate_destroy)(handle) };
                anyhow::bail!("Couldn't initialize the video renderer ({error})");
            }
        }

        let signal = Box::new(RenderSignal::new(true));
        let signal_ptr = (&*signal) as *const RenderSignal as *mut c_void;
        unsafe {
            (api.mpv_render_context_set_update_callback)(
                render_ctx,
                Some(mpv_sw_update_cb),
                signal_ptr,
            );
        }

        let render = Arc::new(RenderCore {
            #[cfg(target_os = "macos")]
            api,
            #[cfg(target_os = "macos")]
            handle,
            render_ctx,
            signal,
            redraw_requested: AtomicBool::new(false),
            render_lock: Mutex::new(()),
            video_enabled: true,
            stretch: AtomicBool::new(false),
            has_video_frame: AtomicBool::new(false),
            media_loading: AtomicBool::new(true),
            #[cfg(target_os = "macos")]
            gpu: gpu.map(Mutex::new),
            #[cfg(target_os = "macos")]
            presenter: Mutex::new(None),
            #[cfg(target_os = "macos")]
            ambient_enabled: AtomicBool::new(settings.ambient_lighting),
            #[cfg(target_os = "macos")]
            ambient_rgba: AtomicU32::new(0),
            #[cfg(target_os = "macos")]
            shutdown: AtomicBool::new(false),
            render_size: Mutex::new(RenderSize::new(1280, 720)),
        });

        let player = Arc::new(Self {
            api,
            handle,
            render,
            #[cfg(target_os = "macos")]
            render_thread: Mutex::new(None),
            event_lock: Mutex::new(()),
            awaiting_start: AtomicBool::new(true),
            audio_output_failed: AtomicBool::new(false),
            subtitles: Mutex::default(),
            playback_error: Mutex::new(None),
            normalization_enabled: AtomicBool::new(settings.loudness_normalization),
            passthrough_enabled: AtomicBool::new(settings.audio_passthrough),
        });

        #[cfg(feature = "debug-bridge")]
        DEBUG_PLAYERS.lock().unwrap().push(Arc::downgrade(&player));
        if settings.hardware_decoding && player.supports_shaders() {
            player.set_string("hwdec", "auto-safe");
        }
        player.subtitles.lock().unwrap().replace(external_sub_url);
        player.try_command(&["loadfile", &session.stream_url, "replace"])?;
        Ok(player)
    }

    fn submit_queued_subtitle(&self) {
        let mut commands = self.subtitles.lock().unwrap();
        if let Some((reply, url)) = commands.begin()
            && self
                // Opening a track is asynchronous. Only its still-current reply
                // may select it, under the same event lock as explicit sid changes.
                .command_with_reply(
                    &["sub-add", &url, "auto", &format!("Cinlum {reply}")],
                    reply,
                )
                .is_err()
        {
            commands.finish(reply, || false);
        }
    }

    fn select_added_subtitle(&self, reply: u64) -> bool {
        let title = format!("Cinlum {reply}");
        let count = self
            .get_string("track-list/count")
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or_default();
        (0..count).rev().any(|i| {
            let path = format!("track-list/{i}");
            self.get_string(&format!("{path}/title")).as_ref() == Some(&title)
                && self.get_flag(&format!("{path}/external")) == Some(true)
                && self.get_string(&format!("{path}/type")).as_deref() == Some("sub")
                && self
                    .get_string(&format!("{path}/id"))
                    .is_some_and(|id| self.try_set_string("sid", &id).is_ok())
        })
    }

    pub fn take_subtitle_result(&self) -> Option<bool> {
        self.subtitles.lock().unwrap().result.take()
    }

    pub fn active_external_subtitle(&self) -> Option<String> {
        self.subtitles.lock().unwrap().active.clone()
    }

    pub fn select_subtitle_track(
        &self,
        ordinal: Option<usize>,
        external_url: Option<&str>,
    ) -> anyhow::Result<()> {
        let _events = self.event_lock.lock().unwrap_or_else(|e| e.into_inner());
        if external_url.is_some() {
            self.subtitles.lock().unwrap().replace(external_url);
            if !self.is_loading() {
                self.submit_queued_subtitle();
            }
            Ok(())
        } else {
            self.try_set_string(
                "sid",
                &ordinal
                    .map(|n| (n + 1).to_string())
                    .unwrap_or_else(|| "no".into()),
            )?;
            self.subtitles.lock().unwrap().replace(None);
            Ok(())
        }
    }

    #[cfg(feature = "debug-bridge")]
    pub fn confirmed_position_ms(&self) -> Option<i64> {
        if self.is_loading() || self.playback_error.lock().ok()?.is_some() {
            return None;
        }
        settled_position_ms(|| self.get_flag("seeking"), || self.get_double("time-pos"))
    }

    pub fn is_loading(&self) -> bool {
        self.render.media_loading.load(Ordering::Acquire)
    }

    pub fn has_video_frame(&self) -> bool {
        self.render.has_video_frame.load(Ordering::Acquire)
    }

    pub fn uses_native_surface(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.render.gpu.is_some()
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    #[cfg(target_os = "macos")]
    pub fn set_ambient_lighting(&self, enabled: bool) {
        self.render
            .ambient_enabled
            .store(enabled, Ordering::Relaxed);
    }

    #[cfg(target_os = "macos")]
    pub fn ambient_color_rgba(&self) -> Option<u32> {
        let val = self.render.ambient_rgba.load(Ordering::Relaxed);
        (val != 0).then_some(val)
    }

    #[cfg(target_os = "macos")]
    pub fn latest_surface(&self) -> Option<crate::mpv_gl::SharedIOSurface> {
        self.render
            .presenter
            .lock()
            .ok()?
            .as_ref()
            .and_then(|p| p.latest_surface())
    }

    #[cfg(target_os = "macos")]
    pub fn screenshot_frame(&self, cpu: Option<Arc<RenderImage>>) -> Option<Arc<RenderImage>> {
        // Keep the renderer from recycling the selected ring slot until its pixels are copied.
        let _guard = self.render.render_lock.lock().ok()?;
        let presenter = self.render.presenter.lock().ok()?;
        match presenter.as_ref() {
            Some(presenter) => presenter.latest_surface()?.screenshot_frame(),
            None => cpu,
        }
    }

    /// Attaches a macOS Core Animation presenter and starts the dedicated background
    /// render thread so frames bypass main-thread `glReadPixels` and `MetalAtlas` uploads.
    #[cfg(target_os = "macos")]
    pub fn set_surface_presenter(&self, presenter: Option<crate::mpv_surface::MacVideoPresenter>) {
        if self.render.gpu.is_none() || self.render.render_ctx.is_null() {
            return;
        }
        let attach = presenter.is_some();
        if let Ok(mut slot) = self.render.presenter.lock() {
            *slot = presenter;
        }
        if attach {
            let mut thread_slot = self.render_thread.lock().unwrap();
            if thread_slot.is_none() {
                let core = Arc::clone(&self.render);
                *thread_slot = std::thread::Builder::new()
                    .name("cinlum-mpv-render".into())
                    .spawn(move || core.run_render_loop())
                    .ok();
            }
            drop(thread_slot);
            self.invalidate_frame();
        }
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn render_next_iosurface_for_test(&self) -> Option<crate::mpv_gl::SharedIOSurface> {
        let mut last_ambient = Instant::now() - Duration::from_secs(1);
        self.render.render_iosurface_frame(&mut last_ambient)
    }

    /// One in-flight open per handle. A superseding request uses another
    /// handle so the old FILE_LOADED cannot consume its subtitle selection.
    pub fn load_video(
        &self,
        session: &PlaybackSessionInfo,
        settings: &AppSettings,
        audio: Option<usize>,
        subtitle: Option<usize>,
        external_subtitle: Option<&str>,
        start_paused: bool,
    ) -> anyhow::Result<()> {
        let _events = self.event_lock.lock().unwrap_or_else(|e| e.into_inner());
        anyhow::ensure!(!self.is_loading(), "Previous file is still loading");
        self.try_set_string("audio-spdif", passthrough_codecs(settings))?;
        self.set_normalization(settings.loudness_normalization);
        self.passthrough_enabled
            .store(settings.audio_passthrough, Ordering::Release);
        self.audio_output_failed.store(false, Ordering::Release);
        if settings.audio_passthrough {
            unsafe {
                (self.api.mpv_request_log_messages)(self.handle, c"error".as_ptr());
            }
        }
        *self.playback_error.lock().unwrap() = None;
        self.set_string("start", "0");
        self.set_string(
            "aid",
            &audio
                .map(|n| (n + 1).to_string())
                .unwrap_or_else(|| "auto".into()),
        );
        self.set_string(
            "sid",
            &subtitle
                .map(|n| (n + 1).to_string())
                .unwrap_or_else(|| "no".into()),
        );
        apply_playback_options(|key, value| self.set_string(key, value), session, settings);
        self.awaiting_start.store(true, Ordering::Release);
        self.render.media_loading.store(true, Ordering::Release);
        {
            let mut subtitles = self.subtitles.lock().unwrap();
            subtitles.replace(None);
            subtitles.replace(external_subtitle);
        }
        self.render.has_video_frame.store(false, Ordering::Release);
        #[cfg(target_os = "macos")]
        {
            self.render.ambient_rgba.store(0, Ordering::Relaxed);
            if let Ok(guard) = self.render.presenter.lock()
                && let Some(presenter) = guard.as_ref()
            {
                presenter.clear();
            }
        }
        // The UI applies the latest controls at activation, after FILE_LOADED.
        if start_paused {
            self.set_flag("pause", true);
        }
        if let Err(error) = self.try_command(&["loadfile", &session.stream_url, "replace"]) {
            self.render.media_loading.store(false, Ordering::Release);
            return Err(error);
        }
        if !start_paused {
            self.set_flag("pause", false);
        }
        Ok(())
    }

    /// Silence immediately, even when another task still holds an Arc to this player.
    /// Resource destruction may wait for CoreAudio on a background thread.
    pub fn stop_immediately(&self) {
        self.set_flag("mute", true);
        self.set_flag("pause", true);
        self.command(&["stop"]);
    }

    #[cfg(feature = "debug-bridge")]
    pub fn debug_players() -> serde_json::Value {
        let players: Vec<_> = {
            let mut registry = DEBUG_PLAYERS.lock().unwrap();
            registry.retain(|p| p.strong_count() > 0);
            registry.iter().filter_map(|p| p.upgrade()).collect()
        };
        serde_json::json!({"live":players.len(), "unpaused_unmuted":players.iter().filter(|p|
            p.get_flag("pause")==Some(false) && p.get_flag("mute")==Some(false)).count()})
    }

    pub fn start_audio(
        session: &PlaybackSessionInfo,
        settings: &AppSettings,
    ) -> anyhow::Result<Arc<Self>> {
        let api =
            load_libmpv().ok_or_else(|| anyhow::anyhow!("libmpv not found. {}", install_hint()))?;
        let handle = create_player_handle(api)?;

        let set_opt = |k: &str, v: &str| {
            if let (Ok(ck), Ok(cv)) = (CString::new(k), CString::new(v)) {
                unsafe {
                    (api.mpv_set_option_string)(handle, ck.as_ptr(), cv.as_ptr());
                }
            }
        };
        // A null sink keeps the playback clock active without runner audio hardware.
        #[cfg(test)]
        {
            set_opt("config", "no");
            set_opt("ao", "null");
        }
        set_opt("vid", "no");
        set_opt("vo", "null");
        set_opt("keep-open", "yes");
        set_opt("idle", "yes");
        set_opt("ytdl", "no");
        set_opt("terminal", "no");
        set_opt("clipboard-backends", "");
        if settings.loudness_normalization {
            set_opt("af", NORMALIZATION);
        }
        set_opt("audio-spdif", passthrough_codecs(settings));
        apply_playback_options(set_opt, session, settings);

        let err = unsafe { (api.mpv_initialize)(handle) };
        if err < 0 {
            unsafe { (api.mpv_terminate_destroy)(handle) };
            anyhow::bail!("mpv_initialize(audio) failed with code {err}");
        }
        if settings.audio_passthrough {
            unsafe {
                (api.mpv_request_log_messages)(handle, c"error".as_ptr());
            }
        }

        let render = Arc::new(RenderCore {
            #[cfg(target_os = "macos")]
            api,
            #[cfg(target_os = "macos")]
            handle,
            render_ctx: std::ptr::null_mut(),
            signal: Box::new(RenderSignal::new(false)),
            redraw_requested: AtomicBool::new(false),
            render_lock: Mutex::new(()),
            video_enabled: false,
            stretch: AtomicBool::new(false),
            has_video_frame: AtomicBool::new(false),
            media_loading: AtomicBool::new(true),
            #[cfg(target_os = "macos")]
            gpu: None,
            #[cfg(target_os = "macos")]
            presenter: Mutex::new(None),
            #[cfg(target_os = "macos")]
            ambient_enabled: AtomicBool::new(false),
            #[cfg(target_os = "macos")]
            ambient_rgba: AtomicU32::new(0),
            #[cfg(target_os = "macos")]
            shutdown: AtomicBool::new(false),
            render_size: Mutex::new(RenderSize::new(0, 0)),
        });
        let player = Arc::new(Self {
            api,
            handle,
            render,
            #[cfg(target_os = "macos")]
            render_thread: Mutex::new(None),
            event_lock: Mutex::new(()),
            awaiting_start: AtomicBool::new(true),
            audio_output_failed: AtomicBool::new(false),
            subtitles: Mutex::default(),
            playback_error: Mutex::new(None),
            normalization_enabled: AtomicBool::new(settings.loudness_normalization),
            passthrough_enabled: AtomicBool::new(settings.audio_passthrough),
        });
        #[cfg(feature = "debug-bridge")]
        DEBUG_PLAYERS.lock().unwrap().push(Arc::downgrade(&player));
        player.try_command(&["loadfile", &session.stream_url, "replace"])?;
        Ok(player)
    }

    pub fn set_render_size(&self, w: u32, h: u32) {
        self.set_render_size_at(w, h, Instant::now());
    }

    fn set_render_size_at(&self, w: u32, h: u32, now: Instant) {
        let clamped_w = w.clamp(320, if self.supports_shaders() { 3840 } else { 1920 }) & !1;
        let clamped_h = h.clamp(180, if self.supports_shaders() { 2160 } else { 1080 }) & !1;
        let (changed, has_pending) = {
            let mut size = self.render.render_size.lock().unwrap();
            let changed = size.update(
                (clamped_w, clamped_h),
                self.render.has_video_frame.load(Ordering::Acquire),
                now,
            );
            (changed, size.pending.is_some())
        };
        if changed {
            if self.render.stretch.load(Ordering::Acquire) {
                self.set_double("video-aspect-override", clamped_w as f64 / clamped_h as f64);
            }
            self.invalidate_frame();
        } else if has_pending {
            // Wake the render thread so its settle timer arms for paused resizes.
            self.render.signal.notify();
        }
    }

    // Set both properties together: Fit must undo a previous Stretch or Fill
    // before the renderer produces the next (possibly paused) thumbnail frame.
    pub fn set_video_fit(&self, fit: cinlum_core::VideoFit, thumbnail: bool) {
        use cinlum_core::VideoFit;
        let mode = if thumbnail { VideoFit::Fit } else { fit };
        self.set_double("panscan", if mode == VideoFit::Fill { 1.0 } else { 0.0 });
        self.set_stretch(mode == VideoFit::Stretch);
    }

    fn set_stretch(&self, enabled: bool) {
        self.render.stretch.store(enabled, Ordering::Release);
        let aspect = if enabled {
            let (w, h) = self.render.render_size.lock().unwrap().active;
            w as f64 / h.max(1) as f64
        } else {
            -1.0
        };
        self.set_double("video-aspect-override", aspect);
        self.invalidate_frame();
    }

    /// If mpv has produced a new video frame, render it directly into a BGRA `RenderImage` for GPUI.
    pub fn render_next_frame(&self) -> Option<Arc<RenderImage>> {
        if self.render.media_loading.load(Ordering::Acquire)
            || !self.render.video_enabled
            || self.render.render_ctx.is_null()
        {
            return None;
        }
        if !self.render.signal.frame_dirty.swap(false, Ordering::AcqRel) {
            return None;
        }
        let _guard = self.render.render_lock.lock().ok()?;
        #[cfg(target_os = "macos")]
        if let Some(gpu) = &self.render.gpu {
            gpu.lock().ok()?.make_current();
        }
        let flags = unsafe { (self.api.mpv_render_context_update)(self.render.render_ctx) };
        let has_frame = self.render.has_video_frame.load(Ordering::Acquire);
        let force_redraw = self.render.redraw_requested.swap(false, Ordering::AcqRel);
        // Update callbacks also announce non-frame work. Avoid allocating and
        // reading a full GPU frame unless mpv has pixels or the viewport changed.
        if (flags & 1) == 0 && !force_redraw {
            return None;
        }
        if !has_frame && self.get_double("video-params/w").unwrap_or(0.0) <= 0.0 {
            return None;
        }

        let (w, h) = self.render.render_size.lock().unwrap().active;
        if w == 0 || h == 0 {
            return None;
        }
        let allocate = || vec![0u8; (w as usize) * (h as usize) * 4];
        let software_frame = || {
            let mut buf = allocate();
            self.render_software(w, h, &mut buf)?;
            Some(buf)
        };
        #[cfg(target_os = "macos")]
        let buf = if let Some(gpu) = &self.render.gpu {
            #[repr(C)]
            struct Fbo {
                id: c_int,
                width: c_int,
                height: c_int,
                format: c_int,
            }
            let mut target = gpu.lock().ok()?;
            let mut fbo = Fbo {
                id: frame_target(
                    target.target(w, h),
                    &self.render.signal.frame_dirty,
                    &self.render.redraw_requested,
                )?,
                width: w as i32,
                height: h as i32,
                format: 0,
            };
            // Readback begins at the framebuffer's bottom row. mpv's unflipped
            // FBO output therefore maps directly to GPUI's top-down image buffer.
            let mut flip: c_int = 0;
            let mut params = [
                MpvRenderParam {
                    param_type: 3,
                    data: (&mut fbo as *mut Fbo).cast(),
                },
                MpvRenderParam {
                    param_type: 4,
                    data: (&mut flip as *mut c_int).cast(),
                },
                MpvRenderParam {
                    param_type: 0,
                    data: std::ptr::null_mut(),
                },
            ];
            if unsafe {
                (self.api.mpv_render_context_render)(self.render.render_ctx, params.as_mut_ptr())
            } < 0
            {
                return None;
            }
            let mut buf = allocate();
            target.read(&mut buf).ok()?;
            buf
        } else {
            software_frame()?
        };
        #[cfg(not(target_os = "macos"))]
        let buf = software_frame()?;

        self.render.has_video_frame.store(true, Ordering::Release);
        opaque_video_frame(w, h, buf)
    }

    fn render_software(&self, w: u32, h: u32, buf: &mut [u8]) -> Option<()> {
        let stride = (w as usize) * 4;
        let mut size_arr: [c_int; 2] = [w as c_int, h as c_int];
        let fmt = c"bgra";
        let mut stride_val: usize = stride;

        let mut params = [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_SIZE,
                data: size_arr.as_mut_ptr() as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_FORMAT,
                data: fmt.as_ptr() as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_STRIDE,
                data: (&mut stride_val as *mut usize) as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_POINTER,
                data: buf.as_mut_ptr() as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_INVALID,
                data: std::ptr::null_mut(),
            },
        ];

        let res = unsafe {
            (self.api.mpv_render_context_render)(self.render.render_ctx, params.as_mut_ptr())
        };
        if res < 0 {
            return None;
        }

        Some(())
    }

    pub fn supports_shaders(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.render.gpu.is_some()
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }
    pub fn supports_shader_preset(&self, preset: &str) -> bool {
        Self::preset_available(self.supports_shaders(), preset)
    }

    pub fn preset_available(gpu: bool, preset: &str) -> bool {
        // The only GPU target is CGL (OpenGL 4.1), without compute shaders.
        gpu && preset != "nvscaler"
    }

    pub fn set_shader_paths(&self, paths: &[String]) -> anyhow::Result<()> {
        let strings = paths
            .iter()
            .map(|path| CString::new(path.as_str()))
            .collect::<Result<Vec<_>, _>>()?;
        let mut nodes: Vec<_> = strings
            .iter()
            .map(|path| MpvNode {
                format: MPV_FORMAT_STRING,
                value: MpvNodeValue {
                    string: path.as_ptr(),
                },
            })
            .collect();
        let mut list = MpvNodeList {
            num: nodes.len().try_into()?,
            values: nodes.as_mut_ptr(),
            keys: std::ptr::null_mut(),
        };
        let mut node = MpvNode {
            format: MPV_FORMAT_NODE_ARRAY,
            value: MpvNodeValue { list: &mut list },
        };
        // mpv_set_property copies its input synchronously. All nodes and C strings
        // live through the call, including paths with platform list separators.
        let error = unsafe {
            (self.api.mpv_set_property)(
                self.handle,
                c"glsl-shaders".as_ptr(),
                MPV_FORMAT_NODE,
                (&mut node as *mut MpvNode).cast(),
            )
        };
        anyhow::ensure!(error >= 0, "Could not apply shaders ({error})");
        Ok(())
    }

    pub fn invalidate_frame(&self) {
        self.render.redraw_requested.store(true, Ordering::Release);
        self.render
            .signal
            .frame_dirty
            .store(true, Ordering::Release);
        self.render.signal.notify();
    }

    pub fn update_playback_options(&self, old: &AppSettings, new: &AppSettings, video: bool) {
        if old.cache_ahead != new.cache_ahead {
            apply_cache_target(|key, value| self.set_string(key, value), new);
        }
        if old.cache_behind != new.cache_behind {
            self.set_string("demuxer-max-back-bytes", &rewind_limit(new));
        }
        if old.audio_channel_limit != new.audio_channel_limit {
            self.set_string("audio-channels", audio_channels(new));
        }
        if old.audio_passthrough != new.audio_passthrough {
            if new.audio_passthrough {
                unsafe {
                    (self.api.mpv_request_log_messages)(self.handle, c"error".as_ptr());
                }
            }
            self.audio_output_failed.store(false, Ordering::Release);
            self.passthrough_enabled
                .store(new.audio_passthrough, Ordering::Release);
            self.set_string("audio-spdif", passthrough_codecs(new));
        }
        if old.loudness_normalization != new.loudness_normalization {
            self.set_normalization(new.loudness_normalization);
        }
        if !video {
            return;
        }
        if old.hardware_decoding != new.hardware_decoding {
            self.set_string(
                "hwdec",
                if !new.hardware_decoding {
                    "no"
                } else if self.supports_shaders() {
                    "auto-safe"
                } else {
                    "auto-copy"
                },
            );
        }
        if old.subtitle_font_size != new.subtitle_font_size {
            self.set_double("sub-font-size", new.subtitle_font_size as f64);
        }
        if old.subtitle_color_hex != new.subtitle_color_hex {
            self.set_string("sub-color", &new.subtitle_color_hex);
        }
        if old.subtitle_bg_opacity != new.subtitle_bg_opacity {
            self.set_string("sub-back-color", &subtitle_background(new));
        }
        let a = old.playback_defaults.normalized();
        let b = new.playback_defaults.normalized();
        for (key, before, after) in [
            ("brightness", a.brightness, b.brightness),
            ("contrast", a.contrast, b.contrast),
            ("saturation", a.saturation, b.saturation),
            ("gamma", a.gamma, b.gamma),
        ] {
            if before != after {
                self.set_double(key, after);
            }
        }
        self.invalidate_frame();
    }

    pub fn set_normalization(&self, enabled: bool) {
        if enabled == self.normalization_enabled.load(Ordering::Acquire) {
            return;
        }
        let args = if enabled {
            ["af", "add", NORMALIZATION]
        } else {
            ["af", "remove", "@cinlum-normalize"]
        };
        if self.try_command(&args).is_ok() {
            self.normalization_enabled.store(enabled, Ordering::Release);
        }
    }

    pub fn command(&self, args: &[&str]) {
        let _ = self.try_command(args);
    }

    pub(crate) fn try_command(&self, args: &[&str]) -> anyhow::Result<()> {
        self.command_with_reply(args, u64::from(args.first() == Some(&"loadfile")))
    }

    fn command_with_reply(&self, args: &[&str], reply: u64) -> anyhow::Result<()> {
        let strings = args
            .iter()
            .map(|s| CString::new(*s))
            .collect::<Result<Vec<_>, _>>()?;
        let mut pointers: Vec<_> = strings.iter().map(|s| s.as_ptr()).collect();
        pointers.push(std::ptr::null());
        let error = unsafe { (self.api.mpv_command_async)(self.handle, reply, pointers.as_ptr()) };
        anyhow::ensure!(error >= 0, "mpv rejected media command ({error})");
        Ok(())
    }

    pub fn set_flag(&self, name: &str, value: bool) {
        if let Ok(cname) = CString::new(name) {
            let mut v: c_int = if value { 1 } else { 0 };
            unsafe {
                (self.api.mpv_set_property)(
                    self.handle,
                    cname.as_ptr(),
                    MPV_FORMAT_FLAG,
                    (&mut v as *mut c_int) as *mut c_void,
                );
            }
        }
    }

    pub fn set_double(&self, name: &str, value: f64) {
        if let Ok(cname) = CString::new(name) {
            let mut v: c_double = value;
            unsafe {
                (self.api.mpv_set_property)(
                    self.handle,
                    cname.as_ptr(),
                    MPV_FORMAT_DOUBLE,
                    (&mut v as *mut c_double) as *mut c_void,
                );
            }
        }
    }

    pub fn try_set_string(&self, name: &str, value: &str) -> anyhow::Result<()> {
        let name_c = CString::new(name)?;
        let value_c = CString::new(value)?;
        let error = unsafe {
            (self.api.mpv_set_property_string)(self.handle, name_c.as_ptr(), value_c.as_ptr())
        };
        if error < 0 {
            anyhow::bail!("Could not apply {name} ({error})");
        }
        Ok(())
    }

    pub fn set_string(&self, name: &str, value: &str) {
        if let (Ok(cname), Ok(cval)) = (CString::new(name), CString::new(value)) {
            unsafe {
                (self.api.mpv_set_property_string)(self.handle, cname.as_ptr(), cval.as_ptr());
            }
        }
    }

    pub fn get_double(&self, name: &str) -> Option<f64> {
        let cname = CString::new(name).ok()?;
        let mut v: c_double = 0.0;
        let err = unsafe {
            (self.api.mpv_get_property)(
                self.handle,
                cname.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut v as *mut c_double) as *mut c_void,
            )
        };
        if err >= 0 && v.is_finite() {
            Some(v)
        } else {
            None
        }
    }

    pub fn get_flag(&self, name: &str) -> Option<bool> {
        let cname = CString::new(name).ok()?;
        let mut v: c_int = 0;
        let err = unsafe {
            (self.api.mpv_get_property)(
                self.handle,
                cname.as_ptr(),
                MPV_FORMAT_FLAG,
                (&mut v as *mut c_int) as *mut c_void,
            )
        };
        if err >= 0 { Some(v != 0) } else { None }
    }

    pub fn get_string(&self, name: &str) -> Option<String> {
        let cname = CString::new(name).ok()?;
        let ptr = unsafe { (self.api.mpv_get_property_string)(self.handle, cname.as_ptr()) };
        if ptr.is_null() {
            return None;
        }
        let s = unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() };
        unsafe { (self.api.mpv_free)(ptr as *mut c_void) };
        Some(s)
    }

    pub fn poll_stats(&self) -> MpvPlaybackStats {
        let _events = self
            .event_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());

        // Drain client events so a failed load produces a recoverable player error
        // instead of an endless "Starting stream" screen.
        for _ in 0..64 {
            let event = unsafe { (self.api.mpv_wait_event)(self.handle, 0.0).as_ref() };
            let Some(event) = event else {
                break;
            };
            if event.id == 0 {
                break;
            }
            if event.id == 5 && event.reply == 1 && event.error < 0 {
                self.render.media_loading.store(false, Ordering::Release);
                *self.playback_error.lock().unwrap() = Some("Could not start media".into());
            }
            // libmpv orders the outgoing END_FILE before the next START_FILE.
            // Ignore its errors and logs, including those queued after loadfile.
            if event.id == 6 {
                self.awaiting_start.store(false, Ordering::Release);
            }
            if self.awaiting_start.load(Ordering::Acquire) {
                continue;
            }
            if event.id == 8 {
                self.render.media_loading.store(false, Ordering::Release);
                self.render
                    .signal
                    .frame_dirty
                    .store(true, Ordering::Release);
                self.render.signal.notify();
                // sub-add requires a loaded file; issuing it immediately after loadfile races the demuxer.
                self.submit_queued_subtitle();
            }
            if event.id == 5 && event.reply >= 2 {
                self.subtitles.lock().unwrap().finish(event.reply, || {
                    event.error >= 0 && self.select_added_subtitle(event.reply)
                });
                if !self.is_loading() {
                    self.submit_queued_subtitle();
                }
            }
            if event.id == 2 && !event.data.is_null() {
                let message = unsafe { &*event.data.cast::<MpvLogMessage>() };
                if !message.prefix.is_null() {
                    let prefix = unsafe { CStr::from_ptr(message.prefix) }.to_string_lossy();
                    if is_audio_output_error(&prefix) {
                        self.audio_output_failed.store(true, Ordering::Release);
                    }
                }
            }
            if event.id == 7 && !event.data.is_null() {
                let end = unsafe { &*event.data.cast::<MpvEndFile>() };
                if end.reason == 4 {
                    self.render.media_loading.store(false, Ordering::Release);
                    let description = unsafe { (self.api.mpv_error_string)(end.error) };
                    if !description.is_null() {
                        *self.playback_error.lock().unwrap() = Some(
                            unsafe { CStr::from_ptr(description) }
                                .to_string_lossy()
                                .into_owned(),
                        );
                    }
                }
            }
        }
        if self.render.media_loading.load(Ordering::Acquire) {
            return MpvPlaybackStats {
                is_buffering: true,
                ..Default::default()
            };
        }
        // Some outputs reject SPDIF and mpv switches decoders without starting
        // a PCM output, leaving video stuck on its first frame. Retry explicitly
        // with decoded audio. A working passthrough output keeps its format.
        let audio_passthrough_fallback = self.audio_output_failed.swap(false, Ordering::AcqRel)
            && self.passthrough_enabled.load(Ordering::Acquire)
            && self.get_string("audio-out-params/format").is_none()
            && self.passthrough_enabled.swap(false, Ordering::AcqRel);
        if audio_passthrough_fallback {
            self.set_string("audio-spdif", "");
        }
        let pos_ms = self
            .get_double("time-pos")
            .filter(|s| s.is_finite())
            .map(|s| (s * 1000.0).max(0.0) as i64);
        let dur_ms = self
            .get_double("duration")
            .map(|s| (s * 1000.0).max(0.0) as i64)
            .unwrap_or(0);
        let paused = self.get_flag("pause").unwrap_or(false);
        let cache_pause = self.get_flag("paused-for-cache").unwrap_or(false);
        let core_idle = self.get_flag("core-idle").unwrap_or(false);
        let eof = !self.render.media_loading.load(Ordering::Acquire)
            && self.get_flag("eof-reached").unwrap_or(false);
        MpvPlaybackStats {
            current_time_ms: pos_ms.unwrap_or_default(),
            timeline_ms: pos_ms,
            running: !paused && !core_idle && !cache_pause && !eof,
            duration_ms: dur_ms,
            is_playing: !paused && !eof,
            is_buffering: cache_pause
                || (core_idle && dur_ms == 0)
                || (self.render.video_enabled
                    && !self.render.has_video_frame.load(Ordering::Acquire)),
            eof_reached: eof,
            cache_duration_ms: self
                .get_double("demuxer-cache-duration")
                .map(|s| (s * 1000.0) as i64)
                .unwrap_or(0),
            error: self.playback_error.lock().unwrap().clone(),
            audio_passthrough_fallback,
        }
    }
}

fn is_audio_output_error(prefix: &str) -> bool {
    prefix == "ao" || prefix.starts_with("ao/")
}

impl Drop for MpvPlayer {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        {
            self.render.shutdown.store(true, Ordering::Release);
            if let Ok(mut slot) = self.render.presenter.lock() {
                *slot = None;
            }
            self.render.signal.notify();
            if let Ok(mut slot) = self.render_thread.lock()
                && let Some(handle) = slot.take()
            {
                let _ = handle.join();
            }
        }
        self.stop_immediately();
        if !self.render.render_ctx.is_null() {
            #[cfg(target_os = "macos")]
            if let Some(gpu) = &self.render.gpu
                && let Ok(gpu) = gpu.lock()
            {
                gpu.make_current();
            }
            unsafe {
                (self.api.mpv_render_context_set_update_callback)(
                    self.render.render_ctx,
                    None,
                    std::ptr::null_mut(),
                );
                (self.api.mpv_render_context_free)(self.render.render_ctx);
            }
        }
        if !self.handle.is_null() {
            let handle_addr = self.handle as usize;
            let api = self.api;
            self.handle = std::ptr::null_mut();
            std::thread::spawn(move || unsafe {
                (api.mpv_terminate_destroy)(handle_addr as *mut c_void);
            });
        }
    }
}

const NORMALIZATION: &str = "@cinlum-normalize:lavfi=[loudnorm]";

// Configure every native handle before initialization, including handles
// later reused for another stream. This option only affects TLS connections.
fn create_player_handle(api: &LibMpvApi) -> anyhow::Result<*mut c_void> {
    let handle = unsafe { (api.mpv_create)() };
    if handle.is_null() {
        anyhow::bail!("mpv_create returned null");
    }
    let result =
        unsafe { (api.mpv_set_option_string)(handle, c"tls-verify".as_ptr(), c"yes".as_ptr()) };
    if result < 0 {
        unsafe { (api.mpv_terminate_destroy)(handle) };
        anyhow::bail!("libmpv could not enable TLS verification ({result})");
    }
    Ok(handle)
}

fn passthrough_codecs(settings: &AppSettings) -> &'static str {
    if settings.audio_passthrough {
        "ac3,eac3,dts,dts-hd,truehd"
    } else {
        ""
    }
}

const MIB: u64 = 1024 * 1024;

// These are ceilings, not reservations. At ~100 Mbps five minutes of encoded
// packets take roughly 3.5 GiB. Keep a smaller ceiling for Automatic because
// mpv's default time horizon is effectively unlimited.
fn cache_budget_mib(target: cinlum_core::CacheAhead, total: u64, available: u64) -> u64 {
    use cinlum_core::CacheAhead::*;
    let ceiling = match target {
        Automatic | ThirtySeconds => 512,
        OneMinute => 1024,
        TwoMinutes => 2048,
        FiveMinutes => 4096,
    };
    (total / 8)
        .min(available / 4)
        .div_euclid(MIB)
        .clamp(150, ceiling)
}

fn system_memory() -> (u64, u64) {
    let Ok(mut system) = sysinfo::System::new() else {
        // Unknown memory headroom keeps playback at the minimum cache budget.
        return (0, 0);
    };
    system.refresh_memory_specifics(sysinfo::MemoryRefreshKind::nothing().with_ram());
    (system.total_memory(), system.available_memory())
}

fn apply_cache_target(mut set: impl FnMut(&str, &str), settings: &AppSettings) {
    let (total, available) = system_memory();
    let budget = cache_budget_mib(settings.cache_ahead, total, available);
    set("demuxer-max-bytes", &format!("{budget}MiB"));
    set("cache-secs", &cache_seconds(settings).to_string());
}

#[test]
fn desktop_read_ahead_scales_with_target_and_memory_headroom() {
    use cinlum_core::CacheAhead::*;
    for (target, limit) in [
        (Automatic, 512),
        (ThirtySeconds, 512),
        (OneMinute, 1024),
        (TwoMinutes, 2048),
        (FiveMinutes, 4096),
    ] {
        assert_eq!(cache_budget_mib(target, 65536 * MIB, 32768 * MIB), limit);
        assert_eq!(cache_budget_mib(target, 0, 0), 150);
    }
    assert_eq!(cache_budget_mib(FiveMinutes, 8192 * MIB, 7000 * MIB), 1024);
    assert_eq!(cache_budget_mib(FiveMinutes, 32768 * MIB, 3072 * MIB), 768);
    assert_eq!(cache_budget_mib(FiveMinutes, 32768 * MIB, 100 * MIB), 150);
}

// Restore mpv's default time horizon when a reused player returns to Automatic.
fn cache_seconds(settings: &AppSettings) -> i32 {
    cinlum_core::cache_ahead_seconds(settings.cache_ahead).unwrap_or(3_600_000)
}

fn audio_channels(settings: &AppSettings) -> &'static str {
    match settings.audio_channel_limit {
        cinlum_core::AudioChannelLimit::Auto => "auto",
        cinlum_core::AudioChannelLimit::Surround51 => "5.1",
        cinlum_core::AudioChannelLimit::Stereo => "stereo",
    }
}

fn subtitle_background(settings: &AppSettings) -> String {
    format!(
        "#{:02X}000000",
        (settings.subtitle_bg_opacity.clamp(0.0, 1.0) * 255.0) as u8
    )
}

fn rewind_limit(settings: &AppSettings) -> String {
    format!("{}MiB", settings.cache_behind.mib())
}

fn apply_playback_options(
    mut set_opt: impl FnMut(&str, &str),
    session: &PlaybackSessionInfo,
    settings: &AppSettings,
) {
    set_opt("cache", "yes");
    apply_cache_target(&mut set_opt, settings);
    // Otherwise mpv can keep played packets in unused read-ahead space.
    set_opt("demuxer-donate-buffer", "no");
    set_opt("demuxer-max-back-bytes", &rewind_limit(settings));

    // Core authenticates each provider URL. mpv's global headers would
    // also apply to redirects, sidecar subtitles and nested resources.
    let resume_ms = session.resume_position_ms;
    set_opt("audio-channels", audio_channels(settings));
    if resume_ms > 0 {
        set_opt("start", &format!("{:.3}", resume_ms as f64 / 1000.0));
    }
}

#[test]
fn provider_sessions_leave_global_headers_unset_and_keep_authenticated_urls() {
    for (header, query) in [
        ("X-Plex-Token", "X-Plex-Token"),
        ("X-Emby-Token", "api_key"),
        ("X-Emby-Token", "ApiKey"),
    ] {
        let url = format!("https://media.invalid/movie?{query}=fixture");
        let session = PlaybackSessionInfo {
            progress_owner: None,
            stream_url: url.clone(),
            hls_stream_url: None,
            container: None,
            is_direct_play: true,
            is_offline: false,
            headers: vec![cinlum_core::KeyValue {
                key: header.into(),
                value: "fixture".into(),
            }],
            version_id: "test".into(),
            audio_streams: vec![],
            subtitle_streams: vec![],
            chapters: vec![],
            markers: vec![],
            resume_position_ms: 1500,
            next_item: None,
            scrub_bif_url: None,
        };
        let mut options = vec![];
        apply_playback_options(
            |k, v| options.push((k.to_owned(), v.to_owned())),
            &session,
            &AppSettings::default(),
        );
        assert_eq!(session.stream_url, url);
        assert!(options.iter().all(|(key, _)| key != "http-header-fields"));
        assert!(options.contains(&("start".into(), "1.500".into())));
    }
}

#[cfg(test)]
mod transition_tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires local libmpv and two loopback listeners"]
    async fn redirected_audio_uses_only_the_destination_request_options() {
        use std::time::Duration;
        use tokio::{
            io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
            net::TcpListener,
        };
        async fn respond(listener: &TcpListener, path: &str, response: &str) {
            let (socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(socket);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert!(line.starts_with(&format!("GET {path} ")), "{line}");
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                assert!(!line.to_ascii_lowercase().starts_with("x-cinlum-fixture:"));
            }
            reader
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
        }
        let source = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
        // An inert marker exercises the native option path without any provider account.
        let session = PlaybackSessionInfo {
            progress_owner: None,
            stream_url: format!("http://{}/start.wav", source.local_addr().unwrap()),
            hls_stream_url: None,
            container: None,
            is_direct_play: true,
            is_offline: false,
            headers: vec![cinlum_core::KeyValue {
                key: "X-Cinlum-Fixture".into(),
                value: "source".into(),
            }],
            version_id: "test".into(),
            audio_streams: vec![],
            subtitle_streams: vec![],
            chapters: vec![],
            markers: vec![],
            resume_position_ms: 0,
            next_item: None,
            scrub_bif_url: None,
        };
        let player = MpvPlayer::start_audio(&session, &AppSettings::default()).unwrap();
        let redirect = format!(
            "HTTP/1.1 302 Found\r\nLocation: http://{}/second.wav\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            other.local_addr().unwrap()
        );
        tokio::time::timeout(Duration::from_secs(8), async {
            respond(&source, "/start.wav", &redirect).await;
            respond(
                &other,
                "/second.wav",
                "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n",
            )
            .await;
        })
        .await
        .expect("native audio request did not follow the loopback redirect");
        player.stop_immediately();
    }

    fn audio_fixture(seconds: u32, rate: u32) -> (tempfile::TempDir, PlaybackSessionInfo) {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audio.wav");
        // Silent stereo 16-bit PCM. Windows CI only needs the packaged libmpv DLL.
        let bytes_per_second = rate * 4;
        let size = seconds * bytes_per_second;
        let mut wav = std::fs::File::create(&path).unwrap();
        wav.write_all(b"RIFF").unwrap();
        wav.write_all(&(36 + size).to_le_bytes()).unwrap();
        wav.write_all(b"WAVEfmt ").unwrap();
        wav.write_all(&16_u32.to_le_bytes()).unwrap();
        wav.write_all(&1_u16.to_le_bytes()).unwrap(); // PCM
        wav.write_all(&2_u16.to_le_bytes()).unwrap(); // channels
        wav.write_all(&rate.to_le_bytes()).unwrap();
        wav.write_all(&bytes_per_second.to_le_bytes()).unwrap();
        wav.write_all(&4_u16.to_le_bytes()).unwrap(); // block alignment
        wav.write_all(&16_u16.to_le_bytes()).unwrap(); // bits per sample
        wav.write_all(b"data").unwrap();
        wav.write_all(&size.to_le_bytes()).unwrap();
        wav.set_len(44 + u64::from(size)).unwrap();
        let session = PlaybackSessionInfo {
            progress_owner: None,
            stream_url: path.to_string_lossy().into_owned(),
            hls_stream_url: None,
            container: None,
            is_direct_play: true,
            is_offline: true,
            headers: vec![],
            version_id: "test".into(),
            audio_streams: vec![],
            subtitle_streams: vec![],
            chapters: vec![],
            markers: vec![],
            resume_position_ms: 0,
            next_item: None,
            scrub_bif_url: None,
        };
        (dir, session)
    }

    #[test]
    #[ignore = "requires local libmpv"]
    fn opening_players_receive_live_buffer_changes_with_or_without_active_video() {
        use cinlum_core::CacheAhead;
        let (_dir, session) = audio_fixture(10, 48000);
        let short = AppSettings {
            cache_ahead: CacheAhead::ThirtySeconds,
            ..Default::default()
        };
        let long = AppSettings {
            cache_ahead: CacheAhead::FiveMinutes,
            ..short.clone()
        };
        let open = || MpvPlayer::start_video(&session, &short, None, None, None, true).unwrap();
        let first = open();
        crate::player_actions::update_video_options(None, Some(&first), &short, &long);
        assert_eq!(first.get_double("options/cache-secs"), Some(300.0));
        let queued = open();
        crate::player_actions::update_video_options(Some(&first), Some(&queued), &short, &long);
        assert_eq!(queued.get_double("options/cache-secs"), Some(300.0));
        let forward = queued.get_double("options/demuxer-max-bytes").unwrap();
        let mut current = long;
        for limit in [
            cinlum_core::CacheBehind::Off,
            cinlum_core::CacheBehind::Mib128,
        ] {
            let next = AppSettings {
                cache_behind: limit,
                ..current.clone()
            };
            crate::player_actions::update_video_options(
                Some(&first),
                Some(&queued),
                &current,
                &next,
            );
            for player in [&first, &queued] {
                assert_eq!(
                    player.get_flag("options/demuxer-donate-buffer"),
                    Some(false)
                );
                assert_eq!(
                    player.get_double("options/demuxer-max-back-bytes"),
                    Some(f64::from(limit.mib()) * MIB as f64)
                );
                assert_eq!(player.get_double("options/cache-secs"), Some(300.0));
            }
            assert_eq!(
                queued.get_double("options/demuxer-max-bytes"),
                Some(forward)
            );
            current = next;
        }
    }

    #[test]
    #[ignore = "requires local libmpv"]
    fn cache_target_changes_on_an_open_stream() {
        use cinlum_core::CacheAhead;
        use std::time::{Duration, Instant};
        // Five minutes of 192 kHz stereo PCM needs ~220 MiB. Exercise a
        // buffer larger than the old fixed cap when the host can afford it.
        let (total, available) = system_memory();
        let rate = if available >= 2048 * MIB && total >= 4096 * MIB {
            192000
        } else {
            48000
        };
        let (_dir, session) = audio_fixture(420, rate);
        let mut settings = AppSettings {
            cache_ahead: CacheAhead::ThirtySeconds,
            ..Default::default()
        };
        let player = MpvPlayer::start_audio(&session, &settings).unwrap();
        let wait = |seconds| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let stats = player.poll_stats();
                if stats.cache_duration_ms >= seconds * 1000 - 1000 {
                    break;
                }
                assert!(Instant::now() < deadline, "{stats:?}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait(30_i64);
        player.set_flag("pause", true);
        player
            .try_set_string("demuxer-max-bytes", "4096MiB")
            .unwrap();
        assert_eq!(
            player.get_double("options/demuxer-max-bytes"),
            Some((4096 * MIB) as f64)
        );
        for (target, seconds) in [(CacheAhead::FiveMinutes, 300), (CacheAhead::Automatic, 400)] {
            player
                .try_set_string("demuxer-max-bytes", "128MiB")
                .unwrap();
            let next = AppSettings {
                cache_ahead: target,
                ..settings.clone()
            };
            player.update_playback_options(&settings, &next, false);
            assert_eq!(
                player.get_double("options/cache-secs"),
                Some(cache_seconds(&next) as f64)
            );
            let budget = player.get_double("options/demuxer-max-bytes").unwrap() as u64 / MIB;
            assert!((150..=cache_budget_mib(target, u64::MAX, u64::MAX)).contains(&budget));
            if target == CacheAhead::FiveMinutes {
                assert_eq!(player.get_flag("pause"), Some(true));
                player.set_flag("pause", false);
            }
            eprintln!("{target:?}: {rate} Hz stereo PCM, {budget} MiB read-ahead budget");
            wait(seconds);
            settings = next;
        }
    }

    #[test]
    #[ignore = "requires local libmpv; exercises real demuxer buffers"]
    fn cache_ahead_bounds_read_ahead_and_releases_players_after_seeking() {
        use cinlum_core::{CacheAhead, cache_ahead_seconds};
        use std::time::{Duration, Instant};

        let (_dir, session) = audio_fixture(420, 48000);
        for target in [
            CacheAhead::FiveMinutes,
            CacheAhead::ThirtySeconds,
            CacheAhead::TwoMinutes,
            CacheAhead::OneMinute,
        ]
        .into_iter()
        .cycle()
        .take(24)
        {
            let settings = AppSettings {
                cache_ahead: target,
                ..Default::default()
            };
            let player = MpvPlayer::start_audio(&session, &settings).unwrap();
            assert_eq!(
                player.get_flag("options/demuxer-donate-buffer"),
                Some(false)
            );
            let expected = i64::from(cache_ahead_seconds(target).unwrap()) * 1000;
            let wait_for_buffer = |position| {
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    let stats = player.poll_stats();
                    assert!(stats.error.is_none(), "{stats:?}");
                    if stats.current_time_ms > position
                        && stats.cache_duration_ms >= expected - 1000
                    {
                        break;
                    }
                    assert!(Instant::now() < deadline, "{target:?}: {stats:?}");
                    std::thread::sleep(Duration::from_millis(10));
                }
                std::thread::sleep(Duration::from_millis(50));
                let actual = player.poll_stats().cache_duration_ms;
                assert!((actual - expected).abs() < 1500, "{target:?}: {actual} ms");
            };
            wait_for_buffer(0);
            player.command(&["seek", "90", "absolute+exact"]);
            wait_for_buffer(89_000);
            let budget = player.get_double("options/demuxer-max-bytes").unwrap() as u64 / MIB;
            assert!((150..=cache_budget_mib(target, u64::MAX, u64::MAX)).contains(&budget));
            assert_eq!(
                player.get_double("options/demuxer-max-back-bytes"),
                Some(50.0 * 1024.0 * 1024.0)
            );
            // Force a cache miss with a smaller budget. 2 MiB holds about
            // 11 seconds of stereo 48 kHz PCM, below even the shortest preset.
            player.try_set_string("demuxer-max-bytes", "2MiB").unwrap();
            player.command(&["seek", "405", "absolute+exact"]);
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let stats = player.poll_stats();
                if stats.current_time_ms > 404_000 && stats.cache_duration_ms > 8000 {
                    std::thread::sleep(Duration::from_millis(50));
                    let settled = player.poll_stats();
                    assert!(
                        (8000..12_000).contains(&settled.cache_duration_ms),
                        "{settled:?}"
                    );
                    break;
                }
                assert!(Instant::now() < deadline, "{stats:?}");
                std::thread::sleep(Duration::from_millis(10));
            }
            player.stop_immediately();
            let weak = Arc::downgrade(&player);
            drop(player);
            assert!(weak.upgrade().is_none());
        }
    }

    #[test]
    #[ignore = "requires local libmpv; run explicitly for audio lifecycle changes"]
    fn stop_silences_audio_even_while_another_owner_keeps_the_player_alive() {
        use std::time::{Duration, Instant};
        let (_dir, session) = audio_fixture(8, 48000);
        let player = MpvPlayer::start_audio(&session, &AppSettings::default()).unwrap();
        assert!(
            player
                .get_string("options/clipboard-backends")
                .is_none_or(|value| value.is_empty())
        );
        let retained = player.clone();
        let deadline = Instant::now() + Duration::from_secs(5);
        while player.poll_stats().current_time_ms == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            player.poll_stats().current_time_ms > 0,
            "fixture must actually start playback"
        );
        crate::companion::tests::check_paired_audio(&player);
        player.stop_immediately();
        assert_eq!(retained.get_flag("mute"), Some(true));
        assert_eq!(retained.get_flag("pause"), Some(true));
        drop(player);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            retained.get_flag("mute"),
            Some(true),
            "a surviving Arc must not keep emitting audio"
        );
        drop(retained);
    }

    #[test]
    #[ignore = "requires local ffmpeg and libmpv; run explicitly for native playback changes"]
    fn replaces_media_without_recreating_renderer_or_retaining_previous_start_offset() {
        use std::{
            process::Command,
            time::{Duration, Instant},
        };
        let directory =
            std::env::temp_dir().join(format!("cinlum-media-transition-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let make_clip = |name: &str, color: &str, seconds: &str| {
            let path = directory.join(name);
            let status = Command::new("ffmpeg")
                .args([
                    "-loglevel",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    &format!("color=c={color}:s=64x64:r=10"),
                    "-t",
                    seconds,
                    "-c:v",
                    "libx264",
                    "-pix_fmt",
                    "yuv420p",
                    "-y",
                ])
                .arg(&path)
                .status()
                .unwrap();
            assert!(status.success());
            path.to_string_lossy().into_owned()
        };
        let session = |url| PlaybackSessionInfo {
            progress_owner: None,
            stream_url: url,
            hls_stream_url: None,
            container: Some("mp4".into()),
            is_direct_play: true,
            is_offline: true,
            headers: vec![],
            version_id: "test".into(),
            audio_streams: vec![],
            subtitle_streams: vec![],
            chapters: vec![],
            markers: vec![],
            resume_position_ms: 0,
            next_item: None,
            scrub_bif_url: None,
        };
        let mut first = session(make_clip("first.mp4", "red", "4"));
        first.resume_position_ms = 1200;
        let second = session(make_clip("second.mp4", "green", "2"));
        let settings = AppSettings {
            hardware_decoding: false,
            audio_passthrough: false,
            ..AppSettings::default()
        };
        let player = MpvPlayer::start_video(&first, &settings, None, None, None, false).unwrap();
        assert!(
            player
                .load_video(&second, &settings, None, None, Some("other.srt"), false)
                .is_err()
        );
        assert!(player.subtitles.lock().unwrap().queued.is_none());
        player.set_render_size(64, 64);
        let wait_for_color = |green: bool| {
            let deadline = Instant::now() + Duration::from_secs(8);
            while Instant::now() < deadline {
                let stats = player.poll_stats();
                assert!(stats.error.is_none(), "{stats:?}");
                if let Some(frame) = player.render_next_frame() {
                    let bytes = frame.as_bytes(0).unwrap();
                    let size = frame.size(0);
                    let center =
                        ((size.height.0 / 2 * size.width.0 + size.width.0 / 2) * 4) as usize;
                    let pixel = &bytes[center..center + 4];
                    if (green && pixel[1] as u16 > pixel[2] as u16 + 30)
                        || (!green && pixel[2] as u16 > pixel[1] as u16 + 30)
                    {
                        return stats;
                    }
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!(
                "replacement video did not render the expected color; stats={:?}, loading={}",
                player.poll_stats(),
                player.render.media_loading.load(Ordering::Acquire)
            );
        };
        wait_for_color(false);
        assert!(!player.supports_shader_preset("nvscaler"));
        assert_eq!(
            player.supports_shader_preset("anime4k_fast"),
            player.supports_shaders()
        );
        let shader = directory.join("Video:Tools").join("color.glsl");
        player
            .set_shader_paths(&[shader.to_string_lossy().into_owned()])
            .unwrap();
        // Read back a node array, since mpv's string representation is delimiter-based.
        unsafe {
            let free = player
                .api
                ._lib
                .get::<unsafe extern "C" fn(*mut MpvNode)>(b"mpv_free_node_contents\0")
                .unwrap();
            let mut node = std::mem::MaybeUninit::<MpvNode>::uninit();
            let result = (player.api.mpv_get_property)(
                player.handle,
                c"glsl-shaders".as_ptr(),
                MPV_FORMAT_NODE,
                node.as_mut_ptr().cast(),
            );
            assert!(result >= 0);
            let mut node = node.assume_init();
            assert_eq!(node.format, MPV_FORMAT_NODE_ARRAY);
            let list = &*node.value.list;
            assert_eq!(list.num, 1);
            let value = &*list.values;
            assert_eq!(value.format, MPV_FORMAT_STRING);
            assert_eq!(
                CStr::from_ptr(value.value.string).to_string_lossy(),
                shader.to_string_lossy()
            );
            free(&mut node);
        }
        player.set_shader_paths(&[]).unwrap();
        let renderer = player.render.render_ctx;
        player.set_string("audio-channels", "stereo");
        player.set_string("af", "@user:lavfi=[anull]");
        player.set_normalization(true);
        player.set_double("volume", 31.0);
        player.set_double("speed", 1.25);
        player
            .load_video(&second, &settings, None, None, None, true)
            .unwrap();
        assert!((player.get_double("volume").unwrap() - 31.0).abs() < 0.1);
        player.set_flag("mute", true);
        player.set_double("volume", 19.0);
        let stats = wait_for_color(true);
        assert_eq!(player.get_flag("pause"), Some(true));
        assert_eq!(player.get_flag("mute"), Some(true));
        assert!((player.get_double("volume").unwrap() - 19.0).abs() < 0.1);
        player.set_flag("pause", false);
        assert_eq!(player.get_flag("mute"), Some(true));
        player.set_flag("mute", false);
        assert_eq!(player.get_string("audio-channels").as_deref(), Some("auto"));
        let filters = player.get_string("af").unwrap();
        assert!(
            filters.contains("anull") && !filters.contains("loudnorm"),
            "{filters}"
        );
        assert_eq!(player.render.render_ctx, renderer);
        assert!(
            stats.current_time_ms < 1000,
            "old resume position leaked: {stats:?}"
        );
        assert!((stats.duration_ms - 2000).abs() < 100);
        assert!((player.get_double("volume").unwrap() - 19.0).abs() < 0.1);
        assert!((player.get_double("speed").unwrap() - 1.25).abs() < 0.01);
        let passthrough = AppSettings {
            audio_passthrough: true,
            cache_ahead: cinlum_core::CacheAhead::TwoMinutes,
            ..settings.clone()
        };
        player
            .load_video(&first, &passthrough, None, None, None, false)
            .unwrap();
        wait_for_color(false);
        assert_eq!(player.get_double("options/cache-secs"), Some(120.0));
        assert!(player.passthrough_enabled.load(Ordering::Acquire));
        player.passthrough_enabled.store(false, Ordering::Release);
        player
            .load_video(&second, &passthrough, None, None, None, false)
            .unwrap();
        wait_for_color(true);
        assert!(player.passthrough_enabled.load(Ordering::Acquire));
        let missing = session(directory.join("missing.mp4").to_string_lossy().into_owned());
        player
            .load_video(&missing, &settings, None, None, None, false)
            .unwrap();
        assert!(!player.passthrough_enabled.load(Ordering::Acquire));
        assert_eq!(player.get_string("audio-spdif").as_deref(), Some(""));
        assert_eq!(player.get_double("options/cache-secs"), Some(3_600_000.0));
        let deadline = Instant::now() + Duration::from_secs(5);
        while player.poll_stats().error.is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        player
            .load_video(&second, &settings, None, None, None, false)
            .unwrap();
        wait_for_color(true);
        drop(player);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
