//! Offscreen macOS OpenGL render target for libmpv's GPU processing and GLSL presets.
//! Supports both zero-copy IOSurface-backed framebuffers for Core Animation presentation
//! and CPU readback for tests and diagnostics.
use std::ffi::{c_char, c_int, c_void};

const GL_FRAMEBUFFER: u32 = 0x8D40;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_TEXTURE_RECTANGLE: u32 = 0x84F5;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_TEXTURE_WRAP_S: u32 = 0x2802;
const GL_TEXTURE_WRAP_T: u32 = 0x2803;
const GL_LINEAR: c_int = 0x2601;
const GL_CLAMP_TO_EDGE: c_int = 0x812F;
const GL_RGBA: u32 = 0x1908;
const GL_RGBA8: c_int = 0x8058;
const GL_BGRA: u32 = 0x80E1;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_UNSIGNED_INT_8_8_8_8_REV: u32 = 0x8367;
const GL_PACK_ALIGNMENT: u32 = 0x0D05;
const IOSURFACE_PIXEL_FORMAT_BGRA: i32 = 0x4247_5241; // 'BGRA'
const IOSURFACE_LOCK_READ_ONLY: u32 = 0x0000_0001;
const CF_NUMBER_SINT32_TYPE: isize = 3;
const SURFACE_RING_LEN: usize = 3;

#[link(name = "OpenGL", kind = "framework")]
unsafe extern "C" {
    fn CGLChoosePixelFormat(
        attributes: *const u32,
        format: *mut *mut c_void,
        count: *mut c_int,
    ) -> c_int;
    fn CGLDestroyPixelFormat(format: *mut c_void) -> c_int;
    fn CGLCreateContext(
        format: *mut c_void,
        share: *mut c_void,
        context: *mut *mut c_void,
    ) -> c_int;
    fn CGLSetCurrentContext(context: *mut c_void) -> c_int;
    fn CGLDestroyContext(context: *mut c_void) -> c_int;
    fn CGLTexImageIOSurface2D(
        ctx: *mut c_void,
        target: u32,
        internal_format: u32,
        width: c_int,
        height: c_int,
        format: u32,
        ty: u32,
        io_surface: *mut c_void,
        plane: u32,
    ) -> c_int;
    fn glGenFramebuffers(n: c_int, ids: *mut u32);
    fn glDeleteFramebuffers(n: c_int, ids: *const u32);
    fn glBindFramebuffer(target: u32, id: u32);
    fn glGetError() -> u32;
    fn glCheckFramebufferStatus(target: u32) -> u32;
    fn glFramebufferTexture2D(
        target: u32,
        attachment: u32,
        texture_target: u32,
        texture: u32,
        level: c_int,
    );
    fn glGenTextures(n: c_int, ids: *mut u32);
    fn glDeleteTextures(n: c_int, ids: *const u32);
    fn glBindTexture(target: u32, id: u32);
    fn glTexImage2D(
        target: u32,
        level: c_int,
        internal: c_int,
        width: c_int,
        height: c_int,
        border: c_int,
        format: u32,
        kind: u32,
        data: *const c_void,
    );
    fn glTexParameteri(target: u32, name: u32, value: c_int);
    fn glReadPixels(
        x: c_int,
        y: c_int,
        width: c_int,
        height: c_int,
        format: u32,
        kind: u32,
        data: *mut c_void,
    );
    fn glPixelStorei(name: u32, value: c_int);
    fn glFlush();
    fn glFinish();
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFDictionaryCreate(
        allocator: *const c_void,
        keys: *const *const c_void,
        values: *const *const c_void,
        num_values: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> *mut c_void;
    fn CFNumberCreate(
        allocator: *const c_void,
        the_type: isize,
        value_ptr: *const c_void,
    ) -> *mut c_void;
    fn CFRetain(cf: *const c_void) -> *const c_void;
    fn CFRelease(cf: *const c_void);
}

#[link(name = "IOSurface", kind = "framework")]
unsafe extern "C" {
    static kIOSurfaceWidth: *const c_void;
    static kIOSurfaceHeight: *const c_void;
    static kIOSurfaceBytesPerElement: *const c_void;
    static kIOSurfaceBytesPerRow: *const c_void;
    static kIOSurfacePixelFormat: *const c_void;
    fn IOSurfaceCreate(properties: *const c_void) -> *mut c_void;
    fn IOSurfaceLock(surface: *mut c_void, options: u32, seed: *mut u32) -> c_int;
    fn IOSurfaceUnlock(surface: *mut c_void, options: u32, seed: *mut u32) -> c_int;
    fn IOSurfaceGetBaseAddress(surface: *mut c_void) -> *mut c_void;
    fn IOSurfaceGetBytesPerRow(surface: *mut c_void) -> usize;
    fn IOSurfaceGetWidth(surface: *mut c_void) -> usize;
    fn IOSurfaceGetHeight(surface: *mut c_void) -> usize;
}

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

pub unsafe extern "C" fn get_proc_address(_: *mut c_void, name: *const c_char) -> *mut c_void {
    unsafe { dlsym((-2isize) as *mut c_void, name) }
}

/// Thread-safe retained handle to a macOS `IOSurfaceRef` for zero-copy GPU presentation.
pub struct SharedIOSurface {
    raw: *mut c_void,
    width: u32,
    height: u32,
}

// IOSurfaceRef is a CoreFoundation kernel-backed surface safe to retain, share,
// and hand to Core Animation across threads.
unsafe impl Send for SharedIOSurface {}
unsafe impl Sync for SharedIOSurface {}

impl SharedIOSurface {
    fn create(width: u32, height: u32) -> Option<Self> {
        let w = i32::try_from(width).ok().filter(|&v| v > 0)?;
        let h = i32::try_from(height).ok().filter(|&v| v > 0)?;
        let bytes_per_element: i32 = 4;
        // 64-byte row alignment matches Apple Silicon cache lines and GPU texture pitch.
        let bytes_per_row = w.checked_mul(bytes_per_element)?.checked_add(63)? & !63;
        let pixel_format = IOSURFACE_PIXEL_FORMAT_BGRA;
        unsafe {
            let cf_w = CFNumberCreate(
                std::ptr::null(),
                CF_NUMBER_SINT32_TYPE,
                (&w as *const i32).cast(),
            );
            let cf_h = CFNumberCreate(
                std::ptr::null(),
                CF_NUMBER_SINT32_TYPE,
                (&h as *const i32).cast(),
            );
            let cf_bpe = CFNumberCreate(
                std::ptr::null(),
                CF_NUMBER_SINT32_TYPE,
                (&bytes_per_element as *const i32).cast(),
            );
            let cf_bpr = CFNumberCreate(
                std::ptr::null(),
                CF_NUMBER_SINT32_TYPE,
                (&bytes_per_row as *const i32).cast(),
            );
            let cf_fmt = CFNumberCreate(
                std::ptr::null(),
                CF_NUMBER_SINT32_TYPE,
                (&pixel_format as *const i32).cast(),
            );
            if cf_w.is_null()
                || cf_h.is_null()
                || cf_bpe.is_null()
                || cf_bpr.is_null()
                || cf_fmt.is_null()
            {
                for ptr in [cf_w, cf_h, cf_bpe, cf_bpr, cf_fmt] {
                    if !ptr.is_null() {
                        CFRelease(ptr);
                    }
                }
                return None;
            }
            let keys = [
                kIOSurfaceWidth,
                kIOSurfaceHeight,
                kIOSurfaceBytesPerElement,
                kIOSurfaceBytesPerRow,
                kIOSurfacePixelFormat,
            ];
            let values: [*const c_void; 5] = [cf_w, cf_h, cf_bpe, cf_bpr, cf_fmt];
            let dict = CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                keys.len() as isize,
                &kCFTypeDictionaryKeyCallBacks,
                &kCFTypeDictionaryValueCallBacks,
            );
            for ptr in [cf_w, cf_h, cf_bpe, cf_bpr, cf_fmt] {
                CFRelease(ptr);
            }
            if dict.is_null() {
                return None;
            }
            let raw = IOSurfaceCreate(dict);
            CFRelease(dict);
            if raw.is_null() {
                return None;
            }
            Some(Self { raw, width, height })
        }
    }

    pub fn as_ptr(&self) -> *mut c_void {
        self.raw
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    fn lock_bgra(&self) -> Option<LockedBgra<'_>> {
        unsafe {
            if IOSurfaceLock(self.raw, IOSURFACE_LOCK_READ_ONLY, std::ptr::null_mut()) != 0 {
                return None;
            }
            let pixels = LockedBgra {
                surface: self,
                base: IOSurfaceGetBaseAddress(self.raw).cast::<u8>(),
                stride: IOSurfaceGetBytesPerRow(self.raw),
            };
            let width = self.width as usize;
            let height = self.height as usize;
            if pixels.base.is_null()
                || IOSurfaceGetWidth(self.raw) != width
                || IOSurfaceGetHeight(self.raw) != height
                || pixels.stride < width.checked_mul(4)?
                || pixels.stride.checked_mul(height)? > isize::MAX as usize
            {
                return None;
            }
            Some(pixels)
        }
    }

    #[cfg(test)]
    pub fn pixel_bgra(&self, x: usize, y: usize) -> Option<[u8; 4]> {
        if x >= self.width as usize || y >= self.height as usize {
            return None;
        }
        Some(self.lock_bgra()?.row(y).as_chunks::<4>().0[x])
    }

    pub fn screenshot_frame(&self) -> Option<std::sync::Arc<gpui::RenderImage>> {
        let mut bytes = Vec::with_capacity(self.width as usize * self.height as usize * 4);
        {
            let pixels = self.lock_bgra()?;
            for y in 0..self.height as usize {
                bytes.extend_from_slice(pixels.row(y));
            }
        }
        crate::mpv::opaque_video_frame(self.width, self.height, bytes)
    }

    /// Samples a sparse grid of BGRA pixels directly from the unified-memory IOSurface
    /// to compute the ambient letterbox tint without reading back the full frame.
    pub fn sample_ambient_rgba(&self) -> Option<u32> {
        let pixels = self.lock_bgra()?;
        let mut red = 0u64;
        let mut green = 0u64;
        let mut blue = 0u64;
        let mut count = 0u64;
        let height = self.height as usize;
        let step_y = (height / 12).max(1);
        let step_x = (self.width as usize / 16).max(1);
        for y in (step_y / 2..height).step_by(step_y) {
            for px in pixels
                .row(y)
                .as_chunks::<4>()
                .0
                .iter()
                .skip(step_x / 2)
                .step_by(step_x)
            {
                blue += px[0] as u64;
                green += px[1] as u64;
                red += px[2] as u64;
                count += 1;
            }
        }
        (count > 0).then(|| {
            (((red / count) as u32) << 24)
                | (((green / count) as u32) << 16)
                | (((blue / count) as u32) << 8)
                | 0xB0
        })
    }
}

struct LockedBgra<'a> {
    surface: &'a SharedIOSurface,
    base: *const u8,
    stride: usize,
}

impl LockedBgra<'_> {
    fn row(&self, y: usize) -> &[u8] {
        assert!(y < self.surface.height as usize);
        // The lock keeps the mapping valid, and lock_bgra checked the pitch and dimensions.
        unsafe {
            std::slice::from_raw_parts(
                self.base.add(y * self.stride),
                self.surface.width as usize * 4,
            )
        }
    }
}

impl Drop for LockedBgra<'_> {
    fn drop(&mut self) {
        unsafe {
            IOSurfaceUnlock(
                self.surface.raw,
                IOSURFACE_LOCK_READ_ONLY,
                std::ptr::null_mut(),
            );
        }
    }
}

#[test]
fn native_screenshot_uses_visible_rows_without_a_cpu_frame() {
    let surface = SharedIOSurface::create(1, 2).unwrap();
    let paint = |top: [u8; 4], bottom: [u8; 4]| unsafe {
        let raw = surface.as_ptr();
        assert_eq!(IOSurfaceLock(raw, 0, std::ptr::null_mut()), 0);
        let base = IOSurfaceGetBaseAddress(raw).cast::<u8>();
        let stride = IOSurfaceGetBytesPerRow(raw);
        assert!(!base.is_null() && stride > 4);
        base.cast::<[u8; 4]>().write(top);
        base.add(stride).cast::<[u8; 4]>().write(bottom);
        assert_eq!(IOSurfaceUnlock(raw, 0, std::ptr::null_mut()), 0);
    };
    // Padded BGRA rows, with an unused alpha channel as in bgr0 video.
    paint([0, 0, 255, 0], [255, 0, 0, 0]);
    let frame = surface
        .screenshot_frame()
        .expect("native video must support screenshots without a GPUI frame");
    // The renderer can recycle this slot before the background PNG encoder runs.
    paint([0, 255, 0, 0], [0, 255, 0, 0]);
    let next = surface.screenshot_frame().unwrap();
    assert_eq!(next.as_bytes(0).unwrap(), &[0, 255, 0, 255, 0, 255, 0, 255]);
    let size = frame.size(0);
    assert_eq!((size.width.0, size.height.0), (1, 2));
    assert_eq!(
        frame.as_bytes(0).unwrap(),
        &[0, 0, 255, 255, 255, 0, 0, 255]
    );
}

impl Clone for SharedIOSurface {
    fn clone(&self) -> Self {
        unsafe {
            CFRetain(self.raw);
        }
        Self {
            raw: self.raw,
            width: self.width,
            height: self.height,
        }
    }
}

impl Drop for SharedIOSurface {
    fn drop(&mut self) {
        unsafe {
            CFRelease(self.raw);
        }
    }
}

struct SurfaceSlot {
    framebuffer: u32,
    texture: u32,
    surface: Option<SharedIOSurface>,
}

pub struct GlTarget {
    context: *mut c_void,
    framebuffer: u32,
    texture: u32,
    width: u32,
    height: u32,
    ring: [SurfaceSlot; SURFACE_RING_LEN],
    ring_next: usize,
    last_presented: Option<SharedIOSurface>,
    previous_presented: Option<SharedIOSurface>,
}
unsafe impl Send for GlTarget {}

impl GlTarget {
    pub fn new() -> Option<Self> {
        unsafe {
            let attributes = [99, 0x3200, 73, 8, 24, 11, 8, 0];
            let mut format = std::ptr::null_mut();
            let mut count = 0;
            if CGLChoosePixelFormat(attributes.as_ptr(), &mut format, &mut count) != 0
                || format.is_null()
            {
                return None;
            }
            let mut context = std::ptr::null_mut();
            let error = CGLCreateContext(format, std::ptr::null_mut(), &mut context);
            CGLDestroyPixelFormat(format);
            if error != 0 || context.is_null() {
                return None;
            }
            if CGLSetCurrentContext(context) != 0 {
                CGLDestroyContext(context);
                return None;
            }
            let mut framebuffer = 0;
            let mut texture = 0;
            glGenFramebuffers(1, &mut framebuffer);
            glGenTextures(1, &mut texture);
            let mut ring_fbos = [0u32; SURFACE_RING_LEN];
            let mut ring_texs = [0u32; SURFACE_RING_LEN];
            glGenFramebuffers(SURFACE_RING_LEN as c_int, ring_fbos.as_mut_ptr());
            glGenTextures(SURFACE_RING_LEN as c_int, ring_texs.as_mut_ptr());
            let ring = std::array::from_fn(|i| SurfaceSlot {
                framebuffer: ring_fbos[i],
                texture: ring_texs[i],
                surface: None,
            });
            Some(Self {
                context,
                framebuffer,
                texture,
                width: 0,
                height: 0,
                ring,
                ring_next: 0,
                last_presented: None,
                previous_presented: None,
            })
        }
    }
    pub fn make_current(&self) {
        unsafe {
            CGLSetCurrentContext(self.context);
        }
    }
    pub fn target(&mut self, width: u32, height: u32) -> Option<i32> {
        unsafe {
            if CGLSetCurrentContext(self.context) != 0 {
                return None;
            }
            glBindFramebuffer(GL_FRAMEBUFFER, self.framebuffer);
            if self.width != width || self.height != height {
                // libmpv also uses this context. Isolate errors from this allocation.
                while glGetError() != 0 {}
                glBindTexture(GL_TEXTURE_2D, self.texture);
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
                glTexImage2D(
                    GL_TEXTURE_2D,
                    0,
                    GL_RGBA8,
                    width as i32,
                    height as i32,
                    0,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    std::ptr::null(),
                );
                // An old, complete attachment can survive a failed texture resize.
                if glGetError() != 0 {
                    self.width = 0;
                    self.height = 0;
                    return None;
                }
                glFramebufferTexture2D(
                    GL_FRAMEBUFFER,
                    GL_COLOR_ATTACHMENT0,
                    GL_TEXTURE_2D,
                    self.texture,
                    0,
                );
                if glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE {
                    self.width = 0;
                    self.height = 0;
                    return None;
                }
                self.width = width;
                self.height = height;
            }
            Some(self.framebuffer as i32)
        }
    }

    /// Acquires the next triple-buffered IOSurface FBO matching `(width, height)`.
    /// Call `commit_surface()` after `mpv_render_context_render` to flush and rotate the ring.
    pub fn surface_target(&mut self, width: u32, height: u32) -> Option<(i32, SharedIOSurface)> {
        unsafe {
            if CGLSetCurrentContext(self.context) != 0 {
                return None;
            }
            let slot = &mut self.ring[self.ring_next];
            glBindFramebuffer(GL_FRAMEBUFFER, slot.framebuffer);
            let needs_alloc = slot
                .surface
                .as_ref()
                .is_none_or(|s| s.width() != width || s.height() != height);
            if needs_alloc {
                while glGetError() != 0 {}
                let surface = SharedIOSurface::create(width, height)?;
                glBindTexture(GL_TEXTURE_RECTANGLE, slot.texture);
                glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
                glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
                glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
                glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
                let cgl_err = CGLTexImageIOSurface2D(
                    self.context,
                    GL_TEXTURE_RECTANGLE,
                    GL_RGBA,
                    width as c_int,
                    height as c_int,
                    GL_BGRA,
                    GL_UNSIGNED_INT_8_8_8_8_REV,
                    surface.as_ptr(),
                    0,
                );
                if cgl_err != 0 || glGetError() != 0 {
                    slot.surface = None;
                    return None;
                }
                glFramebufferTexture2D(
                    GL_FRAMEBUFFER,
                    GL_COLOR_ATTACHMENT0,
                    GL_TEXTURE_RECTANGLE,
                    slot.texture,
                    0,
                );
                if glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE {
                    slot.surface = None;
                    return None;
                }
                slot.surface = Some(surface);
            }
            let surface = slot.surface.as_ref()?.clone();
            Some((slot.framebuffer as i32, surface))
        }
    }

    /// Flushes the OpenGL command buffer without stalling the CPU and advances the ring.
    pub fn commit_surface(&mut self, surface: SharedIOSurface) {
        unsafe {
            glFlush();
        }
        self.ring_next = (self.ring_next + 1) % SURFACE_RING_LEN;
        self.previous_presented = self.last_presented.replace(surface);
    }

    /// Returns the previously completed surface (already finished on the GPU) for
    /// non-blocking ambient lighting sampling.
    pub fn previous_surface(&self) -> Option<&SharedIOSurface> {
        self.previous_presented
            .as_ref()
            .or(self.last_presented.as_ref())
    }

    pub fn read(&self, bytes: &mut [u8]) -> anyhow::Result<()> {
        check_readback(self.width, self.height, bytes.len())?;
        unsafe {
            // Isolate this readback from previous libmpv calls on the context.
            while glGetError() != 0 {}
            glBindFramebuffer(GL_FRAMEBUFFER, self.framebuffer);
            glPixelStorei(GL_PACK_ALIGNMENT, 1);
            glReadPixels(
                0,
                0,
                self.width as i32,
                self.height as i32,
                GL_BGRA,
                GL_UNSIGNED_BYTE,
                bytes.as_mut_ptr() as *mut c_void,
            );
            glFinish();
            let error = glGetError();
            anyhow::ensure!(error == 0, "OpenGL readback failed (0x{error:04x})");
        }
        Ok(())
    }
}

fn check_readback(width: u32, height: u32, len: usize) -> anyhow::Result<()> {
    anyhow::ensure!(
        (width as usize)
            .checked_mul(height as usize)
            .and_then(|count| count.checked_mul(4))
            .is_some_and(|required| len >= required),
        "OpenGL readback buffer too small"
    );
    Ok(())
}

#[test]
fn readback_rejects_short_or_overflowing_bgra_buffers() {
    assert!(check_readback(2, 3, 23).is_err());
    assert!(check_readback(2, 3, 24).is_ok());
    assert!(check_readback(2, 3, 25).is_ok());
    assert!(check_readback(u32::MAX, u32::MAX, usize::MAX).is_err());
}
impl Drop for GlTarget {
    fn drop(&mut self) {
        self.make_current();
        self.last_presented = None;
        self.previous_presented = None;
        for slot in &mut self.ring {
            slot.surface = None;
            unsafe {
                glDeleteTextures(1, &slot.texture);
                glDeleteFramebuffers(1, &slot.framebuffer);
            }
        }
        unsafe {
            glDeleteTextures(1, &self.texture);
            glDeleteFramebuffers(1, &self.framebuffer);
            CGLSetCurrentContext(std::ptr::null_mut());
            CGLDestroyContext(self.context);
        }
    }
}

#[test]
#[ignore = "requires a macOS OpenGL context"]
fn incomplete_framebuffer_readback_is_rejected() {
    let mut target = GlTarget::new().unwrap();
    target.target(2, 2).unwrap();
    let mut pixels = [0; 16];
    target.read(&mut pixels).unwrap();
    unsafe {
        glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, 0, 0);
    }
    assert!(target.read(&mut pixels).is_err());
}

#[test]
#[ignore = "requires a macOS OpenGL context"]
fn failed_resize_invalidates_the_cached_dimensions() {
    let mut target = GlTarget::new().unwrap();
    assert!(target.target(32, 32).is_some());
    assert!(target.target(i32::MAX as u32, 32).is_none());
    assert_eq!((target.width, target.height), (0, 0));
    assert!(target.target(32, 32).is_some());
}

#[test]
#[ignore = "requires a macOS OpenGL context"]
fn iosurface_ring_binds_renders_and_samples_without_gl_read_pixels() {
    unsafe extern "C" {
        fn glViewport(x: c_int, y: c_int, w: c_int, h: c_int);
        fn glEnable(cap: u32);
        fn glDisable(cap: u32);
        fn glScissor(x: c_int, y: c_int, w: c_int, h: c_int);
        fn glClearColor(r: f32, g: f32, b: f32, a: f32);
        fn glClear(mask: u32);
    }
    const GL_SCISSOR_TEST: u32 = 0x0C11;
    const GL_COLOR_BUFFER_BIT: u32 = 0x0000_4000;

    let mut target = GlTarget::new().unwrap();
    let mut surfaces = Vec::new();
    for _ in 0..SURFACE_RING_LEN {
        let (fbo, surface) = target.surface_target(64, 32).unwrap();
        assert!(fbo > 0);
        unsafe {
            glViewport(0, 0, 64, 32);
            glEnable(GL_SCISSOR_TEST);
            // OpenGL bottom half (y=0..16): red
            glScissor(0, 0, 64, 16);
            glClearColor(1.0, 0.0, 0.0, 1.0);
            glClear(GL_COLOR_BUFFER_BIT);
            // OpenGL top half (y=16..32): blue
            glScissor(0, 16, 64, 16);
            glClearColor(0.0, 0.0, 1.0, 1.0);
            glClear(GL_COLOR_BUFFER_BIT);
            glDisable(GL_SCISSOR_TEST);
            glFinish();
        }
        target.commit_surface(surface.clone());
        surfaces.push(surface);
    }
    // Triple buffering rotates distinct IOSurface objects.
    assert_ne!(surfaces[0].as_ptr(), surfaces[1].as_ptr());
    assert_ne!(surfaces[1].as_ptr(), surfaces[2].as_ptr());

    // Verify exact IOSurface row-0 vs last-row orientation.
    let s = &surfaces[0];
    unsafe {
        assert_eq!(
            IOSurfaceLock(s.as_ptr(), IOSURFACE_LOCK_READ_ONLY, std::ptr::null_mut()),
            0
        );
        let base = IOSurfaceGetBaseAddress(s.as_ptr()) as *const u8;
        let stride = IOSurfaceGetBytesPerRow(s.as_ptr());
        let top_row = std::slice::from_raw_parts(base, 4);
        let bot_row = std::slice::from_raw_parts(base.add(31 * stride), 4);
        // BGRA byte order: [B, G, R, A]
        // Row 0 in IOSurface corresponds to OpenGL y=0 (red -> [0, 0, 255, 255])!
        assert_eq!(top_row, &[0, 0, 255, 255]);
        assert_eq!(bot_row, &[255, 0, 0, 255]);
        IOSurfaceUnlock(s.as_ptr(), IOSURFACE_LOCK_READ_ONLY, std::ptr::null_mut());
    }
    let ambient = s.sample_ambient_rgba().unwrap();
    // Half red + half blue -> ~127 red, 0 green, ~127 blue, 0xB0 alpha.
    assert!(((ambient >> 24) & 0xFF) > 100);
    assert_eq!((ambient >> 16) & 0xFF, 0);
    assert!(((ambient >> 8) & 0xFF) > 100);
    assert_eq!(ambient & 0xFF, 0xB0);
}
