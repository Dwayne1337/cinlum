//! Zero-copy macOS Core Animation video surface composited beneath GPUI via `gpui::NativeView`.
//!
//! The mpv render thread writes frames into a triple-buffered `IOSurface` ring and signals
//! a `CFRunLoopSource` attached to `CFRunLoopGetMain()` in `kCFRunLoopCommonModes`, so new
//! video frames keep presenting smoothly during macOS live window resize and window drag
//! without touching GPUI's main-thread layout or Metal texture atlas.
use std::ffi::{CStr, c_void};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, OnceLock};

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel};
use objc2::{class, msg_send, sel};
use objc2_foundation::{NSDictionary, NSNull, NSPoint, NSRect, NSSize, NSString};

use crate::mpv_gl::SharedIOSurface;
use crate::state::VideoFit;

const STATE_IVAR: &CStr = c"_cinlumVideoSurfaceState";

#[repr(C)]
struct CFRunLoopSourceContext {
    version: isize,
    info: *mut c_void,
    retain: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<unsafe extern "C" fn(*const c_void)>,
    copy_description: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
    equal: Option<unsafe extern "C" fn(*const c_void, *const c_void) -> u8>,
    hash: Option<unsafe extern "C" fn(*const c_void) -> usize>,
    schedule: Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_void)>,
    cancel: Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_void)>,
    perform: Option<unsafe extern "C" fn(*mut c_void)>,
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: *const c_void;
    fn CFRunLoopGetMain() -> *mut c_void;
    fn CFRunLoopSourceCreate(
        allocator: *const c_void,
        order: isize,
        context: *mut CFRunLoopSourceContext,
    ) -> *mut c_void;
    fn CFRunLoopAddSource(rl: *mut c_void, source: *mut c_void, mode: *const c_void);
    fn CFRunLoopRemoveSource(rl: *mut c_void, source: *mut c_void, mode: *const c_void);
    fn CFRunLoopSourceSignal(source: *mut c_void);
    fn CFRunLoopSourceInvalidate(source: *mut c_void);
    fn CFRunLoopWakeUp(rl: *mut c_void);
    fn CFRelease(cf: *const c_void);
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGColorCreateGenericRGB(r: f64, g: f64, b: f64, a: f64) -> *mut c_void;
    fn CGColorRelease(color: *mut c_void);
}

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoLayoutParams {
    pub fit: VideoFit,
    pub zoom: f64,
    pub video_aspect: Option<f32>,
    pub corner_radius: f32,
}

impl Default for VideoLayoutParams {
    fn default() -> Self {
        Self {
            fit: VideoFit::Fit,
            zoom: 1.0,
            video_aspect: None,
            corner_radius: 0.0,
        }
    }
}

/// Computes the centered `(x, y, width, height)` for `video_layer` inside a host view of
/// `(host_w, host_h)` points, compensating for baked-in mpv letterbox bars during live resize
/// so an aspect-ratio change never introduces double letterboxing.
pub fn video_layer_rect(
    host_w: f64,
    host_h: f64,
    surface_size: (u32, u32),
    params: VideoLayoutParams,
) -> (f64, f64, f64, f64) {
    if host_w <= 0.0 || host_h <= 0.0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let zoom = if params.zoom.is_finite() && params.zoom > 0.0 {
        params.zoom
    } else {
        1.0
    };
    let (sw, sh) = surface_size;
    if sw == 0 || sh == 0 || params.fit == VideoFit::Stretch {
        let w = host_w * zoom;
        let h = host_h * zoom;
        return ((host_w - w) * 0.5, (host_h - h) * 0.5, w, h);
    }

    let sa = f64::from(sw) / f64::from(sh);
    let (frame_w, frame_h) = match params.fit {
        VideoFit::Stretch => (host_w, host_h),
        VideoFit::Fill => {
            // mpv already renders Fill with panscan=1.0, so the IOSurface has no baked bars.
            let h = (host_w / sa).max(host_h);
            (h * sa, h)
        }
        VideoFit::Fit => {
            let va = params
                .video_aspect
                .filter(|a| a.is_finite() && *a > 0.0)
                .map(f64::from)
                .unwrap_or(sa);
            let picture_w = (va / sa).min(1.0);
            let picture_h = (sa / va).min(1.0);
            let h = (host_w / (sa * picture_w)).min(host_h / picture_h);
            (h * sa, h)
        }
    };
    let w = frame_w * zoom;
    let h = frame_h * zoom;
    ((host_w - w) * 0.5, (host_h - h) * 0.5, w, h)
}

#[derive(Default)]
struct PendingState {
    surface: Option<SharedIOSurface>,
    clear: bool,
    surface_size: (u32, u32),
    layout: VideoLayoutParams,
    layout_dirty: bool,
}

struct MainLayerState {
    alive: bool,
    host_view: *mut AnyObject,
    video_layer: *mut AnyObject,
}

// Only read/mutated on the main thread while `alive` is true.
unsafe impl Send for MainLayerState {}

struct RunLoopSourceHandle {
    source: *mut c_void,
    main_rl: *mut c_void,
}

// CFRunLoopSourceSignal and CFRunLoopWakeUp are thread-safe by CoreFoundation contract.
unsafe impl Send for RunLoopSourceHandle {}
unsafe impl Sync for RunLoopSourceHandle {}

struct PresenterShared {
    pending: Mutex<PendingState>,
    main: Mutex<MainLayerState>,
    runloop: Mutex<Option<RunLoopSourceHandle>>,
}

/// Thread-safe handle handed to `MpvPlayer`'s background render thread to push
/// zero-copy `IOSurface` frames onto Core Animation in `kCFRunLoopCommonModes`.
#[derive(Clone)]
pub struct MacVideoPresenter {
    shared: Arc<PresenterShared>,
}

impl MacVideoPresenter {
    pub fn present(&self, surface: SharedIOSurface) {
        {
            let mut pending = self.shared.pending.lock().unwrap();
            pending.surface_size = (surface.width(), surface.height());
            pending.surface = Some(surface);
            pending.clear = false;
        }
        self.signal_main();
    }

    pub fn clear(&self) {
        {
            let mut pending = self.shared.pending.lock().unwrap();
            pending.surface = None;
            pending.surface_size = (0, 0);
            pending.clear = true;
        }
        self.signal_main();
    }

    pub fn latest_surface(&self) -> Option<SharedIOSurface> {
        self.shared.pending.lock().unwrap().surface.clone()
    }

    fn signal_main(&self) {
        let guard = self.shared.runloop.lock().unwrap();
        if let Some(handle) = guard.as_ref() {
            unsafe {
                CFRunLoopSourceSignal(handle.source);
                CFRunLoopWakeUp(handle.main_rl);
            }
        }
    }
}

unsafe extern "C" fn arc_retain(info: *const c_void) -> *const c_void {
    if !info.is_null() {
        unsafe {
            Arc::increment_strong_count(info as *const PresenterShared);
        }
    }
    info
}

unsafe extern "C" fn arc_release(info: *const c_void) {
    if !info.is_null() {
        unsafe {
            Arc::decrement_strong_count(info as *const PresenterShared);
        }
    }
}

unsafe extern "C" fn perform_present(info: *mut c_void) {
    if info.is_null() {
        return;
    }
    let shared = unsafe { &*(info as *const PresenterShared) };
    apply_pending_on_main(shared);
}

fn apply_pending_on_main(shared: &PresenterShared) {
    let (surface, clear, surface_size, layout) = {
        let mut pending = shared.pending.lock().unwrap();
        let clear = pending.clear;
        pending.clear = false;
        pending.layout_dirty = false;
        (
            pending.surface.clone(),
            clear,
            pending.surface_size,
            pending.layout,
        )
    };
    let (host_view, video_layer) = {
        let main = shared.main.lock().unwrap();
        if !main.alive || main.host_view.is_null() || main.video_layer.is_null() {
            return;
        }
        (main.host_view, main.video_layer)
    };
    unsafe {
        let _: () = msg_send![class!(CATransaction), begin];
        let _: () = msg_send![class!(CATransaction), setDisableActions: Bool::YES];
        if clear {
            let nil: *mut AnyObject = std::ptr::null_mut();
            let _: () = msg_send![video_layer, setContents: nil];
        } else if let Some(surface) = &surface {
            let contents: *mut AnyObject = surface.as_ptr().cast();
            let _: () = msg_send![video_layer, setContents: contents];
        }
        apply_layer_geometry(host_view, video_layer, surface_size, layout);
        let _: () = msg_send![class!(CATransaction), commit];
    }
}

unsafe fn apply_layer_geometry(
    host_view: *mut AnyObject,
    video_layer: *mut AnyObject,
    surface_size: (u32, u32),
    layout: VideoLayoutParams,
) {
    unsafe {
        let host_layer: *mut AnyObject = msg_send![host_view, layer];
        let bounds: NSRect = msg_send![host_view, bounds];
        if !host_layer.is_null() {
            let radius = f64::from(layout.corner_radius.max(0.0));
            let _: () = msg_send![host_layer, setCornerRadius: radius];
            let _: () = msg_send![host_layer, setOpaque: Bool::new(radius <= 0.0)];
        }
        let (x, y, w, h) =
            video_layer_rect(bounds.size.width, bounds.size.height, surface_size, layout);
        let frame = NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
        let _: () = msg_send![video_layer, setFrame: frame];
    }
}

fn layout_from_host_view(this: &AnyObject) {
    unsafe {
        let raw = *this
            .class()
            .instance_variable(STATE_IVAR)
            .expect("CinlumVideoHostView ivar")
            .load_ptr::<*mut c_void>(this);
        if raw.is_null() {
            return;
        }
        let shared = &*(raw as *const PresenterShared);
        let (surface_size, layout) = {
            let pending = shared.pending.lock().unwrap();
            (pending.surface_size, pending.layout)
        };
        let (host_view, video_layer) = {
            let main = shared.main.lock().unwrap();
            if !main.alive || main.host_view.is_null() || main.video_layer.is_null() {
                return;
            }
            (main.host_view, main.video_layer)
        };
        let _: () = msg_send![class!(CATransaction), begin];
        let _: () = msg_send![class!(CATransaction), setDisableActions: Bool::YES];
        apply_layer_geometry(host_view, video_layer, surface_size, layout);
        let _: () = msg_send![class!(CATransaction), commit];
    }
}

extern "C" fn host_hit_test(_this: &AnyObject, _sel: Sel, _point: NSPoint) -> *mut AnyObject {
    // GPUI owns all mouse input over the player; never intercept hits in AppKit.
    std::ptr::null_mut()
}

extern "C" fn host_accepts_first_responder(_this: &AnyObject, _sel: Sel) -> Bool {
    Bool::NO
}

extern "C" fn host_layout(this: &AnyObject, _sel: Sel) {
    unsafe {
        let _: () = msg_send![super(this, class!(NSView)), layout];
    }
    layout_from_host_view(this);
}

extern "C" fn host_set_frame_size(this: &AnyObject, _sel: Sel, size: NSSize) {
    unsafe {
        let _: () = msg_send![super(this, class!(NSView)), setFrameSize: size];
    }
    layout_from_host_view(this);
}

fn host_view_class() -> &'static AnyClass {
    static CLASS: OnceLock<&'static AnyClass> = OnceLock::new();
    CLASS.get_or_init(|| {
        let mut builder =
            ClassBuilder::new(c"CinlumVideoHostView", class!(NSView)).expect("register host view");
        builder.add_ivar::<*mut c_void>(STATE_IVAR);
        unsafe {
            builder.add_method(
                sel!(hitTest:),
                host_hit_test as extern "C" fn(_, Sel, NSPoint) -> *mut AnyObject,
            );
            builder.add_method(
                sel!(acceptsFirstResponder),
                host_accepts_first_responder as extern "C" fn(_, Sel) -> Bool,
            );
            builder.add_method(sel!(layout), host_layout as extern "C" fn(_, Sel));
            builder.add_method(
                sel!(setFrameSize:),
                host_set_frame_size as extern "C" fn(_, Sel, NSSize),
            );
        }
        builder.register()
    })
}

fn disabled_layer_actions() -> Retained<NSDictionary<NSString, AnyObject>> {
    let null = NSNull::null();
    let null_obj: &AnyObject = &null;
    let keys = [
        NSString::from_str("contents"),
        NSString::from_str("bounds"),
        NSString::from_str("position"),
        NSString::from_str("frame"),
        NSString::from_str("cornerRadius"),
        NSString::from_str("hidden"),
        NSString::from_str("sublayers"),
        NSString::from_str("opaque"),
    ];
    let key_refs: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
    let val_refs: Vec<&AnyObject> = vec![null_obj; key_refs.len()];
    NSDictionary::from_slices(&key_refs, &val_refs)
}

/// Main-thread owner of a macOS Core Animation video view attached to a single GPUI `Window`.
pub struct MacVideoSurface {
    native_view: gpui::NativeView,
    presenter: MacVideoPresenter,
    host_view: Retained<AnyObject>,
    video_layer: Retained<AnyObject>,
    last_layout: VideoLayoutParams,
}

impl MacVideoSurface {
    pub fn new(window: &mut gpui::Window, cx: &mut gpui::App) -> anyhow::Result<Self> {
        let shared = Arc::new(PresenterShared {
            pending: Mutex::new(PendingState::default()),
            main: Mutex::new(MainLayerState {
                alive: false,
                host_view: std::ptr::null_mut(),
                video_layer: std::ptr::null_mut(),
            }),
            runloop: Mutex::new(None),
        });

        let (host_view, video_layer) = unsafe {
            let cls = host_view_class();
            let host_ptr: *mut AnyObject = msg_send![cls, new];
            let host_view = Retained::from_raw(host_ptr)
                .ok_or_else(|| anyhow::anyhow!("Failed to create CinlumVideoHostView"))?;
            let _: () = msg_send![&*host_view, setWantsLayer: Bool::YES];
            let host_layer: *mut AnyObject = msg_send![&*host_view, layer];
            let actions = disabled_layer_actions();
            if !host_layer.is_null() {
                let black = CGColorCreateGenericRGB(0.0, 0.0, 0.0, 1.0);
                let _: () = msg_send![host_layer, setBackgroundColor: black];
                CGColorRelease(black);
                let _: () = msg_send![host_layer, setMasksToBounds: Bool::YES];
                let _: () = msg_send![host_layer, setOpaque: Bool::YES];
                let _: () = msg_send![host_layer, setActions: &*actions];
            }

            let video_ptr: *mut AnyObject = msg_send![class!(CALayer), new];
            let video_layer = Retained::from_raw(video_ptr)
                .ok_or_else(|| anyhow::anyhow!("Failed to create video CALayer"))?;
            let gravity = NSString::from_str("resize");
            let filter = NSString::from_str("linear");
            let _: () = msg_send![&*video_layer, setOpaque: Bool::YES];
            let _: () = msg_send![&*video_layer, setContentsGravity: &*gravity];
            let _: () = msg_send![&*video_layer, setMagnificationFilter: &*filter];
            let _: () = msg_send![&*video_layer, setMinificationFilter: &*filter];
            let _: () = msg_send![&*video_layer, setActions: &*actions];
            if !host_layer.is_null() {
                let _: () = msg_send![host_layer, addSublayer: &*video_layer];
            }
            (host_view, video_layer)
        };

        let host_raw = NonNull::new(Retained::as_ptr(&host_view) as *mut c_void)
            .ok_or_else(|| anyhow::anyhow!("Null host view pointer"))?;
        let native_view = unsafe { gpui::NativeView::new(host_raw, window, cx)? };
        native_view.set_background(gpui::rgb(0x000000), cx);

        {
            let mut main = shared.main.lock().unwrap();
            main.alive = true;
            main.host_view = Retained::as_ptr(&host_view) as *mut AnyObject;
            main.video_layer = Retained::as_ptr(&video_layer) as *mut AnyObject;
        }
        unsafe {
            host_view
                .class()
                .instance_variable(STATE_IVAR)
                .expect("CinlumVideoHostView ivar")
                .load_ptr::<*mut c_void>(&host_view)
                .write(Arc::as_ptr(&shared) as *mut c_void);
        }

        let main_rl = unsafe { CFRunLoopGetMain() };
        let mut ctx = CFRunLoopSourceContext {
            version: 0,
            info: Arc::as_ptr(&shared) as *mut c_void,
            retain: Some(arc_retain),
            release: Some(arc_release),
            copy_description: None,
            equal: None,
            hash: None,
            schedule: None,
            cancel: None,
            perform: Some(perform_present),
        };
        let source = unsafe { CFRunLoopSourceCreate(std::ptr::null(), 0, &mut ctx) };
        if source.is_null() {
            unsafe {
                host_view
                    .class()
                    .instance_variable(STATE_IVAR)
                    .expect("CinlumVideoHostView ivar")
                    .load_ptr::<*mut c_void>(&host_view)
                    .write(std::ptr::null_mut());
            }
            shared.main.lock().unwrap().alive = false;
            anyhow::bail!("Failed to create CFRunLoopSource for video presentation");
        }
        unsafe {
            CFRunLoopAddSource(main_rl, source, kCFRunLoopCommonModes);
        }
        *shared.runloop.lock().unwrap() = Some(RunLoopSourceHandle { source, main_rl });

        Ok(Self {
            native_view,
            presenter: MacVideoPresenter { shared },
            host_view,
            video_layer,
            last_layout: VideoLayoutParams::default(),
        })
    }

    pub fn native_view(&self) -> gpui::NativeView {
        self.native_view.clone()
    }

    pub fn presenter(&self) -> MacVideoPresenter {
        self.presenter.clone()
    }

    pub fn sync_layout(
        &mut self,
        params: VideoLayoutParams,
        background: gpui::Rgba,
        cx: &mut gpui::App,
    ) {
        self.native_view.set_background(background, cx);
        if params == self.last_layout {
            return;
        }
        self.last_layout = params;
        {
            let mut pending = self.presenter.shared.pending.lock().unwrap();
            pending.layout = params;
            pending.layout_dirty = true;
        }
        apply_pending_on_main(&self.presenter.shared);
    }

    pub fn seed_surface(&self, surface: Option<SharedIOSurface>) {
        if let Some(surface) = surface {
            {
                let mut pending = self.presenter.shared.pending.lock().unwrap();
                pending.surface_size = (surface.width(), surface.height());
                pending.surface = Some(surface);
                pending.clear = false;
            }
            apply_pending_on_main(&self.presenter.shared);
        } else {
            self.clear();
        }
    }

    pub fn clear(&self) {
        {
            let mut pending = self.presenter.shared.pending.lock().unwrap();
            pending.surface = None;
            pending.surface_size = (0, 0);
            pending.clear = true;
        }
        apply_pending_on_main(&self.presenter.shared);
    }
}

impl Drop for MacVideoSurface {
    fn drop(&mut self) {
        // Detach the ivar and main-thread pointers first so neither AppKit layout
        // nor any pending runloop callback can touch the view/layer after teardown.
        unsafe {
            self.host_view
                .class()
                .instance_variable(STATE_IVAR)
                .expect("CinlumVideoHostView ivar")
                .load_ptr::<*mut c_void>(&self.host_view)
                .write(std::ptr::null_mut());
            let nil: *mut AnyObject = std::ptr::null_mut();
            let _: () = msg_send![&*self.video_layer, setContents: nil];
        }
        {
            let mut main = self.presenter.shared.main.lock().unwrap();
            main.alive = false;
            main.host_view = std::ptr::null_mut();
            main.video_layer = std::ptr::null_mut();
        }
        if let Some(handle) = self.presenter.shared.runloop.lock().unwrap().take() {
            unsafe {
                CFRunLoopRemoveSource(handle.main_rl, handle.source, kCFRunLoopCommonModes);
                CFRunLoopSourceInvalidate(handle.source);
                CFRelease(handle.source);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn video_layer_rect_avoids_double_letterboxing_on_aspect_change() {
        // Wide 2:1 surface containing a 1:1 square picture displayed in a 100x100 square view.
        let (x, y, w, h) = video_layer_rect(
            100.0,
            100.0,
            (2000, 1000),
            VideoLayoutParams {
                fit: VideoFit::Fit,
                zoom: 1.0,
                video_aspect: Some(1.0),
                corner_radius: 0.0,
            },
        );
        assert!(approx(w, 200.0) && approx(h, 100.0));
        assert!(approx(x, -50.0) && approx(y, 0.0));

        // 16:9 surface containing 2.39:1 cinema video resized to a 239x100 ultrawide view.
        let (x, y, w, h) = video_layer_rect(
            239.0,
            100.0,
            (1920, 1080),
            VideoLayoutParams {
                fit: VideoFit::Fit,
                zoom: 1.0,
                video_aspect: Some(2.39),
                corner_radius: 0.0,
            },
        );
        let sa = 1920.0 / 1080.0;
        let expected_h = 100.0 * (2.39 / sa);
        assert!(approx(h, expected_h));
        assert!(approx(w, expected_h * sa));
        assert!(approx(x, (239.0 - w) * 0.5) && approx(y, (100.0 - h) * 0.5));
    }

    #[test]
    fn video_layer_rect_supports_fill_stretch_and_zoom() {
        let (_, _, w, h) = video_layer_rect(
            1000.0,
            500.0,
            (1920, 1080),
            VideoLayoutParams {
                fit: VideoFit::Stretch,
                zoom: 1.5,
                video_aspect: Some(16.0 / 9.0),
                corner_radius: 0.0,
            },
        );
        assert!(approx(w, 1500.0) && approx(h, 750.0));

        let (_, _, w, h) = video_layer_rect(
            1000.0,
            1000.0,
            (1920, 1080),
            VideoLayoutParams {
                fit: VideoFit::Fill,
                zoom: 1.0,
                video_aspect: Some(16.0 / 9.0),
                corner_radius: 0.0,
            },
        );
        assert!(approx(h, 1000.0) && approx(w, 1000.0 * (1920.0 / 1080.0)));
    }
}
