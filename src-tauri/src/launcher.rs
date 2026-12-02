use crate::local_path;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Clone, Serialize, Deserialize)]
pub struct Shortcut {
    id: String,
    path: PathBuf,
    name: String,
    application: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    has_contents: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    color_label: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Layout {
    sidebar: Option<u16>,
    inspector: Option<u16>,
    tree: Option<u16>,
    columns: Vec<u16>,
    list_widths: Vec<Option<u16>>,
    list_fields: Option<Vec<String>>,
    icon_size: u16,
    viewer_thumb_size: u16,
    viewer_strip_size: u16,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            sidebar: None,
            inspector: None,
            tree: None,
            columns: vec![],
            list_widths: vec![None; 3],
            list_fields: None,
            icon_size: 39,
            viewer_thumb_size: 164,
            viewer_strip_size: 110,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct SidebarOrder {
    favorites: Vec<String>,
    locations: Vec<String>,
}

impl Default for SidebarOrder {
    fn default() -> Self {
        let ids = |labels: &[&str]| labels.iter().map(|label| (*label).to_owned()).collect();
        Self {
            favorites: ids(&[
                "home",
                "desktop",
                "documents",
                "downloads",
                "pictures",
                "music",
            ]),
            locations: ids(&["root", "workspace"]),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SidebarGroup {
    Favorites,
    Locations,
    Server,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Launcher {
    #[serde(default = "dirs::home_dir")]
    home: Option<PathBuf>,
    #[serde(default)]
    layout: Layout,
    #[serde(default)]
    toolbar: Option<Vec<String>>,
    #[serde(default)]
    toolbar_version: u8,
    #[serde(default)]
    sidebar_order: SidebarOrder,
    #[serde(default)]
    sidebar_collapsed: Vec<SidebarGroup>,
    visible: bool,
    items: Vec<Shortcut>,
}

impl Default for Launcher {
    fn default() -> Self {
        Self {
            home: dirs::home_dir(),
            layout: Layout::default(),
            toolbar: None,
            toolbar_version: TOOLBAR_VERSION,
            sidebar_order: SidebarOrder::default(),
            sidebar_collapsed: Vec::new(),
            visible: true,
            items: Vec::new(),
        }
    }
}

const TOOLBAR_VERSION: u8 = 4;

#[derive(Default)]
pub struct Store(Mutex<()>);

fn settings_file(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|p| p.join("launcher.json"))
        .map_err(|e| e.to_string())
}

fn read(path: &Path) -> Result<Launcher, String> {
    match fs::read(path) {
        Ok(bytes) => {
            let mut launcher: Launcher =
                serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            if let Some(toolbar) = launcher.toolbar.as_mut() {
                for (version, anchor, added) in [
                    (1, "columns", "viewer"),
                    (2, "viewer", "viewerGrid"),
                    (3, "newWindow", "toggleTabs"),
                    (4, "viewerGrid", "folderTree"),
                ] {
                    if launcher.toolbar_version >= version
                        || toolbar.len() >= 40
                        || toolbar.iter().any(|item| item == added)
                    {
                        continue;
                    }
                    if let Some(index) = toolbar.iter().position(|item| item == anchor) {
                        toolbar.insert(index + 1, added.into());
                    }
                }
            }
            launcher.toolbar_version = launcher.toolbar_version.max(TOOLBAR_VERSION);
            Ok(launcher)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Launcher::default()),
        Err(e) => Err(e.to_string()),
    }
}

fn update(app: &AppHandle, edit: impl FnOnce(&mut Launcher)) -> Result<Launcher, String> {
    let state = app.state::<Store>();
    let _guard = state.0.lock().map_err(|e| e.to_string())?;
    let file = settings_file(app)?;
    let parent = file.parent().ok_or("invalidPath")?;
    let mut launcher = read(&file)?;
    edit(&mut launcher);
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut temp, &launcher).map_err(|e| e.to_string())?;
    temp.flush().map_err(|e| e.to_string())?;
    temp.persist(&file).map_err(|e| e.to_string())?;
    Ok(launcher)
}

fn extension(path: &Path, name: &str) -> bool {
    path.extension()
        .and_then(|v| v.to_str())
        .is_some_and(|v| v.eq_ignore_ascii_case(name))
}

fn is_application(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        path.is_dir() && extension(path, "app") && path.join("Contents/Info.plist").is_file()
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).is_ok_and(|info| {
            info.is_file() && (extension(path, "desktop") || info.permissions().mode() & 0o111 != 0)
        })
    }
    #[cfg(windows)]
    {
        path.is_file() && (extension(path, "exe") || extension(path, "lnk"))
    }
}

fn with_folder_icons(mut launcher: Launcher) -> Launcher {
    // Loading the launcher also happens when its Home button is clicked.
    // On macOS keep the properties from pinning and avoid opening every target.
    for pin in launcher
        .items
        .iter_mut()
        .filter(|pin| !cfg!(target_os = "macos") && !pin.application)
    {
        pin.has_contents = crate::filesystem::folder_has_contents(&pin.path);
        pin.color_label = crate::color_label::read(&pin.path);
    }
    launcher
}

#[tauri::command]
pub fn launcher_state(app: AppHandle) -> Result<Launcher, String> {
    read(&settings_file(&app)?).map(with_folder_icons)
}

#[tauri::command]
pub async fn add_shortcut(
    app: AppHandle,
    window: tauri::WebviewWindow,
    kind: String,
    current: Option<String>,
) -> Result<Launcher, String> {
    let application = kind == "application";
    let path = if kind == "current" {
        PathBuf::from(current.ok_or("invalidPath")?)
    } else {
        let dialog = rfd::AsyncFileDialog::new().set_parent(&window);
        let picked = match kind.as_str() {
            "folder" => dialog.pick_folder().await,
            "application" => {
                #[cfg(target_os = "macos")]
                let dialog = dialog
                    .set_directory("/Applications")
                    .add_filter("Applications", &["app"]);
                #[cfg(target_os = "linux")]
                let dialog = dialog.set_directory("/usr/share/applications");
                #[cfg(windows)]
                let dialog = dialog.add_filter("Applications", &["exe", "lnk"]);
                dialog.pick_file().await
            }
            _ => return Err("unsupported".into()),
        };
        let Some(picked) = picked else {
            return launcher_state(app);
        };
        picked.path().to_owned()
    };
    if !path.is_absolute() {
        return Err("invalidPath".into());
    }
    let path = local_path::canonical(&path).map_err(|e| e.to_string())?;
    if application && !is_application(&path) {
        return Err("invalidApp".into());
    }
    if !application && !path.is_dir() {
        return Err("invalidPath".into());
    }
    let name = if application {
        path.file_stem()
    } else {
        path.file_name()
    }
    .unwrap_or(path.as_os_str())
    .to_string_lossy()
    .into_owned();
    let (has_contents, color_label) = if cfg!(target_os = "macos") && !application {
        (
            crate::filesystem::folder_has_contents(&path),
            crate::color_label::read(&path),
        )
    } else {
        (None, None)
    };
    update(&app, |state| {
        if !state
            .items
            .iter()
            .any(|item| item.path == path && item.application == application)
        {
            state.items.push(Shortcut {
                id: uuid::Uuid::new_v4().to_string(),
                path,
                name,
                application,
                has_contents,
                color_label,
            });
        }
    })
    .map(with_folder_icons)
}

#[tauri::command]
pub fn edit_launcher(
    app: AppHandle,
    remove: Option<String>,
    visible: Option<bool>,
) -> Result<Launcher, String> {
    update(&app, |state| {
        if let Some(id) = remove {
            state.items.retain(|item| item.id != id);
        }
        if let Some(value) = visible {
            state.visible = value;
        }
    })
    .map(with_folder_icons)
}

#[tauri::command]
pub async fn launch_shortcut(app: AppHandle, id: String) -> Result<(), String> {
    let item = launcher_state(app)?
        .items
        .into_iter()
        .find(|i| i.id == id && i.application)
        .ok_or("missing")?;
    if !is_application(&item.path) {
        return Err("invalidApp".into());
    }
    #[cfg(target_os = "linux")]
    {
        use std::process::{Command, Stdio};
        if extension(&item.path, "desktop") {
            let result = Command::new("gio")
                .arg("launch")
                .arg(&item.path)
                .output()
                .map_err(|e| e.to_string())?;
            if !result.status.success() {
                return Err(String::from_utf8_lossy(&result.stderr).trim().into());
            }
        } else {
            let mut child = Command::new(item.path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| e.to_string())?;
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        open::that_detached(item.path).map_err(|e| e.to_string())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SizeField {
    IconSize,
    ViewerThumbSize,
    ViewerStripSize,
}

#[tauri::command]
pub fn save_layout(
    app: AppHandle,
    layout: Layout,
    size_field: Option<SizeField>,
) -> Result<(), String> {
    let within = |v: Option<u16>, low, high| v.is_none_or(|x| (low..=high).contains(&x));
    if !within(layout.sidebar, 120, 420)
        || !within(layout.inspector, 150, 620)
        || !within(layout.tree, 88, 480)
        || !(24..=128).contains(&layout.icon_size)
        || !(72..=320).contains(&layout.viewer_thumb_size)
        || !(64..=184).contains(&layout.viewer_strip_size)
        || layout.list_widths.len() > 6
        || layout
            .list_widths
            .iter()
            .zip([76, 88, 55, 60, 60, 96])
            .any(|(width, min)| !within(*width, min, 2400))
        || layout.list_fields.as_ref().is_some_and(|fields| {
            fields.is_empty()
                || fields.len() > 6
                || fields.iter().enumerate().any(|(i, field)| {
                    ![
                        "name",
                        "modified",
                        "size",
                        "kind",
                        "colorLabel",
                        "permissions",
                    ]
                    .contains(&field.as_str())
                        || fields[..i].contains(field)
                })
        })
        || layout.columns.len() > 3
        || layout.columns.iter().any(|w| !(120..=1800).contains(w))
    {
        return Err("unsupported".into());
    }
    update(&app, |state| match size_field {
        Some(SizeField::IconSize) => state.layout.icon_size = layout.icon_size,
        Some(SizeField::ViewerThumbSize) => {
            state.layout.viewer_thumb_size = layout.viewer_thumb_size
        }
        Some(SizeField::ViewerStripSize) => {
            state.layout.viewer_strip_size = layout.viewer_strip_size
        }
        None => {
            state.layout = Layout {
                icon_size: state.layout.icon_size,
                viewer_thumb_size: state.layout.viewer_thumb_size,
                viewer_strip_size: state.layout.viewer_strip_size,
                ..layout
            };
        }
    })
    .map(|_| ())
}

#[tauri::command]
pub async fn set_launcher_home(
    app: AppHandle,
    window: tauri::WebviewWindow,
    path: Option<String>,
    choose: bool,
) -> Result<Launcher, String> {
    let home = dirs::home_dir().ok_or("invalidPath")?;
    let folder = if choose {
        let picked = rfd::AsyncFileDialog::new()
            .set_parent(&window)
            .pick_folder()
            .await;
        let Some(picked) = picked else {
            return launcher_state(app);
        };
        local_path::canonical(picked.path()).map_err(|e| e.to_string())?
    } else if let Some(input) = path {
        local_path::resolve(&input, &home, Some(&home))?
    } else {
        home
    };
    if !folder.is_dir() || folder.to_str().is_none() {
        return Err("invalidPath".into());
    }
    update(&app, |state| state.home = Some(folder)).map(with_folder_icons)
}

pub(crate) fn move_in_order(
    order: &mut Vec<String>,
    source: &str,
    target: &str,
    after: bool,
) -> bool {
    let Some(from) = order.iter().position(|item| item == source) else {
        return false;
    };
    let Some(to) = order.iter().position(|item| item == target) else {
        return false;
    };
    if from != to {
        let item = order.remove(from);
        order.insert(to - usize::from(from < to) + usize::from(after), item);
    }
    true
}

#[tauri::command]
pub fn toggle_sidebar_group(app: AppHandle, group: SidebarGroup) -> Result<(), String> {
    let state = update(&app, |launcher| {
        let collapsed = &mut launcher.sidebar_collapsed;
        if collapsed.contains(&group) {
            collapsed.retain(|saved| *saved != group);
        } else {
            collapsed.push(group);
        }
    })?;
    app.emit("sidebar-groups-change", state.sidebar_collapsed)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn move_sidebar_place(
    app: AppHandle,
    group: String,
    source: String,
    target: String,
    after: bool,
) -> Result<(), String> {
    let defaults = SidebarOrder::default();
    let allowed = match group.as_str() {
        "favorites" => defaults.favorites,
        "locations" => defaults.locations,
        _ => return Err("unsupported".into()),
    };
    if !allowed.contains(&source) || !allowed.contains(&target) {
        return Err("missing".into());
    }
    let state = update(&app, |state| {
        let order = if group == "favorites" {
            &mut state.sidebar_order.favorites
        } else {
            &mut state.sidebar_order.locations
        };
        for id in allowed {
            if !order.contains(&id) {
                order.push(id);
            }
        }
        move_in_order(order, &source, &target, after);
    })?;
    let _ = app.emit("sidebar-order-change", state.sidebar_order);
    Ok(())
}

#[tauri::command]
pub fn save_toolbar(app: AppHandle, items: Vec<String>) -> Result<(), String> {
    let keys = [
        "launcher",
        "favorites",
        "back",
        "forward",
        "grid",
        "list",
        "columns",
        "viewer",
        "viewerGrid",
        "folderTree",
        "flex",
        "space",
        "newWindow",
        "toggleTabs",
        "inspector",
        "server",
        "ai",
        "settings",
        "search",
    ];
    let mut seen = std::collections::HashSet::new();
    if items.len() > 40
        || items.iter().any(|key| {
            !keys.contains(&key.as_str())
                || (!["space", "flex"].contains(&key.as_str()) && !seen.insert(key))
        })
    {
        return Err("unsupported".into());
    }
    update(&app, |state| state.toolbar = Some(items.clone()))?;
    app.emit("toolbar-change", &items)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::{read, Launcher, TOOLBAR_VERSION};

    #[test]
    fn adds_tab_bar_button_to_legacy_toolbars_without_restoring_removed_buttons() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let toolbar = ["grid", "newWindow", "search"].map(str::to_owned).to_vec();
        for (version, keys) in [
            (2, ["grid", "newWindow", "toggleTabs", "search"].as_slice()),
            (TOOLBAR_VERSION, ["grid", "newWindow", "search"].as_slice()),
        ] {
            let settings = Launcher {
                toolbar: Some(toolbar.clone()),
                toolbar_version: version,
                ..Launcher::default()
            };
            std::fs::write(file.path(), serde_json::to_vec(&settings).unwrap()).unwrap();
            assert_eq!(read(file.path()).unwrap().toolbar.unwrap(), keys);
        }
    }

    #[test]
    fn adds_folder_tree_after_the_view_buttons_in_existing_toolbars() {
        let settings = Launcher {
            toolbar: Some(
                ["viewerGrid", "flex", "newWindow", "toggleTabs"]
                    .map(str::to_owned)
                    .to_vec(),
            ),
            toolbar_version: 3,
            ..Launcher::default()
        };
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), serde_json::to_vec(&settings).unwrap()).unwrap();
        assert_eq!(
            read(file.path()).unwrap().toolbar.unwrap(),
            [
                "viewerGrid",
                "folderTree",
                "flex",
                "newWindow",
                "toggleTabs"
            ]
        );
    }
}
