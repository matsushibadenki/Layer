#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ai;
mod color_label;
mod filesystem;
mod fonts;
mod launcher;
mod local_path;
mod transfer;
mod windows;
// Imported engines retain transfer methods for later integration.
#[allow(dead_code)]
mod ftp_client;
mod remote;
#[allow(dead_code)]
mod samba_client;
#[allow(dead_code)]
mod sftp_client;
mod ssh;
#[allow(dead_code)]
mod webdav_client;

use filesystem::{destination, entry, list, preview, rename_without_overwrite, Entry};
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

#[derive(Clone, Serialize)]
struct Place {
    label: &'static str,
    path: String,
}

#[derive(Serialize)]
struct Column {
    path: String,
    name: String,
    entries: Vec<Entry>,
}

#[derive(Serialize)]
struct Snapshot {
    path: String,
    entries: Vec<Entry>,
    columns: Vec<Column>,
    crumbs: Vec<(String, String)>,
    places: Vec<Place>,
    selected: Option<Entry>,
    selection: Vec<String>,
    clipboard_count: usize,
    transfer_error: Option<(String, String)>,
    preview: Option<String>,
    back: bool,
    forward: bool,
    inspector: &'static str,
    mode: String,
    hidden: bool,
    trash: bool,
}

struct Document {
    history: Vec<PathBuf>,
    index: usize,
    entries: Vec<Entry>,
    selection: Vec<String>,
    clipboard: Arc<Mutex<transfer::Clipboard>>,
    preview: Option<String>,
    inspector: &'static str,
    mode: String,
    hidden: bool,
}

impl Document {
    fn new(path: PathBuf, clipboard: Arc<Mutex<transfer::Clipboard>>) -> Self {
        Self {
            entries: list(&path).unwrap_or_default(),
            history: vec![path],
            index: 0,
            selection: vec![],
            clipboard,
            preview: None,
            inspector: "docked",
            mode: "list".into(),
            hidden: false,
        }
    }

    fn path(&self) -> &Path {
        &self.history[self.index]
    }

    fn clear_selection(&mut self) {
        self.selection.clear();
        self.preview = None;
    }

    fn select(&mut self, path: String) -> Result<(), String> {
        let item = self
            .entries
            .iter()
            .find(|item| item.path == path)
            .ok_or("missing")?;
        self.preview = if item.kind == "file" {
            preview(Path::new(&path))
        } else {
            None
        };
        self.selection = vec![path];
        Ok(())
    }

    fn select_many(&mut self, paths: Vec<String>) -> Result<(), String> {
        let available: std::collections::HashSet<_> = self
            .entries
            .iter()
            .filter(|entry| self.hidden || !entry.hidden)
            .map(|entry| entry.path.as_str())
            .collect();
        if paths.iter().any(|p| !available.contains(p.as_str())) {
            return Err("missing".into());
        }
        let mut seen = std::collections::HashSet::new();
        let mut paths: Vec<_> = paths
            .into_iter()
            .filter(|path| seen.insert(path.clone()))
            .collect();
        if paths.len() == 1 {
            return self.select(paths.pop().unwrap());
        }
        self.selection = paths;
        self.preview = None;
        Ok(())
    }

    fn navigate(&mut self, path: PathBuf) -> Result<(), String> {
        if !path.is_absolute() || path.to_str().is_none() {
            return Err("invalidPath".into());
        }
        let entries = list(&path)?;
        if self.path() != path {
            self.history.truncate(self.index + 1);
            self.history.push(path);
            self.index += 1;
        }
        self.entries = entries;
        self.clear_selection();
        Ok(())
    }

    fn step(&mut self, forward: bool) -> Result<(), String> {
        let next = if forward {
            self.index.checked_add(1)
        } else {
            self.index.checked_sub(1)
        };
        if let Some(index) = next.filter(|index| *index < self.history.len()) {
            self.entries = list(&self.history[index])?;
            self.index = index;
            self.clear_selection();
        }
        Ok(())
    }

    fn refresh(&mut self) -> Result<(), String> {
        self.entries = list(self.path())?;
        let available: std::collections::HashSet<_> =
            self.entries.iter().map(|e| &e.path).collect();
        let paths = self
            .selection
            .iter()
            .filter(|p| available.contains(p))
            .cloned()
            .collect();
        self.select_many(paths)?;
        Ok(())
    }

    fn snapshot(&self) -> Snapshot {
        let path = self.path();
        let mut crumbs: Vec<_> = path
            .ancestors()
            .map(|p| {
                (
                    p.to_string_lossy().into_owned(),
                    p.file_name()
                        .unwrap_or(p.as_os_str())
                        .to_string_lossy()
                        .into_owned(),
                )
            })
            .collect();
        crumbs.reverse();
        let mut columns = Vec::new();
        if self.mode == "columns" {
            if let Some(parent) = path.parent() {
                if let Ok(entries) = list(parent) {
                    columns.push(Column {
                        path: parent.to_string_lossy().into_owned(),
                        name: parent
                            .file_name()
                            .unwrap_or(parent.as_os_str())
                            .to_string_lossy()
                            .into_owned(),
                        entries,
                    });
                }
            }
            if let Some(folder) = self.entries.iter().find(|item| {
                item.kind == "folder"
                    && self.selection.as_slice() == std::slice::from_ref(&item.path)
            }) {
                if let Ok(entries) = list(Path::new(&folder.path)) {
                    columns.push(Column {
                        path: folder.path.clone(),
                        name: folder.name.clone(),
                        entries,
                    });
                }
            }
        }
        Snapshot {
            path: path.to_string_lossy().into_owned(),
            crumbs,
            columns,
            entries: self.entries.clone(),
            places: places(path),
            selected: self
                .entries
                .iter()
                .find(|item| self.selection.as_slice() == std::slice::from_ref(&item.path))
                .cloned(),
            selection: self.selection.clone(),
            clipboard_count: self.clipboard.lock().map(|c| c.paths.len()).unwrap_or(0),
            transfer_error: None,
            preview: self.preview.clone(),
            back: self.index > 0,
            forward: self.index + 1 < self.history.len(),
            inspector: self.inspector,
            mode: self.mode.clone(),
            hidden: self.hidden,
            trash: cfg!(target_os = "linux"),
        }
    }
}

fn places(path: &Path) -> Vec<Place> {
    [
        ("home", dirs::home_dir()),
        ("desktop", dirs::desktop_dir()),
        ("documents", dirs::document_dir()),
        ("downloads", dirs::download_dir()),
        ("pictures", dirs::picture_dir()),
        ("music", dirs::audio_dir()),
        ("root", path.ancestors().last().map(Path::to_path_buf)),
    ]
    .into_iter()
    .filter_map(|(label, path)| {
        let path = path
            .filter(|p| p.is_dir())?
            .into_os_string()
            .into_string()
            .ok()?;
        Some(Place { label, path })
    })
    .collect()
}

#[tauri::command]
async fn open_preferences(
    app: AppHandle,
    language: String,
    section: Option<String>,
) -> Result<(), String> {
    let section = section
        .as_deref()
        .filter(|s| ["theme", "language", "ai", "server", "launcher"].contains(s));
    if let Some(window) = app.get_webview_window("preferences") {
        if let Some(section) = section {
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
    WebviewWindowBuilder::new(
        &app,
        "preferences",
        WebviewUrl::App(
            format!(
                "index.html?panel=preferences&section={}",
                section.unwrap_or("theme")
            )
            .into(),
        ),
    )
    .title(title)
    .inner_size(620.0, 400.0)
    .min_inner_size(320.0, 280.0)
    .build()
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
async fn snapshot(app: AppHandle, window: tauri::WebviewWindow) -> Result<Snapshot, String> {
    run(app, windows::owner(window.label()).to_owned(), None, None).await
}

#[tauri::command]
async fn dispatch(
    app: AppHandle,
    window: tauri::WebviewWindow,
    action: String,
    value: Option<String>,
) -> Result<Snapshot, String> {
    run(
        app,
        windows::owner(window.label()).to_owned(),
        Some(action),
        value,
    )
    .await
}

async fn run(
    app: AppHandle,
    owner: String,
    action: Option<String>,
    value: Option<String>,
) -> Result<Snapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let browsers = app.state::<windows::Browsers>();
        let state = browsers.get(&owner)?;
        let inspector = format!("inspector-{owner}");
        let action = action.as_deref().unwrap_or("snapshot");
        // Window creation can invoke callbacks. Keep the document unlocked here.
        if action == "float" {
            if let Some(window) = app.get_webview_window(&inspector) {
                window.set_focus().map_err(|e| e.to_string())?;
            } else {
                WebviewWindowBuilder::new(
                    &app,
                    &inspector,
                    WebviewUrl::App("index.html?panel=inspector".into()),
                )
                .title("Layer · Inspector")
                .inner_size(320.0, 480.0)
                .min_inner_size(260.0, 320.0)
                .build()
                .map_err(|e| e.to_string())?;
            }
        }
        if action == "dock" {
            if let Some(window) = app.get_webview_window(&inspector) {
                window.destroy().map_err(|e| e.to_string())?;
            }
        }
        let mut document = state.lock().map_err(|e| e.to_string())?;
        let value = value.unwrap_or_default();
        let mut transfer_error = None;
        let mut changed_folders = Vec::new();
        match action {
            "snapshot" => {}
            "navigate" => document.navigate(value.into())?,
            "go" => {
                let path =
                    local_path::resolve(&value, document.path(), dirs::home_dir().as_deref())?;
                document.navigate(path)?;
            }
            "back" => document.step(false)?,
            "forward" => document.step(true)?,
            "select" => document.select(value)?,
            "selectMany" => {
                document.select_many(serde_json::from_str(&value).map_err(|_| "invalidPath")?)?
            }
            "copy" | "cut" => {
                if document.selection.is_empty() {
                    return Err("missing".into());
                }
                *document.clipboard.lock().map_err(|e| e.to_string())? = transfer::Clipboard {
                    paths: document.selection.iter().map(PathBuf::from).collect(),
                    cutting: action == "cut",
                };
            }
            "paste" | "dropFiles" => {
                let destination;
                let (completed, error) = if action == "dropFiles" {
                    #[derive(serde::Deserialize)]
                    struct DropRequest {
                        token: String,
                        target: String,
                        moving: bool,
                    }
                    let request: DropRequest =
                        serde_json::from_str(&value).map_err(|_| "invalidPath")?;
                    destination = PathBuf::from(&request.target);
                    if destination != document.path()
                        && !document
                            .entries
                            .iter()
                            .any(|e| e.kind == "folder" && e.path == request.target)
                    {
                        return Err("invalidPath".into());
                    }
                    let mut transfer = transfer::Clipboard {
                        paths: browsers.take_drag(&request.token)?,
                        cutting: request.moving,
                    };
                    if request.moving {
                        changed_folders.extend(
                            transfer
                                .paths
                                .first()
                                .and_then(|p| p.parent())
                                .map(Path::to_owned),
                        );
                    }
                    let result = transfer.paste(&destination);
                    if result.1.is_some() {
                        *document.clipboard.lock().map_err(|e| e.to_string())? = transfer;
                    }
                    result
                } else {
                    destination = document.path().to_owned();
                    let mut clipboard = document.clipboard.lock().map_err(|e| e.to_string())?;
                    if clipboard.paths.is_empty() {
                        return Err("missing".into());
                    }
                    if clipboard.cutting {
                        changed_folders.extend(
                            clipboard
                                .paths
                                .first()
                                .and_then(|p| p.parent())
                                .map(Path::to_owned),
                        );
                    }
                    clipboard.paste(&destination)
                };
                if !completed.is_empty() {
                    changed_folders.push(destination.clone());
                }
                transfer_error = error;
                document.refresh()?;
                if !completed.is_empty() && destination == document.path() {
                    let added: std::collections::HashSet<_> = completed.iter().collect();
                    let paths = document
                        .entries
                        .iter()
                        .filter(|e| {
                            (document.hidden || !e.hidden)
                                && added.contains(&PathBuf::from(&e.path))
                        })
                        .map(|e| e.path.clone())
                        .collect();
                    document.select_many(paths)?;
                }
            }
            "setLabel" => {
                #[derive(serde::Deserialize)]
                struct LabelRequest {
                    paths: Vec<String>,
                    color: String,
                }
                let request: LabelRequest =
                    serde_json::from_str(&value).map_err(|_| "invalidPath")?;
                let value = request.color;
                if request.paths.is_empty() {
                    return Err("missing".into());
                }
                document.select_many(request.paths)?;
                if value != "none" && !color_label::COLORS.contains(&value.as_str()) {
                    return Err("unsupported".into());
                }
                for selected in &document.selection {
                    let path = Path::new(selected);
                    if let Err(error) = color_label::write(path, &value) {
                        let reason = if error.kind() == std::io::ErrorKind::PermissionDenied {
                            "labelDenied"
                        } else {
                            "labelFailed"
                        };
                        transfer_error = Some((
                            path.file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned(),
                            reason.into(),
                        ));
                        break;
                    }
                }
                document.refresh()?;
            }
            "clear" => document.clear_selection(),
            "refresh" => document.refresh()?,
            "mode" if ["list", "grid", "columns"].contains(&value.as_str()) => {
                document.mode = value
            }
            "hidden" => {
                document.hidden = !document.hidden;
                if !document.hidden {
                    let shown: Vec<_> = document
                        .entries
                        .iter()
                        .filter(|e| !e.hidden && document.selection.contains(&e.path))
                        .map(|e| e.path.clone())
                        .collect();
                    document.select_many(shown)?;
                }
            }
            "open" => {
                let item = document
                    .entries
                    .iter()
                    .find(|item| item.path == value)
                    .ok_or("missing")?;
                if item.kind == "folder" {
                    document.navigate(value.into())?;
                } else {
                    // Linux treats executable entries and desktop launchers as files to inspect.
                    let path = Path::new(&value);
                    if !entry(path)?.kind.eq("file") || is_launcher(path)? {
                        return Err("unsupported".into());
                    }
                    open::that_detached(path).map_err(|e| e.to_string())?;
                }
            }
            "mkdir" => {
                let path = destination(document.path(), &value)?;
                fs::create_dir(&path).map_err(|e| e.to_string())?;
                document.refresh()?;
                document.select(path.to_string_lossy().into_owned())?;
            }
            "rename" => {
                let [source] = document.selection.as_slice() else {
                    return Err("missing".into());
                };
                let source = PathBuf::from(source);
                let target = destination(document.path(), &value)?;
                if source != target {
                    if target.symlink_metadata().is_ok() {
                        return Err("exists".into());
                    }
                    rename_without_overwrite(&source, &target)?;
                    document.refresh()?;
                    document.select(target.to_string_lossy().into_owned())?;
                }
            }
            "trash" => {
                let [path] = document.selection.as_slice() else {
                    return Err("missing".into());
                };
                trash(path)?;
                document.refresh()?;
            }
            "inspector" => {
                document.inspector = if document.inspector == "docked" {
                    "closed"
                } else {
                    "docked"
                }
            }
            "float" => document.inspector = "floating",
            "dock" => document.inspector = "docked",
            _ => return Err("unsupported".into()),
        }
        let mut snapshot = document.snapshot();
        snapshot.transfer_error = transfer_error;
        if action != "snapshot" {
            windows::emit(&app, &owner, &snapshot)?;
            if ["copy", "cut", "paste", "dropFiles"].contains(&action) {
                let _ = app.emit("clipboard-count", snapshot.clipboard_count);
            }
            if ["mkdir", "rename", "trash", "setLabel"].contains(&action) {
                changed_folders.push(document.path().to_owned());
            }
            if !changed_folders.is_empty() {
                let _ = app.emit("files-changed", (&owner, changed_folders));
            }
        }
        Ok(snapshot)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(target_os = "linux")]
fn trash(path: &str) -> Result<(), String> {
    let output = std::process::Command::new("gio")
        .args(["trash", "--", path])
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().into())
    }
}

#[cfg(not(target_os = "linux"))]
fn trash(_: &str) -> Result<(), String> {
    Err("unsupported".into())
}

fn is_launcher(path: &Path) -> Result<bool, String> {
    let canonical = fs::canonicalize(path).map_err(|e| e.to_string())?;
    let blocked_extension = |p: &Path| {
        p.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                [
                    "desktop", "app", "exe", "msi", "bat", "cmd", "com", "lnk", "ps1", "url",
                    "command", "scr",
                ]
                .iter()
                .any(|blocked| ext.eq_ignore_ascii_case(blocked))
            })
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(&canonical)
            .map_err(|e| e.to_string())?
            .permissions()
            .mode()
            & 0o111
            != 0
        {
            return Ok(true);
        }
    }
    Ok(blocked_extension(path) || blocked_extension(&canonical))
}

fn main() {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .and_then(|path| local_path::canonical(&path).ok())
        .filter(|path| path.is_dir())
        .or_else(dirs::home_dir)
        .filter(|path| path.is_dir())
        .or_else(|| std::env::current_dir().ok())
        .expect("No starting directory");
    tauri::Builder::default()
        .setup(|_| {
            #[cfg(target_os = "linux")]
            if let Some(settings) = gtk::Settings::default() {
                use gtk::prelude::GtkSettingsExt;
                settings.set_gtk_xft_antialias(1);
            }
            Ok(())
        })
        .manage(launcher::Store::default())
        .manage(fonts::Catalog::default())
        .register_asynchronous_uri_scheme_protocol("layerfont", fonts::serve)
        .manage(windows::Browsers::new(path))
        .manage(remote::RemoteState::default())
        .manage(ai::AiState::default())
        .invoke_handler(tauri::generate_handler![
            snapshot,
            dispatch,
            open_preferences,
            windows::new_file_window,
            windows::begin_file_drag,
            launcher::launcher_state,
            launcher::save_layout,
            launcher::save_toolbar,
            launcher::set_launcher_home,
            launcher::add_shortcut,
            launcher::edit_launcher,
            launcher::launch_shortcut,
            remote::connect_remote,
            remote::remote_status,
            remote::browse_remote,
            remote::disconnect_remote,
            remote::probe_remote,
            ai::ai_status,
            ai::ai_sign_in,
            ai::ai_sign_out,
            ai::ai_usage,
            ai::ai_save_key,
            ai::ai_ask
        ])
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                windows::destroyed(window);
            }
        })
        .run(tauri::generate_context!())
        .expect("Failed to run Layer");
}
