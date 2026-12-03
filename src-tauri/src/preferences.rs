use crate::windows::build_with_custom_header;
use std::sync::Mutex;
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, PhysicalSize, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder,
};

const LABEL: &str = "preferences";
const MINIMUM: LogicalSize<u32> = LogicalSize::new(320, 210);

#[derive(Default)]
pub struct BrowserOrigin(Mutex<Option<String>>);

fn is_browser(label: &str) -> bool {
    label == "main" || label.starts_with("files-")
}

pub(crate) fn browser_origin(app: &AppHandle, window: &WebviewWindow) -> String {
    if is_browser(window.label()) {
        return window.label().to_owned();
    }
    app.state::<BrowserOrigin>()
        .0
        .lock()
        .ok()
        .and_then(|origin| origin.clone())
        .filter(|label| app.get_webview_window(label).is_some())
        .unwrap_or_else(|| "main".into())
}

#[tauri::command]
pub async fn open_preferences(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, BrowserOrigin>,
    language: String,
    section: Option<String>,
    bookmark_id: Option<String>,
    bookmark_edit: Option<bool>,
    session_id: Option<String>,
) -> Result<(), String> {
    if is_browser(window.label()) {
        *state.0.lock().map_err(|_| "missing")? = Some(window.label().to_owned());
    }
    let section = section.as_deref().filter(|s| {
        [
            "theme",
            "language",
            "ai",
            "server",
            "launcher",
            "conversion",
        ]
        .contains(s)
    });
    let bookmark = bookmark_id.as_deref().filter(|value| {
        !value.is_empty()
            && value.encode_utf16().count() <= 4096
            && !value.chars().any(char::is_control)
    });
    let edit = bookmark_edit.unwrap_or(false);
    let session = session_id
        .as_deref()
        .filter(|id| uuid::Uuid::parse_str(id).is_ok());
    if let Some(window) = app.get_webview_window(LABEL) {
        if bookmark.is_some() || edit || section == Some("server") && session.is_some() {
            window
                .emit("preferences-bookmark", (bookmark, edit, session))
                .map_err(|error| error.to_string())?;
        } else if let Some(section) = section {
            window
                .emit("preferences-section", section)
                .map_err(|e| e.to_string())?;
        }
        window.unminimize().map_err(|e| e.to_string())?;
        return window.set_focus().map_err(|e| e.to_string());
    }
    let title = match language.as_str() {
        "ja" => "環境設定 · Layer",
        "zh-CN" => "设置 · Layer",
        _ => "Settings · Layer",
    };
    build_with_custom_header(
        WebviewWindowBuilder::new(
            &app,
            LABEL,
            WebviewUrl::App(
                format!(
                    "index.html?panel=preferences&section={}&bookmarkEdit={edit}{}{}",
                    section.unwrap_or("theme"),
                    session.map_or_else(String::new, |id| format!("&session={id}")),
                    bookmark.map_or_else(String::new, |value| {
                        let query: String = url::form_urlencoded::Serializer::new(String::new())
                            .append_pair("bookmark", value)
                            .finish();
                        format!("&{query}")
                    })
                )
                .into(),
            ),
        )
        .title(title)
        .inner_size(620.0, 400.0)
        .min_inner_size(180.0, 160.0),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn fit_preferences_window(
    window: WebviewWindow,
    width: u32,
    height: u32,
) -> Result<f64, String> {
    if window.label() != LABEL {
        return Err("unsupported".into());
    }
    fit_window(&window, LogicalSize::new(width, height)).map_err(|error| error.to_string())
}

fn fit_window(window: &WebviewWindow, requested: LogicalSize<u32>) -> tauri::Result<f64> {
    let scale = window.scale_factor()?;
    let minimum = MINIMUM.to_physical::<u32>(scale);
    let mut size = requested.to_physical::<u32>(scale);
    size.width = size.width.max(minimum.width);
    size.height = size.height.max(minimum.height);
    let inner = window.inner_size()?;
    let monitor = match window.current_monitor()? {
        Some(monitor) => Some(monitor),
        None => window.primary_monitor()?,
    };
    if let Some(monitor) = monitor {
        let area = monitor.work_area();
        let outer = window.outer_size()?;
        let frame = PhysicalSize::new(
            outer.width.saturating_sub(inner.width),
            outer.height.saturating_sub(inner.height),
        );
        let max_inner = PhysicalSize::new(
            area.size.width.saturating_sub(frame.width).max(1),
            area.size.height.saturating_sub(frame.height).max(1),
        );
        size.width = size.width.min(max_inner.width);
        size.height = size.height.min(max_inner.height);

        // AppKit can move the top edge during a resize. Restore the old position
        // after sizing, clamped for the new outer dimensions.
        let original = window.outer_position().ok();
        window.set_min_size(Some(PhysicalSize::new(
            minimum.width.min(max_inner.width),
            minimum.height.min(max_inner.height),
        )))?;
        if size != inner {
            window.set_size(size)?;
        }
        if let Some(original) = original {
            let position = PhysicalPosition::new(
                fit_position(
                    original.x,
                    area.position.x,
                    area.size.width,
                    size.width,
                    frame.width,
                ),
                fit_position(
                    original.y,
                    area.position.y,
                    area.size.height,
                    size.height,
                    frame.height,
                ),
            );
            if position != original || size != inner {
                // Wayland compositors may own placement, even when they support resizing.
                let _ = window.set_position(position);
            }
        }
    } else if size != inner {
        window.set_size(size)?;
    }
    Ok(size.to_logical::<f64>(scale).width)
}

fn fit_position(current: i32, start: i32, available: u32, inner: u32, frame: u32) -> i32 {
    let travel = available.saturating_sub(inner.saturating_add(frame));
    let end = i64::from(start) + i64::from(travel);
    i64::from(current).clamp(i64::from(start), end) as i32
}

#[cfg(test)]
mod tests {
    use super::fit_position;

    #[test]
    fn retains_position_if_window_fits_and_moves_inwards_if_it_grows() {
        assert_eq!(fit_position(70, 20, 800, 400, 10), 70);
        assert_eq!(fit_position(600, 20, 800, 400, 10), 410);
        assert_eq!(fit_position(0, 20, 800, 400, 10), 20);
    }

    #[test]
    fn handles_a_monitor_left_of_primary_and_a_full_width_window() {
        assert_eq!(fit_position(-400, -1280, 1280, 600, 0), -600);
        assert_eq!(fit_position(-600, -1280, 1280, 1260, 20), -1280);
    }
}
