#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ai;
mod color_label;
mod conversion;
mod ffmpeg;
mod filesystem;
mod fonts;
mod google_drive;
mod image_pinch;
mod item_actions;
mod launcher;
mod local_path;
mod lumapaint_preview;
mod media;
mod pdf_preview;
mod permissions;
mod preferences;
mod transfer;
mod vector_preview;
mod viewer;
#[cfg(target_os = "linux")]
mod volume_move;
mod watch;
mod windows;
// Imported engines retain transfer methods for later integration.
#[allow(dead_code)]
mod ftp_client;
mod remote;
mod remote_jobs;
mod remote_bookmark_file;
mod remote_store;
mod remote_transfer;
mod s3_client;
#[allow(dead_code)]
mod samba_client;
#[allow(dead_code)]
mod sftp_client;
mod ssh;
mod ssh_keys;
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
    #[serde(skip_serializing_if = "String::is_empty")]
    tab_id: String,
    path: String,
    media: media::Media,
    #[serde(skip_serializing_if = "Option::is_none")]
    root_volume_name: Option<&'static str>,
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
    watcher: Option<watch::DirectoryWatch>,
    viewer_lease: Option<viewer::Lease>,
    image_pinch_region: Option<image_pinch::Region>,
    history: Vec<PathBuf>,
    index: usize,
    media: media::Media,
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
        let listed = list(&path);
        let media = if listed.is_ok() {
            media::for_path(&path)
        } else {
            media::Media::Unknown
        };
        Self {
            watcher: None,
            viewer_lease: None,
            image_pinch_region: None,
            entries: listed.unwrap_or_default(),
            media,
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
        self.viewer_lease = None;
        self.image_pinch_region = None;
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
        if self.selection.as_slice() != [path.as_str()] {
            self.viewer_lease = None;
            self.image_pinch_region = None;
        }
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
        self.viewer_lease = None;
        self.image_pinch_region = None;
        self.selection = paths;
        self.preview = None;
        Ok(())
    }

    fn navigate(&mut self, path: PathBuf) -> Result<(), String> {
        if !path.is_absolute() || path.to_str().is_none() {
            return Err("invalidPath".into());
        }
        let entries = list(&path)?;
        self.media = media::for_path(&path);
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
            let path = &self.history[index];
            self.entries = list(path)?;
            self.media = media::for_path(path);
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

    fn update_watch(&mut self, app: &AppHandle, owner: &str) -> bool {
        if self.watcher.is_none() {
            let app = app.clone();
            let label = owner.to_owned();
            self.watcher = watch::DirectoryWatch::new(move || {
                let _ = app.emit_to(label.as_str(), "folder-invalidated", ());
            })
            .ok();
        }
        let mut paths = std::collections::HashSet::from([self.path().to_owned()]);
        if self.mode == "columns" {
            paths.extend(self.path().parent().map(Path::to_owned));
            paths.extend(
                self.selected_column_folder()
                    .map(|item| PathBuf::from(&item.path)),
            );
        }
        self.watcher
            .as_mut()
            .is_some_and(|watcher| watcher.update(paths))
    }

    fn refresh_watched(&mut self) -> Result<(), String> {
        let gone = match fs::metadata(self.path()) {
            Ok(metadata) => !metadata.is_dir(),
            Err(e) => matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ),
        };
        if gone {
            let parent = self
                .path()
                .ancestors()
                .skip(1)
                .find(|p| p.is_dir())
                .ok_or("missing")?
                .to_owned();
            return self.navigate(parent);
        }
        self.refresh()
    }

    fn selected_column_folder(&self) -> Option<&Entry> {
        self.entries.iter().find(|item| {
            item.kind == "folder"
                && self.selection.as_slice() == std::slice::from_ref(&item.path)
                && !filesystem::needs_explicit_open(Path::new(&item.path))
        })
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
            if let Some(folder) = self.selected_column_folder() {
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
            tab_id: String::new(),
            path: path.to_string_lossy().into_owned(),
            media: self.media,
            root_volume_name: media::root_volume_name(),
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
            trash: true,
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
            .filter(|p| cfg!(target_os = "macos") || p.is_dir())?
            .into_os_string()
            .into_string()
            .ok()?;
        Some(Place { label, path })
    })
    .collect()
}

#[tauri::command]
async fn snapshot(app: AppHandle, window: tauri::WebviewWindow) -> Result<Snapshot, String> {
    run(
        app,
        windows::owner(window.label()).to_owned(),
        None,
        None,
        None,
        None,
    )
    .await
}

#[tauri::command]
async fn dispatch(
    app: AppHandle,
    window: tauri::WebviewWindow,
    action: String,
    value: Option<String>,
    targets: Option<Vec<String>>,
    tab_id: Option<String>,
) -> Result<Snapshot, String> {
    run(
        app,
        windows::owner(window.label()).to_owned(),
        tab_id,
        Some(action),
        value,
        targets,
    )
    .await
}

async fn run(
    app: AppHandle,
    owner: String,
    tab_id: Option<String>,
    action: Option<String>,
    value: Option<String>,
    targets: Option<Vec<String>>,
) -> Result<Snapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let browsers = app.state::<windows::Browsers>();
        let (tab, state) = browsers.tab(&owner, tab_id.as_deref())?;
        let inspector = format!("inspector-{owner}");
        let action = action.as_deref().unwrap_or("snapshot");
        if matches!(action, "float" | "dock") && !browsers.is_active(&owner, &tab) {
            return Err("missing".into());
        }
        // Window creation can invoke callbacks. Keep the document unlocked here.
        if action == "float" {
            if let Some(window) = app.get_webview_window(&inspector) {
                window.set_focus().map_err(|e| e.to_string())?;
            } else {
                windows::build_with_custom_header(
                    WebviewWindowBuilder::new(
                        &app,
                        &inspector,
                        WebviewUrl::App("index.html?panel=inspector".into()),
                    )
                    .title("Layer · Inspector")
                    .inner_size(320.0, 480.0)
                    .min_inner_size(260.0, 320.0),
                )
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
        if let Some(paths) = targets {
            document.select_many(paths)?;
        }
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
            "setPermissions" => {
                let [path] = document.selection.as_slice() else {
                    return Err("missing".into());
                };
                let change = serde_json::from_str(&value).map_err(|_| "unsupported")?;
                let path = Path::new(path);
                if let Err(reason) = permissions::edit(path, &change) {
                    transfer_error = Some((
                        path.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned(),
                        reason,
                    ));
                }
                document.refresh()?;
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
            "refresh" => {
                document.refresh()?;
                document.media = media::for_path(document.path());
            }
            "refreshWatched" => document.refresh_watched()?,
            "mode"
                if ["list", "grid", "columns", "viewer", "viewerGrid"]
                    .contains(&value.as_str()) =>
            {
                if document.mode != value {
                    document.viewer_lease = None;
                    document.image_pinch_region = None;
                }
                document.mode = value;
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
            "archive" => {
                let result = item_actions::archive(document.path(), &document.selection)?;
                document.refresh()?;
                document.select(result.to_string_lossy().into_owned())?;
            }
            "duplicate" | "alias" | "trash" => {
                if document.selection.is_empty() {
                    return Err("missing".into());
                }
                let mut added = Vec::new();
                for selected in &document.selection {
                    let path = Path::new(selected);
                    let result = if action == "trash" {
                        item_actions::trash(path).map(|_| None)
                    } else {
                        item_actions::sibling(path, action == "alias").map(Some)
                    };
                    match result {
                        Ok(Some(target)) => added.push(target.to_string_lossy().into_owned()),
                        Ok(None) => {}
                        Err(reason) => {
                            transfer_error = Some((
                                path.file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .into_owned(),
                                reason,
                            ));
                            break;
                        }
                    }
                }
                document.refresh()?;
                if !added.is_empty() {
                    document.select_many(added)?;
                }
            }
            "reveal" | "terminal" | "quickLook" => {
                let [path] = document.selection.as_slice() else {
                    return Err("missing".into());
                };
                let path = Path::new(path);
                match action {
                    "reveal" => item_actions::reveal(path)?,
                    "terminal" => {
                        item_actions::terminal(if path.is_dir() { path } else { document.path() })?
                    }
                    #[cfg(target_os = "macos")]
                    "quickLook" => {
                        std::process::Command::new("/usr/bin/qlmanage")
                            .arg("-p")
                            .arg(path)
                            .spawn()
                            .map_err(|e| e.to_string())?;
                    }
                    _ => return Err("unsupported".into()),
                }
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
        // Register before rescanning to close the gap between navigation and subscription.
        if browsers.is_active(&owner, &tab) && document.update_watch(&app, &owner) {
            document.refresh_watched()?;
        }
        if document.mode == "viewer"
            && document.selection.is_empty()
            && matches!(
                action,
                "snapshot" | "mode" | "navigate" | "go" | "back" | "forward" | "open"
            )
        {
            if let Some(path) = document
                .entries
                .iter()
                .find(|item| item.kind == "file" && (document.hidden || !item.hidden))
                .map(|item| item.path.clone())
            {
                document.select(path)?;
            }
        }
        let mut snapshot = document.snapshot();
        snapshot.tab_id = tab;
        snapshot.transfer_error = transfer_error;
        if action != "snapshot" {
            if browsers.is_active(&owner, &snapshot.tab_id) {
                windows::emit(&app, &owner, &snapshot)?;
            }
            if ["copy", "cut", "paste", "dropFiles"].contains(&action) {
                let _ = app.emit("clipboard-count", snapshot.clipboard_count);
            }
            if [
                "mkdir",
                "rename",
                "trash",
                "setLabel",
                "setPermissions",
                "duplicate",
                "archive",
                "alias",
            ]
            .contains(&action)
            {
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
        .setup(|app| {
            let store = remote_store::Store::open(&app.path().app_data_dir()?)?;
            app.manage(store);
            #[cfg(target_os = "macos")]
            image_pinch::install_macos(app.handle());
            #[cfg(target_os = "linux")]
            if let Some(settings) = gtk::Settings::default() {
                use gtk::prelude::GtkSettingsExt;
                settings.set_gtk_xft_antialias(1);
            }
            if let Some(window) = app.get_webview_window("main") {
                #[cfg(target_os = "macos")]
                {
                    window.set_title_bar_style(tauri::TitleBarStyle::Overlay)?;
                    windows::show_with_custom_header_on_main(&window)?;
                }
                #[cfg(not(target_os = "macos"))]
                {
                    window.set_decorations(false)?;
                    #[cfg(target_os = "linux")]
                    image_pinch::install_linux(&window)?;
                    window.show()?;
                }
            }
            Ok(())
        })
        .manage(launcher::Store::default())
        .manage(fonts::Catalog::default())
        .register_asynchronous_uri_scheme_protocol("layerfont", fonts::serve)
        .manage(windows::Browsers::new(path))
        .manage(remote::RemoteState::default())
        .manage(preferences::BrowserOrigin::default())
        .manage(google_drive::GoogleState::default())
        .manage(viewer::Streams::default())
        .manage(ai::AiState::default())
        .manage(conversion::State::new(ffmpeg::Ffmpeg::default()))
        .invoke_handler(tauri::generate_handler![
            snapshot,
            dispatch,
            preferences::open_preferences,
            preferences::fit_preferences_window,
            conversion::conversion_settings,
            conversion::set_conversion_auto_download,
            conversion::install_conversion_engine,
            conversion::save_conversion_preset,
            conversion::delete_conversion_preset,
            conversion::convert_media_file,
            item_actions::open_with,
            item_actions::share_items,
            windows::new_file_window,
            windows::new_file_tab,
            windows::file_tab_bar_visibility,
            windows::folder_tree_visibility,
            windows::file_submenus_visibility,
            filesystem::list_tree_folders,
            windows::activate_file_tab,
            windows::close_file_tab,
            windows::open_ai_window,
            windows::begin_file_drag,
            viewer::viewer_media,
            viewer::viewer_pdf_page,
            image_pinch::set_image_pinch_region,
            viewer::viewer_thumbnail,
            viewer::release_viewer_thumbnail,
            launcher::launcher_state,
            launcher::save_layout,
            launcher::save_toolbar,
            launcher::move_sidebar_place,
            launcher::toggle_sidebar_group,
            launcher::set_launcher_home,
            launcher::add_shortcut,
            launcher::edit_launcher,
            launcher::launch_shortcut,
            remote::connect_remote,
            remote::connect_s3,
            remote::choose_remote_ssh_key,
            remote::remote_status,
            remote::browse_remote,
            remote_jobs::queue_remote_upload,
            remote_jobs::queue_remote_download,
            remote_jobs::remote_jobs,
            remote_jobs::remote_resume_job,
            remote_store::remote_bookmarks,
            remote_store::remote_bookmark_get,
            remote_store::remote_bookmark_save,
            remote_store::remote_bookmark_edit,
            remote_store::remote_bookmark_put,
            remote_store::remote_bookmark_move,
            remote_bookmark_file::remote_bookmark_import,
            remote_bookmark_file::remote_bookmark_export,
            remote::remote_use_bookmark,
            ssh_keys::ssh_keys_list,
            remote::disconnect_remote,
            remote::google_drive_status,
            remote::import_google_drive_credentials,
            remote::authorize_google_drive,
            remote::sign_out_google_drive,
            remote::connect_google_drive,
            remote::open_google_drive_file,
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
