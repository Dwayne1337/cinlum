//! Offscreen macOS OpenGL render target for libmpv's GPU processing and GLSL presets.
//! The final frame still goes through GPUI, so controls and video share one native scene.
use std::ffi::{c_char, c_int, c_void};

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
    fn glFinish();
}
unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

pub unsafe extern "C" fn get_proc_address(_: *mut c_void, name: *const c_char) -> *mut c_void {
    unsafe { dlsym((-2isize) as *mut c_void, name) }
}

pub struct GlTarget {
    context: *mut c_void,
    framebuffer: u32,
    texture: u32,
    width: u32,
    height: u32,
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
            Some(Self {
                context,
                framebuffer,
                texture,
                width: 0,
                height: 0,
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
            glBindFramebuffer(0x8D40, self.framebuffer);
            if self.width != width || self.height != height {
                // libmpv also uses this context. Isolate errors from this allocation.
                while glGetError() != 0 {}
                glBindTexture(0x0DE1, self.texture);
                glTexParameteri(0x0DE1, 0x2801, 0x2601);
                glTexParameteri(0x0DE1, 0x2800, 0x2601);
                glTexImage2D(
                    0x0DE1,
                    0,
                    0x8058,
                    width as i32,
                    height as i32,
                    0,
                    0x1908,
                    0x1401,
                    std::ptr::null(),
                );
                // An old, complete attachment can survive a failed texture resize.
                if glGetError() != 0 {
                    self.width = 0;
                    self.height = 0;
                    return None;
                }
                glFramebufferTexture2D(0x8D40, 0x8CE0, 0x0DE1, self.texture, 0);
                if glCheckFramebufferStatus(0x8D40) != 0x8CD5 {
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
    pub fn read(&self, bytes: &mut [u8]) -> anyhow::Result<()> {
        check_readback(self.width, self.height, bytes.len())?;
        unsafe {
            // Isolate this readback from previous libmpv calls on the context.
            while glGetError() != 0 {}
            glBindFramebuffer(0x8D40, self.framebuffer);
            glPixelStorei(0x0D05, 1);
            glReadPixels(
                0,
                0,
                self.width as i32,
                self.height as i32,
                0x80E1,
                0x1401,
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
        glFramebufferTexture2D(0x8D40, 0x8CE0, 0x0DE1, 0, 0);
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
