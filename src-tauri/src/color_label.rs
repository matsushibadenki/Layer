use std::{io, path::Path};

pub const COLORS: [&str; 7] = ["red", "orange", "yellow", "green", "blue", "purple", "gray"];

pub fn read(path: &Path) -> Option<String> {
    let value = storage::read(path).ok()??;
    COLORS
        .iter()
        .find(|color| color.as_bytes() == value)
        .map(|color| (*color).to_owned())
}

pub fn write(path: &Path, value: &str) -> io::Result<()> {
    if value != "none" && !COLORS.contains(&value) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    storage::write(path, value)
}

pub fn copy(source: &Path, target: &Path) -> io::Result<()> {
    if let Some(color) = read(source) {
        if read(target).as_deref() != Some(&color) {
            write(target, &color)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
mod storage {
    use super::*;
    const NAME: &str = "user.layer.color";
    pub fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
        xattr::get(path, NAME)
    }
    pub fn write(path: &Path, value: &str) -> io::Result<()> {
        if value == "none" {
            if read(path)?.is_some() {
                xattr::remove(path, NAME)?;
            }
            Ok(())
        } else {
            xattr::set(path, NAME, value.as_bytes())
        }
    }
}

#[cfg(windows)]
mod storage {
    use super::*;
    use std::{
        fs,
        io::{Read, Write},
        os::windows::fs::{MetadataExt, OpenOptionsExt},
        path::PathBuf,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    };

    fn stream(path: &Path) -> io::Result<PathBuf> {
        if fs::symlink_metadata(path)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let mut name = path.as_os_str().to_os_string();
        name.push(":Layer.Color");
        Ok(name.into())
    }
    pub fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
        let mut bytes = Vec::new();
        match fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(stream(path)?)
        {
            Ok(file) => {
                file.take(8).read_to_end(&mut bytes)?;
                Ok(Some(bytes))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
    pub fn write(path: &Path, value: &str) -> io::Result<()> {
        let stream = stream(path)?;
        if value == "none" {
            return match fs::remove_file(stream) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                other => other,
            };
        }
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(stream)?
            .write_all(value.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filesystem::{entry, rename_without_overwrite};
    use std::fs;
    #[test]
    fn folder_contents_and_label_survive_rename() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("資料");
        fs::create_dir(&path).unwrap();
        assert_eq!(entry(&path).unwrap().has_contents, Some(false));
        fs::write(path.join(".hidden"), "").unwrap();
        assert_eq!(entry(&path).unwrap().has_contents, Some(true));
        write(&path, "red").unwrap();
        let renamed = root.path().join("renamed");
        rename_without_overwrite(&path, &renamed).unwrap();
        assert_eq!(entry(&renamed).unwrap().color_label.as_deref(), Some("red"));
        write(&renamed, "none").unwrap();
        assert!(read(&renamed).is_none());
        assert!(write(&renamed, "unknown").is_err());
    }
    #[test]
    fn copying_a_tree_preserves_nested_labels() {
        let root = tempfile::tempdir().unwrap();
        let from = root.path().join("from");
        let to = root.path().join("to");
        fs::create_dir(&from).unwrap();
        fs::create_dir(&to).unwrap();
        fs::write(from.join("child"), "example").unwrap();
        write(&from, "blue").unwrap();
        write(&from.join("child"), "purple").unwrap();
        let mut clipboard = crate::transfer::Clipboard {
            paths: vec![from],
            cutting: false,
        };
        assert_eq!(clipboard.paste(&to).1, None);
        assert_eq!(read(&to.join("from")).as_deref(), Some("blue"));
        assert_eq!(read(&to.join("from/child")).as_deref(), Some("purple"));
    }
}
