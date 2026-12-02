use crate::filesystem::rename_without_overwrite;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub struct Clipboard {
    pub paths: Vec<PathBuf>,
    pub cutting: bool,
}

impl Clipboard {
    /// Completed moves must never be replayed. On a partial batch keep only pending items.
    pub fn paste(&mut self, directory: &Path) -> (Vec<PathBuf>, Option<(String, String)>) {
        let mut completed = Vec::new();
        for (index, source) in self.paths.iter().enumerate() {
            match transfer(source, directory, self.cutting) {
                Ok(target) => completed.push(target),
                Err(reason) => {
                    let name = source
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    self.paths.drain(..index);
                    return (completed, Some((name, reason)));
                }
            }
        }
        if self.cutting {
            self.paths.clear();
        }
        (completed, None)
    }
}

fn transfer(source: &Path, directory: &Path, cutting: bool) -> Result<PathBuf, String> {
    let target = directory.join(source.file_name().ok_or("invalidPath")?);
    let info = fs::symlink_metadata(source).map_err(|e| e.to_string())?;
    let directory = fs::canonicalize(directory).map_err(|e| e.to_string())?;
    let parent =
        fs::canonicalize(source.parent().ok_or("invalidPath")?).map_err(|e| e.to_string())?;
    if cutting && parent == directory {
        return Ok(target);
    }
    if info.is_dir() && directory.starts_with(fs::canonicalize(source).map_err(|e| e.to_string())?)
    {
        return Err("insideSource".into());
    }
    if target.symlink_metadata().is_ok() {
        return Err("exists".into());
    }
    if cutting {
        match crate::filesystem::rename_exclusive(source, &target) {
            Ok(()) => {}
            #[cfg(target_os = "linux")]
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
                crate::volume_move::move_item(source, &target)?;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err("exists".into()),
            Err(e) => return Err(e.to_string()),
        }
    } else {
        let stage = tempfile::Builder::new()
            .prefix(".layer-copy-")
            .tempdir_in(&directory)
            .map_err(|e| e.to_string())?;
        let payload = stage.path().join("item");
        copy_item(source, &payload).map_err(|e| e.to_string())?;
        rename_without_overwrite(&payload, &target)?;
    }
    Ok(target)
}

pub(crate) fn copy_item(source: &Path, target: &Path) -> io::Result<()> {
    let info = fs::symlink_metadata(source)?;
    if info.is_symlink() {
        let link = fs::read_link(source)?;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(link, target)?;
            return crate::color_label::copy(source, target);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::{symlink_dir, symlink_file, FileTypeExt};
            return if info.file_type().is_symlink_dir() {
                symlink_dir(link, target)
            } else {
                symlink_file(link, target)
            };
        }
    }
    if info.is_file() {
        fs::copy(source, target)?;
        // fs::copy has already applied the source mode. Permit a label write on
        // the private staged file before restoring a read-only Unix mode.
        #[cfg(unix)]
        if info.permissions().readonly() && crate::color_label::read(source).is_some() {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(
                target,
                fs::Permissions::from_mode(info.permissions().mode() | 0o200),
            )?;
            crate::color_label::copy(source, target)?;
            return fs::set_permissions(target, info.permissions());
        }
        return crate::color_label::copy(source, target);
    }
    if !info.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Unsupported file type",
        ));
    }
    fs::create_dir(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        copy_item(&entry.path(), &target.join(entry.file_name()))?;
    }
    crate::color_label::copy(source, target)?;
    fs::set_permissions(target, info.permissions())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_batch_retries_only_unfinished_items() {
        for cutting in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let to = root.path().join("to");
            fs::create_dir(&to).unwrap();
            let paths: Vec<_> = ["a", "b"].iter().map(|s| root.path().join(s)).collect();
            for p in &paths {
                fs::write(p, b"original").unwrap();
            }
            fs::write(to.join("b"), b"occupied").unwrap();
            let mut clipboard = Clipboard {
                paths: paths.clone(),
                cutting,
            };
            let (done, error) = clipboard.paste(&to);
            assert_eq!(done, [to.join("a")]);
            assert_eq!(error, Some(("b".into(), "exists".into())));
            assert_eq!(clipboard.paths, [paths[1].clone()]);
            assert_eq!(fs::read(to.join("b")).unwrap(), b"occupied");
            fs::remove_file(to.join("b")).unwrap();
            assert_eq!(clipboard.paste(&to), (vec![to.join("b")], None));
            assert_eq!(paths[0].exists(), !cutting);
        }
    }
    #[test]
    fn copies_trees_and_rejects_descendants() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("資料");
        let nested = dir.join("nested");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("item"), b"123").unwrap();
        assert_eq!(transfer(&dir, &nested, false).unwrap_err(), "insideSource");
        let dest = root.path().join("dest");
        fs::create_dir(&dest).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("missing", dir.join("link")).unwrap();
        let result = transfer(&dir, &dest, false).unwrap();
        assert_eq!(fs::read(result.join("nested/item")).unwrap(), b"123");
        #[cfg(unix)]
        assert_eq!(
            fs::read_link(result.join("link")).unwrap(),
            Path::new("missing")
        );
    }
}
