use crate::{viewer::Kind, windows::Browsers};
use serde::Deserialize;
use tauri::{Manager, WebviewWindow};

#[derive(Clone, Copy, Deserialize)]
pub struct Region {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Region {
    fn contains(self, x: f64, y: f64) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

#[tauri::command]
pub fn set_image_pinch_region(
    window: WebviewWindow,
    path: String,
    region: Region,
) -> Result<(), String> {
    let browsers = window.state::<Browsers>();
    let document = browsers.get(window.label())?;
    let mut document = document.lock().map_err(|error| error.to_string())?;
    if document.mode == "viewer"
        && document.selection.as_slice() == [path.as_str()]
        && document
            .entries
            .iter()
            .any(|item| item.path == path && matches!(item.viewer_kind, Kind::Image))
    {
        document.image_pinch_region = Some(region);
    }
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn over_image(window: &WebviewWindow, x: f64, y: f64) -> bool {
    window
        .state::<Browsers>()
        .get(window.label())
        .is_ok_and(|document| {
            document.lock().is_ok_and(|document| {
                document
                    .image_pinch_region
                    .is_some_and(|region| region.contains(x, y))
            })
        })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn send_pinch(window: &WebviewWindow, x: f64, y: f64, factor: f64) {
    if x.is_finite() && y.is_finite() && factor.is_finite() && factor > 0.0 && factor != 1.0 {
        let _ = window.eval(format!(
            "document.dispatchEvent(new CustomEvent('layer-image-pinch', {{detail: [{x},{y},{factor}]}}));"
        ));
    }
}

#[cfg(target_os = "macos")]
pub fn install_macos(app: &tauri::AppHandle) {
    use block2::RcBlock;
    use objc2::{rc::Retained, runtime::AnyObject, MainThreadMarker};
    use objc2_app_kit::{NSEvent, NSEventMask, NSWindow};
    use std::{cell::RefCell, ptr::NonNull};

    thread_local! {
        static MONITOR: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
    }

    let app = app.clone();
    let handler = RcBlock::new(move |event: NonNull<NSEvent>| {
        // AppKit invokes the local monitor on its main thread.
        let pinched = unsafe { event.as_ref() };
        let Some(mtm) = MainThreadMarker::new() else {
            return event.as_ptr();
        };
        let Some(native) = pinched.window(mtm) else {
            return event.as_ptr();
        };
        let Some(content) = native.contentView() else {
            return event.as_ptr();
        };
        let target = app.webview_windows().into_values().find(|window| {
            window
                .ns_window()
                .is_ok_and(|pointer| std::ptr::eq(pointer.cast::<NSWindow>(), &*native))
        });
        let Some(target) = target else {
            return event.as_ptr();
        };
        let bounds = content.bounds();
        let position = content.convertPoint_fromView(pinched.locationInWindow(), None);
        let x = position.x - bounds.origin.x;
        let y = position.y - bounds.origin.y;
        let y = if content.isFlipped() {
            y
        } else {
            bounds.size.height - y
        };
        if !over_image(&target, x, y) {
            return event.as_ptr();
        }
        send_pinch(&target, x, y, 1.0 + pinched.magnification());
        // Consume the magnify event so WebKit does not also zoom the whole window.
        std::ptr::null_mut()
    });
    // The callback returns either its original AppKit event or null to consume it.
    let monitor = unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::Magnify, &handler)
    };
    MONITOR.with(|slot| *slot.borrow_mut() = monitor);
}

#[cfg(target_os = "linux")]
pub fn install_linux(window: &WebviewWindow) -> tauri::Result<()> {
    use gtk::prelude::*;
    use std::{cell::Cell, rc::Rc};

    let host = window.clone();
    window.with_webview(move |webview| {
        let widget = webview.inner();
        let gesture = gtk::GestureZoom::new(&widget);
        gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
        let last = Rc::new(Cell::new(1.0));
        let start = last.clone();
        let target = host.clone();
        gesture.connect_begin(move |gesture, _| {
            start.set(1.0);
            let valid = gesture
                .bounding_box_center()
                .is_some_and(|(x, y)| over_image(&target, x, y));
            gesture.set_state(if valid {
                gtk::EventSequenceState::Claimed
            } else {
                gtk::EventSequenceState::Denied
            });
        });
        gesture.connect_scale_changed(move |gesture, scale| {
            let factor = scale / last.replace(scale);
            if let Some((x, y)) = gesture.bounding_box_center() {
                if over_image(&host, x, y) {
                    send_pinch(&host, x, y, factor);
                }
            }
        });
        // Retain the controller for the lifetime of the WebView widget.
        widget.connect_destroy(move |_| {
            let _ = &gesture;
        });
    })
}
