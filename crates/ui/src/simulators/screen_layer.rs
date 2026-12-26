//! The simulator's screen as a native Core Animation layer (macOS), mounted
//! beneath GPUI's overlay plane like the Browser's page. Decoded pictures go
//! from the decoder thread straight into the layer: a new frame costs no
//! GPUI render, the main thread stays free for input, and Core Animation
//! shows it at the next display refresh, as Simulator.app shows its screen.
//! GPUI only places the layer (on present, following the pane's animated
//! mask) and says when it is on screen.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::Mutex;

use gpui::{Bounds, Pixels, Window};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, class, define_class, msg_send};
use objc2_app_kit::{NSView, NSWindowOrderingMode};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use raw_window_handle::RawWindowHandle;

use super::videotoolbox::Picture;

unsafe extern "C" {
    fn CVPixelBufferGetIOSurface(buffer: core_video::pixel_buffer::CVPixelBufferRef)
    -> *mut c_void;
}

// Pointer events pass through to GPUI, which maps them onto the device.
define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "HalterioSimulatorScreenView"]
    struct ScreenHostView;
    impl ScreenHostView {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            std::ptr::null_mut()
        }
    }
);

/// The decoder thread's side: shows pictures in the layer.
pub struct LayerSink {
    video: Retained<AnyObject>,
    /// The last few pictures, so no IOSurface is recycled while Core
    /// Animation may still show it.
    recent: Mutex<VecDeque<Picture>>,
}

// SAFETY: Core Animation layers may be changed from any thread inside an
// explicit transaction; that is the only use off the main thread.
unsafe impl Send for LayerSink {}
unsafe impl Sync for LayerSink {}

impl LayerSink {
    /// Show `picture` (BGRA, upright) at the next display refresh.
    pub fn show(&self, picture: &Picture) {
        use core_foundation::base::TCFType as _;
        // SAFETY: a live pixel buffer; its IOSurface is retained by the layer.
        unsafe {
            let surface = CVPixelBufferGetIOSurface(picture.0.as_concrete_TypeRef());
            if surface.is_null() {
                return;
            }
            transaction(|| {
                let _: () = msg_send![&*self.video, setContents: surface as *mut AnyObject];
            });
        }
        if let Ok(mut recent) = self.recent.lock() {
            recent.push_back(picture.clone());
            while recent.len() > 3 {
                recent.pop_front();
            }
        }
    }

    /// Forget the picture, so the next device starts blank.
    pub fn clear(&self) {
        // SAFETY: as `show`.
        unsafe {
            transaction(|| {
                let _: () = msg_send![&*self.video, setContents: std::ptr::null_mut::<AnyObject>()];
            });
        }
        if let Ok(mut recent) = self.recent.lock() {
            recent.clear();
        }
    }
}

/// Run `change` in an explicit, unanimated Core Animation transaction.
unsafe fn transaction(change: impl FnOnce()) {
    unsafe {
        let _: () = msg_send![class!(CATransaction), begin];
        let _: () = msg_send![class!(CATransaction), setDisableActions: true];
        change();
        let _: () = msg_send![class!(CATransaction), commit];
    }
}

/// Where the screen goes this frame, in window points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// The fitted picture.
    pub screen: Bounds<Pixels>,
    /// The part of the window the pane may draw in (its animated mask).
    pub mask: Bounds<Pixels>,
}

/// The main thread's side: mounts, places and hides the layer.
pub struct ScreenLayer {
    host: Retained<ScreenHostView>,
    parent: Retained<NSView>,
    sink: std::sync::Arc<LayerSink>,
    placed: std::cell::Cell<Option<Placement>>,
    shown: std::cell::Cell<bool>,
}

impl ScreenLayer {
    /// Mount a hidden layer in `window`, beneath GPUI's overlay plane.
    pub fn mount(window: &Window) -> Result<Self, String> {
        let mtm = MainThreadMarker::new().ok_or("the screen layer needs the main thread")?;
        let handle =
            raw_window_handle::HasWindowHandle::window_handle(window).map_err(|e| e.to_string())?;
        let parent = match handle.as_raw() {
            RawWindowHandle::AppKit(handle) => handle.ns_view.as_ptr() as *mut NSView,
            _ => return Err("not an AppKit window".into()),
        };
        // SAFETY: GPUI's content view, alive as long as its window.
        let parent = unsafe { Retained::retain(parent) }.ok_or("the window has no view")?;
        window.enable_scene_overlay().map_err(|e| e.to_string())?;

        let host: Retained<ScreenHostView> =
            unsafe { msg_send![ScreenHostView::alloc(mtm), initWithFrame: NSRect::ZERO] };
        host.setWantsLayer(true);
        host.setHidden(true);
        let video: Retained<AnyObject> = unsafe { msg_send![class!(CALayer), new] };
        // SAFETY: plain CALayer configuration on the main thread.
        unsafe {
            let layer: *mut AnyObject = msg_send![&*host, layer];
            let _: () = msg_send![layer, setMasksToBounds: true];
            let _: () = msg_send![&*video, setMasksToBounds: true];
            let _: () = msg_send![&*video, setCornerRadius: 10.0_f64];
            let gravity = objc2_foundation::NSString::from_str("resize");
            let _: () = msg_send![&*video, setContentsGravity: &*gravity];
            let _: () = msg_send![layer, addSublayer: &*video];
        }
        parent.addSubview(&host);
        for sibling in parent.subviews() {
            if sibling.class().name() == c"GPUIOverlayView" {
                parent.addSubview_positioned_relativeTo(
                    &host,
                    NSWindowOrderingMode::Below,
                    Some(&sibling),
                );
                break;
            }
        }
        Ok(ScreenLayer {
            host,
            parent,
            sink: std::sync::Arc::new(LayerSink {
                video,
                recent: Mutex::new(VecDeque::new()),
            }),
            placed: std::cell::Cell::new(None),
            shown: std::cell::Cell::new(false),
        })
    }

    pub fn sink(&self) -> std::sync::Arc<LayerSink> {
        self.sink.clone()
    }

    /// Place the layer and show it, or hide it (`None`). Called when the
    /// frame that drew the viewer reaches the screen.
    pub fn present(&self, placement: Option<Placement>) {
        let Some(placement) = placement else {
            self.hide();
            return;
        };
        let visible = placement.screen.intersect(&placement.mask);
        let empty = f32::from(visible.size.width) <= 0.0 || f32::from(visible.size.height) <= 0.0;
        if empty {
            self.hide();
            return;
        }
        if self.placed.get() != Some(placement) {
            self.placed.set(Some(placement));
            let flip = |y: f32, height: f32| {
                if self.parent.isFlipped() {
                    f64::from(y)
                } else {
                    self.parent.bounds().size.height - f64::from(y) - f64::from(height)
                }
            };
            let rect = |b: Bounds<Pixels>, y: f64| {
                NSRect::new(
                    NSPoint::new(f64::from(f32::from(b.origin.x)), y),
                    NSSize::new(
                        f64::from(f32::from(b.size.width)),
                        f64::from(f32::from(b.size.height)),
                    ),
                )
            };
            let host = rect(
                visible,
                flip(f32::from(visible.origin.y), f32::from(visible.size.height)),
            );
            // The picture inside the clipped host, in the host's own space
            // (a layer-backed view's layer is not flipped).
            let screen = placement.screen;
            let inner_x = f32::from(screen.origin.x - visible.origin.x);
            let inner_top = f32::from(screen.origin.y - visible.origin.y);
            let inner_y =
                f32::from(visible.size.height) - inner_top - f32::from(screen.size.height);
            // SAFETY: main-thread layout of our own view and layer, without
            // implicit animations.
            unsafe {
                let previous: bool = msg_send![class!(CATransaction), disableActions];
                let _: () = msg_send![class!(CATransaction), setDisableActions: true];
                self.host.setFrame(host);
                let video = NSRect::new(
                    NSPoint::new(f64::from(inner_x), f64::from(inner_y)),
                    NSSize::new(
                        f64::from(f32::from(screen.size.width)),
                        f64::from(f32::from(screen.size.height)),
                    ),
                );
                let _: () = msg_send![&*self.sink.video, setFrame: video];
                let _: () = msg_send![class!(CATransaction), setDisableActions: previous];
            }
        }
        if !self.shown.replace(true) {
            self.host.setHidden(false);
        }
    }

    pub fn hide(&self) {
        if self.shown.replace(false) {
            self.host.setHidden(true);
        }
    }
}

impl Drop for ScreenLayer {
    fn drop(&mut self) {
        self.sink.clear();
        self.host.removeFromSuperview();
    }
}
