use super::{Document, Snapshot};
use crate::transfer::Clipboard;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

type Doc = Arc<Mutex<Document>>;

struct Drag {
    token: String,
    started: Instant,
    files: Vec<PathBuf>,
}

pub struct Browsers {
    documents: Mutex<HashMap<String, Doc>>,
    pub clipboard: Arc<Mutex<Clipboard>>,
    drag: Mutex<Option<Drag>>,
}

impl Browsers {
    pub fn new(path: PathBuf) -> Self {
        let clipboard = Arc::new(Mutex::new(Clipboard::default()));
        let main = Arc::new(Mutex::new(Document::new(path, clipboard.clone())));
        Self {
            documents: Mutex::new(HashMap::from([("main".into(), main)])),
            clipboard,
            drag: Mutex::new(None),
        }
    }

    pub fn get(&self, owner: &str) -> Result<Doc, String> {
        self.documents
            .lock()
            .map_err(|e| e.to_string())?
            .get(owner)
            .cloned()
            .ok_or_else(|| "missing".into())
    }

    pub fn take_drag(&self, token: &str) -> Result<Vec<PathBuf>, String> {
        let mut slot = self.drag.lock().map_err(|e| e.to_string())?;
        if slot
            .as_ref()
            .is_some_and(|d| d.token == token && d.started.elapsed() < Duration::from_secs(300))
        {
            return Ok(slot.take().unwrap().files);
        }
        Err("missing".into())
    }
}

pub fn owner(label: &str) -> &str {
    label.strip_prefix("inspector-").unwrap_or(label)
}

pub fn emit(app: &AppHandle, label: &str, snapshot: &Snapshot) -> Result<(), String> {
    app.emit(&format!("document-change-{label}"), snapshot)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn new_file_window(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    let browsers = app.state::<Browsers>();
    let source = browsers.get(owner(window.label()))?;
    let (path, mode, hidden) = {
        let doc = source.lock().map_err(|e| e.to_string())?;
        (doc.path().to_owned(), doc.mode.clone(), doc.hidden)
    };
    let label = format!("files-{}", uuid::Uuid::new_v4());
    let mut doc = Document::new(path, browsers.clipboard.clone());
    doc.mode = mode;
    doc.hidden = hidden;
    browsers
        .documents
        .lock()
        .map_err(|e| e.to_string())?
        .insert(label.clone(), Arc::new(Mutex::new(doc)));
    let builder = WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("index.html".into()))
        .title("Layer")
        .inner_size(1100.0, 720.0)
        .min_inner_size(320.0, 440.0)
        .disable_drag_drop_handler();
    let result = build_with_custom_header(builder).and_then(|window| {
        #[cfg(target_os = "linux")]
        if let Err(error) = crate::image_pinch::install_linux(&window) {
            let _ = window.destroy();
            return Err(error);
        }
        let _ = window;
        Ok(())
    });
    if let Err(error) = result {
        browsers
            .documents
            .lock()
            .map_err(|e| e.to_string())?
            .remove(&label);
        return Err(error.to_string());
    }
    Ok(())
}

#[tauri::command]
pub fn begin_file_drag(
    app: AppHandle,
    window: WebviewWindow,
    token: String,
    paths: Vec<String>,
) -> Result<(), String> {
    if uuid::Uuid::parse_str(&token).is_err() || paths.is_empty() {
        return Err("missing".into());
    }
    let browsers = app.state::<Browsers>();
    let state = browsers.get(window.label())?;
    let doc = state.lock().map_err(|e| e.to_string())?;
    let valid: std::collections::HashSet<_> = doc
        .entries
        .iter()
        .filter(|e| doc.hidden || !e.hidden)
        .map(|e| &e.path)
        .collect();
    if paths.iter().any(|p| !valid.contains(p)) {
        return Err("missing".into());
    }
    *browsers.drag.lock().map_err(|e| e.to_string())? = Some(Drag {
        token,
        started: Instant::now(),
        files: paths.into_iter().map(PathBuf::from).collect(),
    });
    Ok(())
}

pub const AI_WINDOW: &str = "ai";

#[tauri::command]
pub async fn open_ai_window(app: AppHandle) -> Result<(), String> {
    let window = match app.get_webview_window(AI_WINDOW) {
        Some(window) => window,
        None => {
            let builder = WebviewWindowBuilder::new(
                &app,
                AI_WINDOW,
                WebviewUrl::App("index.html?panel=ai".into()),
            )
            .title("AI · Layer")
            .inner_size(660.0, 410.0)
            .min_inner_size(320.0, 280.0)
            .center();

            match build_with_custom_header(builder) {
                Ok(window) => window,
                Err(error) => app
                    .get_webview_window(AI_WINDOW)
                    .ok_or_else(|| error.to_string())?,
            }
        }
    };
    window.unminimize().map_err(|e| e.to_string())?;
    window.set_focus().map_err(|e| e.to_string())
}

// Called from command workers. AppKit frame changes run on the main thread.
pub fn build_with_custom_header(
    builder: WebviewWindowBuilder<'_, tauri::Wry, AppHandle>,
) -> tauri::Result<WebviewWindow> {
    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .visible(false);
    #[cfg(not(target_os = "macos"))]
    let builder = builder.decorations(false);

    let window = builder.build()?;
    #[cfg(target_os = "macos")]
    {
        let result = (|| {
            let (sender, receiver) = std::sync::mpsc::channel();
            let host = window.clone();
            window.run_on_main_thread(move || {
                let _ = sender.send(show_with_custom_header_on_main(&host));
            })?;
            receiver
                .recv()
                .map_err(|error| tauri::Error::Anyhow(error.into()))?
        })();
        if let Err(error) = result {
            let _ = window.destroy();
            return Err(error);
        }
    }
    Ok(window)
}

#[cfg(target_os = "macos")]
pub fn show_with_custom_header_on_main(window: &WebviewWindow) -> tauri::Result<()> {
    use objc2_app_kit::{NSWindow, NSWindowButton, NSWindowTitleVisibility};

    let pointer = window.ns_window()?;
    // Tauri owns this NSWindow. Borrow it on the AppKit thread.
    let native = unsafe { &*pointer.cast::<NSWindow>() };
    native.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    for button in [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ] {
        if let Some(control) = native.standardWindowButton(button) {
            control.setHidden(true);
        }
    }
    window.show()
}

pub fn destroyed(window: &tauri::Window) {
    let app = window.app_handle();
    let label = window.label();
    let browsers = app.state::<Browsers>();
    if label == AI_WINDOW {
        if browsers.documents.lock().is_ok_and(|docs| docs.is_empty()) {
            app.exit(0);
        }
    } else if let Some(owner) = label.strip_prefix("inspector-") {
        if let Ok(doc) = browsers.get(owner) {
            if let Ok(mut doc) = doc.lock() {
                doc.inspector = "docked";
                let _ = emit(app, owner, &doc.snapshot());
            }
        }
    } else if label == "main" || label.starts_with("files-") {
        let last = if let Ok(mut docs) = browsers.documents.lock() {
            docs.remove(label);
            docs.is_empty()
        } else {
            false
        };
        if let Some(inspector) = app.get_webview_window(&format!("inspector-{label}")) {
            let _ = inspector.destroy();
        }
        if last && app.get_webview_window(AI_WINDOW).is_none() {
            app.exit(0);
        }
    }
}
