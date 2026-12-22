use std::{cell::RefCell, rc::Rc, sync::Arc};

use cinlum_core::CinlumEngine;
use gpui::{App, Bounds, WindowBounds, WindowHandle, WindowOptions, prelude::*, px, size};
use velorra::ImageCache;

use crate::app::CinlumApp;

#[cfg(target_os = "macos")]
pub fn set_window_controls_visible(window: &gpui::Window, visible: bool) {
    velorra::set_window_controls_visible(
        window,
        visible,
        velorra::WindowControlsPosition::default(),
    );
}

/// Share GPUI's platform so mouse movement restores the cursor through its normal input path.
pub struct PlayerCursor(pub Rc<dyn gpui::Platform>);
impl gpui::Global for PlayerCursor {}

pub fn hide_idle_player_cursor(window: &gpui::Window, cx: &App) {
    if pointer_over_window(window) {
        cx.global::<PlayerCursor>()
            .0
            .hide_cursor_until_mouse_moves();
    }
}

#[cfg(not(target_os = "macos"))]
fn pointer_over_window(window: &gpui::Window) -> bool {
    window.is_window_hovered()
}

// GPUI reports keyboard focus as hover on macOS, even with the pointer outside the app.
#[cfg(target_os = "macos")]
fn pointer_over_window(window: &gpui::Window) -> bool {
    use objc2::MainThreadOnly;
    use objc2_app_kit::{NSEvent, NSView, NSWindow};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return false;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return false;
    };
    // SAFETY: GPUI owns the live AppKit view for this borrow on the UI thread.
    let view = unsafe { &*handle.ns_view.cast::<NSView>().as_ptr() };
    view.window().is_some_and(|native| {
        native.windowNumber()
            == NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(
                NSEvent::mouseLocation(),
                0,
                view.mtm(),
            )
    })
}

type OpenResult = Result<WindowHandle<CinlumApp>, String>;
#[derive(Default)]
struct OpeningWindow {
    waiters: Option<Vec<tokio::sync::oneshot::Sender<OpenResult>>>,
    activate: bool,
}

/// Application services outlive individual windows on macOS.
#[derive(Clone)]
pub struct DesktopWindows {
    engine: Arc<CinlumEngine>,
    images: Arc<ImageCache>,
    runtime: tokio::runtime::Handle,
    opening: Rc<RefCell<OpeningWindow>>,
}

fn main_window_min_size(initial: gpui::Size<gpui::Pixels>) -> gpui::Size<gpui::Pixels> {
    let minimum = size(px(1080.), px(760.));
    if cfg!(target_os = "windows") {
        // Bounds::centered already fits the work area. A larger minimum pushes
        // the right-hand caption buttons off screen on small or scaled displays.
        minimum.min(&initial)
    } else {
        minimum
    }
}

#[test]
fn window_minimum_respects_the_windows_work_area() {
    let normal = size(px(1080.), px(760.));
    assert_eq!(main_window_min_size(size(px(1360.), px(860.))), normal);
    let compact = size(px(1024.), px(720.));
    let scaled = size(px(1280.), px(688.));
    if cfg!(target_os = "windows") {
        assert_eq!(main_window_min_size(compact), compact);
        assert_eq!(main_window_min_size(scaled), size(px(1080.), px(688.)));
    } else {
        assert_eq!(main_window_min_size(compact), normal);
    }
}

impl DesktopWindows {
    pub fn new(
        engine: Arc<CinlumEngine>,
        images: Arc<ImageCache>,
        runtime: tokio::runtime::Handle,
    ) -> Self {
        Self {
            engine,
            images,
            runtime,
            opening: Default::default(),
        }
    }

    pub fn show(&self, activate: bool, cx: &mut App) {
        let opening = self.open(activate, cx);
        cx.spawn(async move |_| {
            if let Err(error) = opening.await {
                eprintln!("Couldn't open Cinlum window: {error:#}");
            }
        })
        .detach();
    }

    pub fn open(
        &self,
        activate: bool,
        cx: &mut App,
    ) -> gpui::Task<gpui::Result<WindowHandle<CinlumApp>>> {
        if let Some(handle) = cx
            .windows()
            .into_iter()
            .find_map(|window| window.downcast::<CinlumApp>())
        {
            let result = handle.update(cx, |app, window, cx| {
                app.video_return_from_pip(cx);
                crate::views::floating_player::show_main_window(window);
                if activate {
                    window.activate_window();
                }
            });
            return gpui::Task::ready(result.map(|_| handle));
        }

        // Startup, reopen and URL callbacks can arrive before GPUI registers the
        // asynchronously created window. All requests must await the same opening.
        {
            let mut opening = self.opening.borrow_mut();
            opening.activate |= activate;
            if let Some(waiters) = &mut opening.waiters {
                let (sender, receiver) = tokio::sync::oneshot::channel();
                waiters.push(sender);
                return cx.spawn(async move |_| {
                    receiver
                        .await
                        .map_err(|_| anyhow::anyhow!("Window opening was cancelled"))?
                        .map_err(anyhow::Error::msg)
                });
            }
            opening.waiters = Some(Vec::new());
        }
        let engine = Arc::clone(&self.engine);
        let images = Arc::clone(&self.images);
        let runtime = self.runtime.clone();
        let bounds = Bounds::centered(None, size(px(1360.), px(860.)), cx);
        let task = cx.open_window(
            WindowOptions {
                focus: activate,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(main_window_min_size(bounds.size)),
                app_id: Some("com.cinlum.desktop".into()),
                ..velorra::window_options("Cinlum")
            },
            move |window, cx| {
                let view = cx.new(|cx| CinlumApp::new(engine, images, runtime, window, cx));
                window.focus(&view.read(cx).focus_handle.clone(), cx);
                window.on_window_should_close(cx, |_, cx| {
                    // Closing the main window follows the same graceful shutdown as Quit.
                    // Keep the view alive until its quit observer stops playback and saves progress.
                    cx.quit();
                    false
                });
                view
            },
        );
        let pending = self.opening.clone();
        cx.spawn(async move |cx| {
            let result = task.await;
            let (waiters, activate) = {
                let mut opening = pending.borrow_mut();
                let activate = std::mem::take(&mut opening.activate);
                (opening.waiters.take().unwrap_or_default(), activate)
            };
            if activate && let Ok(handle) = &result {
                let _ = handle.update(cx, |_, window, _| window.activate_window());
            }
            for waiter in waiters {
                let _ = waiter.send(
                    result
                        .as_ref()
                        .map(|handle| *handle)
                        .map_err(|error| error.to_string()),
                );
            }
            result
        })
    }
}
