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
    let result = WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("index.html".into()))
        .title("Layer")
        .inner_size(1100.0, 720.0)
        .min_inner_size(320.0, 440.0)
        .disable_drag_drop_handler()
        .build();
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

pub fn destroyed(window: &tauri::Window) {
    let app = window.app_handle();
    let label = window.label();
    let browsers = app.state::<Browsers>();
    if let Some(owner) = label.strip_prefix("inspector-") {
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
        if last {
            app.exit(0);
        } else if let Some(inspector) = app.get_webview_window(&format!("inspector-{label}")) {
            let _ = inspector.destroy();
        }
    }
}
