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
    pub has_contents: Option<bool>,
    pub color_label: Option<String>,
    pub bytes: Option<u64>,
    pub modified: Option<u64>,
    pub hidden: bool,
}

fn error(err: std::io::Error) -> String {
    match err.kind() {
        std::io::ErrorKind::PermissionDenied => "pathDenied".into(),
        std::io::ErrorKind::NotADirectory => "invalidPath".into(),
        _ => err.to_string(),
    }
}

pub fn entry(path: &Path) -> Result<Entry, String> {
    let info = fs::symlink_metadata(path).map_err(error)?;
    let target = if info.is_symlink() {
        fs::metadata(path).ok()
    } else {
        None
    };
    let kind = if target.as_ref().unwrap_or(&info).is_dir() {
        "folder"
    } else if info.is_file() || target.as_ref().is_some_and(|m| m.is_file()) {
        "file"
    } else {
        "other"
    };
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned();
    #[cfg(windows)]
    let platform_hidden = {
        use std::os::windows::fs::MetadataExt;
        info.file_attributes() & 2 != 0
    };
    #[cfg(not(windows))]
    let platform_hidden = false;
    Ok(Entry {
        path: path.to_str().ok_or("Filename is not valid Unicode")?.into(),
        hidden: name.starts_with('.') || platform_hidden,
        name,
        kind,
        has_contents: (kind == "folder")
            .then(|| folder_has_contents(path))
            .flatten(),
        color_label: crate::color_label::read(path),
        bytes: (kind == "file").then(|| target.as_ref().unwrap_or(&info).len()),
        modified: info
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs()),
    })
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
        .filter_map(|item| entry(&item.path()).ok())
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

#[cfg(unix)]
pub fn rename_without_overwrite(source: &Path, target: &Path) -> Result<(), String> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    renameat_with(CWD, source, CWD, target, RenameFlags::NOREPLACE)
        .map_err(|err| std::io::Error::from(err).to_string())
}

#[cfg(windows)]
pub fn rename_without_overwrite(source: &Path, target: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let source: Vec<u16> = source.as_os_str().encode_wide().chain([0]).collect();
    let target: Vec<u16> = target.as_os_str().encode_wide().chain([0]).collect();
    // The wide strings are NUL-terminated and remain live through the call.
    if unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), 0) } != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
