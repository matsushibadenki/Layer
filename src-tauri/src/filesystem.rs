use serde::Serialize;
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::Read,
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Clone, Serialize)]
pub struct Entry {
    pub path: String,
    pub name: String,
    pub kind: &'static str,
    pub conversion_kind: Option<crate::conversion::Media>,
    pub viewer_kind: crate::viewer::Kind,
    pub has_contents: Option<bool>,
    pub color_label: Option<String>,
    pub bytes: Option<u64>,
    pub modified: Option<u64>,
    pub permissions: Option<crate::permissions::Permissions>,
    pub hidden: bool,
}

fn error(err: std::io::Error) -> String {
    match err.kind() {
        std::io::ErrorKind::PermissionDenied => "pathDenied".into(),
        std::io::ErrorKind::NotADirectory => "invalidPath".into(),
        _ => err.to_string(),
    }
}

// These locations may prompt for permission when queried merely to decorate
// their parent listing. Compare paths without consulting the filesystem.
#[cfg(target_os = "macos")]
pub fn needs_explicit_open(path: &Path) -> bool {
    use std::sync::OnceLock;
    static PROTECTED: OnceLock<Vec<PathBuf>> = OnceLock::new();
    let roots = PROTECTED.get_or_init(|| {
        let mut paths: Vec<_> = [
            dirs::desktop_dir(),
            dirs::document_dir(),
            dirs::download_dir(),
        ]
        .into_iter()
        .flatten()
        .collect();
        if let Some(home) = dirs::home_dir() {
            paths.extend(
                [".Trash", "Library/Mobile Documents", "Library/CloudStorage"]
                    .map(|child| home.join(child)),
            );
        }
        paths
    });
    roots.iter().any(|root| path == root)
        || path.parent().is_some_and(|parent| {
            parent == Path::new("/Volumes") || parent == Path::new("/Network")
        })
}

#[cfg(not(target_os = "macos"))]
pub fn needs_explicit_open(_: &Path) -> bool {
    false
}

pub fn entry(path: &Path) -> Result<Entry, String> {
    read_entry(path, false)
}

fn read_entry(path: &Path, background: bool) -> Result<Entry, String> {
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned();
    let mut item = Entry {
        path: path.to_str().ok_or("Filename is not valid Unicode")?.into(),
        hidden: name.starts_with('.'),
        name,
        kind: "folder",
        conversion_kind: None,
        viewer_kind: crate::viewer::Kind::File,
        has_contents: None,
        color_label: None,
        bytes: None,
        modified: None,
        permissions: None,
    };
    // The parent listing already supplies the name. Leave the protected
    // folder's metadata and contents for the explicit navigation.
    if background && needs_explicit_open(path) {
        return Ok(item);
    }
    let info = fs::symlink_metadata(path).map_err(error)?;
    item.permissions = crate::permissions::read(&info);
    // Resolve only the type of a link in a macOS listing. Probing a linked
    // folder's contents could open a protected location elsewhere.
    let target = if info.is_symlink() {
        fs::metadata(path).ok()
    } else {
        None
    };
    let effective = target.as_ref().unwrap_or(&info);
    item.kind = if effective.is_dir() {
        "folder"
    } else if effective.is_file() {
        item.viewer_kind = crate::viewer::kind(path);
        if info.is_file() {
            item.conversion_kind = crate::conversion::input_kind(path);
        }
        "file"
    } else {
        "other"
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        item.hidden |= info.file_attributes() & 2 != 0;
    }
    if item.kind == "folder" && !(background && cfg!(target_os = "macos") && info.is_symlink()) {
        item.has_contents = folder_has_contents(path);
    }
    item.color_label = crate::color_label::read(path);
    item.bytes = (item.kind == "file").then(|| effective.len());
    item.modified = info
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    Ok(item)
}

pub fn folder_has_contents(path: &Path) -> Option<bool> {
    match fs::read_dir(path).ok()?.next() {
        None => Some(false),
        Some(Ok(_)) => Some(true),
        Some(Err(_)) => None,
    }
}

pub fn list(path: &Path) -> Result<Vec<Entry>, String> {
    let mut items: Vec<_> = fs::read_dir(path)
        .map_err(error)?
        .filter_map(Result::ok)
        .filter_map(|item| read_entry(&item.path(), true).ok())
        .collect();
    items.sort_by_cached_key(|item| {
        (
            item.kind != "folder",
            item.name.to_lowercase(),
            item.name.clone(),
        )
    });
    Ok(items)
}

#[derive(Serialize)]
pub struct TreeFolder {
    path: String,
    name: String,
    hidden: bool,
}

fn tree_folders(path: &Path) -> Result<Vec<TreeFolder>, String> {
    if !path.is_absolute() {
        return Err("invalidPath".into());
    }
    let folders = fs::read_dir(path)
        .map_err(error)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            // Inspect only direct children. In particular, avoid probing linked
            // paths or the contents of protected folders in a parent listing.
            if !entry.file_type().ok()?.is_dir() {
                return None;
            }
            let name = entry.file_name().into_string().ok()?;
            let hidden = name.starts_with('.');
            #[cfg(windows)]
            let hidden = {
                use std::os::windows::fs::MetadataExt;
                hidden
                    || entry
                        .metadata()
                        .is_ok_and(|metadata| metadata.file_attributes() & 2 != 0)
            };
            Some(TreeFolder {
                path: path.into_os_string().into_string().ok()?,
                name,
                hidden,
            })
        })
        .collect();
    Ok(folders)
}

#[tauri::command]
pub async fn list_tree_folders(
    window: tauri::WebviewWindow,
    browsers: tauri::State<'_, crate::windows::Browsers>,
    path: String,
) -> Result<Vec<TreeFolder>, String> {
    browsers.get(window.label())?;
    tauri::async_runtime::spawn_blocking(move || tree_folders(Path::new(&path)))
        .await
        .map_err(|e| e.to_string())?
}

pub fn destination(parent: &Path, name: &str) -> Result<PathBuf, String> {
    #[cfg(windows)]
    if !crate::local_path::valid_windows_name(name) {
        return Err("invalidName".into());
    }
    let name_path = Path::new(name);
    if name_path.components().count() != 1
        || !matches!(name_path.components().next(), Some(Component::Normal(part)) if part == OsStr::new(name))
    {
        return Err("invalidName".into());
    }
    Ok(parent.join(name))
}

pub fn preview(path: &Path) -> Option<String> {
    let info = fs::symlink_metadata(path).ok()?;
    if !info.is_file() || info.len() > 24_576 {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(24_577)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 24_576 || bytes.contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

pub fn rename_without_overwrite(source: &Path, target: &Path) -> Result<(), String> {
    rename_exclusive(source, target).map_err(|e| e.to_string())
}

#[cfg(unix)]
pub(crate) fn rename_exclusive(source: &Path, target: &Path) -> std::io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    renameat_with(CWD, source, CWD, target, RenameFlags::NOREPLACE).map_err(std::io::Error::from)
}

#[cfg(windows)]
pub(crate) fn rename_exclusive(source: &Path, target: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let source: Vec<u16> = source.as_os_str().encode_wide().chain([0]).collect();
    let target: Vec<u16> = target.as_os_str().encode_wide().chain([0]).collect();
    // The wide strings are NUL-terminated and remain live through the call.
    if unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), 0) } != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_lists_only_immediate_folders() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("folder/subfolder")).unwrap();
        std::fs::create_dir(dir.path().join(".hidden")).unwrap();
        std::fs::write(dir.path().join("file.txt"), "").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.path().join("folder"), dir.path().join("link")).unwrap();

        let mut folders = super::tree_folders(dir.path()).unwrap();
        folders.sort_by(|left, right| left.name.cmp(&right.name));
        let names: Vec<_> = folders
            .iter()
            .map(|folder| (folder.name.as_str(), folder.hidden))
            .collect();
        assert_eq!(names, [(".hidden", true), ("folder", false)]);
        assert_eq!(folders[1].path, dir.path().join("folder").to_str().unwrap());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn protected_mount_entries_do_not_require_metadata_access() {
        let path = PathBuf::from("/Volumes").join(uuid::Uuid::new_v4().to_string());
        let listed = read_entry(&path, true).unwrap();
        assert_eq!(listed.kind, "folder");
        assert_eq!(listed.has_contents, None);
        assert!(entry(&path).is_err());
        assert!(!needs_explicit_open(&path.join("ordinary-subfolder")));
    }

    #[test]
    fn accepts_one_filename_component() {
        let parent = Path::new("parent");
        assert_eq!(destination(parent, "設計.txt"), Ok(parent.join("設計.txt")));
        for name in ["", ".", "..", "../escape", "folder/child", "folder/"] {
            assert!(destination(parent, name).is_err(), "{name:?}");
        }
    }

    #[test]
    fn renaming_never_replaces_an_existing_item() -> Result<(), Box<dyn std::error::Error>> {
        let root = std::env::temp_dir().join(format!("strata-rename-{}", std::process::id()));
        fs::create_dir(&root)?;
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let source = root.join("source");
        let occupied = root.join("occupied");
        let free = root.join("free");
        fs::write(&source, "source data")?;
        fs::write(&occupied, "keep this")?;
        assert!(rename_without_overwrite(&source, &occupied).is_err());
        assert_eq!(fs::read_to_string(&occupied)?, "keep this");
        rename_without_overwrite(&source, &free)?;
        assert!(!source.exists());
        assert_eq!(fs::read_to_string(&free)?, "source data");
        Ok(())
    }
}
