use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Permissions {
    Posix { bits: u32, version: String },
    Readonly { readonly: bool, version: String },
}

#[derive(Deserialize)]
pub struct Change {
    pub expected: Permissions,
    pub value: u32,
}

#[cfg(unix)]
fn posix(mode: u32, dev: u64, ino: u64) -> Permissions {
    Permissions::Posix {
        bits: mode & 0o7777,
        version: format!("{dev:x}:{ino:x}"),
    }
}

#[cfg(unix)]
pub fn read(info: &fs::Metadata) -> Option<Permissions> {
    use std::os::unix::fs::MetadataExt;
    (info.is_file() || info.is_dir()).then(|| posix(info.mode(), info.dev(), info.ino()))
}

#[cfg(windows)]
pub fn read(info: &fs::Metadata) -> Option<Permissions> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    (info.is_file() && info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0).then(|| {
        Permissions::Readonly {
            readonly: info.permissions().readonly(),
            version: format!("{:x}:{:x}", info.creation_time(), info.file_size()),
        }
    })
}

fn access_error(error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound => "missing".into(),
        io::ErrorKind::PermissionDenied => "permissionDenied".into(),
        _ => error.to_string(),
    }
}

fn verify(current: Option<Permissions>, expected: &Permissions) -> Result<(), String> {
    let current = current.ok_or("unsupported")?;
    if &current != expected {
        return Err("permissionsChanged".into());
    }
    Ok(())
}

#[cfg(unix)]
fn new_mode(change: &Change) -> Result<u32, String> {
    let Permissions::Posix { bits, .. } = &change.expected else {
        return Err("unsupported".into());
    };
    if change.value > 0o777 {
        return Err("unsupported".into());
    }
    Ok((bits & 0o7000) | change.value)
}

#[cfg(target_os = "linux")]
pub fn edit(path: &Path, change: &Change) -> Result<(), String> {
    use rustix::fs::{open, Mode, OFlags};
    use std::os::{fd::AsRawFd, unix::fs::PermissionsExt};
    let mode = new_mode(change)?;
    let fd = fs::File::from(
        open(
            path,
            OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| access_error(e.into()))?,
    );
    verify(
        read(&fd.metadata().map_err(access_error)?),
        &change.expected,
    )?;
    // Follow our own open descriptor, including for files currently set to 000.
    fs::set_permissions(
        format!("/proc/self/fd/{}", fd.as_raw_fd()),
        fs::Permissions::from_mode(mode),
    )
    .map_err(access_error)
}

#[cfg(target_os = "macos")]
pub fn edit(path: &Path, change: &Change) -> Result<(), String> {
    use rustix::fs::{chmodat, open, openat, statat, AtFlags, FileType, Mode, OFlags};
    use std::os::unix::fs::PermissionsExt;
    let mode = new_mode(change)?;
    let name = path.file_name().ok_or("invalidPath")?;
    let parent = open(
        path.parent().ok_or("invalidPath")?,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| access_error(e.into()))?;
    let flags = AtFlags::SYMLINK_NOFOLLOW;
    let stat = statat(&parent, name, flags).map_err(|e| access_error(e.into()))?;
    let kind = FileType::from_raw_mode(stat.st_mode as _);
    let current = matches!(kind, FileType::RegularFile | FileType::Directory)
        .then(|| posix(u32::from(stat.st_mode), stat.st_dev as u64, stat.st_ino));
    verify(current, &change.expected)?;
    match openat(
        &parent,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => {
            let file = fs::File::from(fd);
            verify(
                read(&file.metadata().map_err(access_error)?),
                &change.expected,
            )?;
            file.set_permissions(fs::Permissions::from_mode(mode))
                .map_err(access_error)
        }
        // Owners can restore mode 000 without being able to open the item for reading.
        Err(rustix::io::Errno::ACCESS) => {
            chmodat(&parent, name, Mode::from_raw_mode(mode as _), flags)
                .map_err(|e| access_error(e.into()))
        }
        Err(error) => Err(access_error(error.into())),
    }
}

#[cfg(windows)]
pub fn edit(path: &Path, change: &Change) -> Result<(), String> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FileBasicInfo, SetFileInformationByHandle, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY,
        FILE_BASIC_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_WRITE_ATTRIBUTES,
    };
    if !matches!(change.expected, Permissions::Readonly { .. }) || change.value > 1 {
        return Err("unsupported".into());
    }
    let file = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(access_error)?;
    let info = file.metadata().map_err(access_error)?;
    verify(read(&info), &change.expected)?;
    use std::os::windows::{fs::MetadataExt, io::AsRawHandle};
    let attributes = info.file_attributes() & !(FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_NORMAL);
    let attributes = attributes
        | if change.value == 1 {
            FILE_ATTRIBUTE_READONLY
        } else {
            0
        };
    let basic = FILE_BASIC_INFO {
        FileAttributes: if attributes == 0 {
            FILE_ATTRIBUTE_NORMAL
        } else {
            attributes
        },
        ..Default::default()
    };
    // Zero timestamps leave their existing values in place. Use the handle
    // opened above so a renamed or reparse-point replacement is not followed.
    let result = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileBasicInfo,
            (&basic as *const FILE_BASIC_INFO).cast(),
            std::mem::size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    if result == 0 {
        return Err(access_error(io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    #[test]
    fn owner_can_restore_permissions_after_removing_read_access() {
        let dir = tempfile::tempdir().unwrap();
        for directory in [false, true] {
            let path = dir.path().join(if directory { "folder" } else { "file" });
            if directory {
                fs::create_dir(&path).unwrap();
            } else {
                fs::write(&path, b"original").unwrap();
            }
            let special = if directory { 0o1000 } else { 0 };
            fs::set_permissions(&path, fs::Permissions::from_mode(special)).unwrap();
            let expected = read(&fs::symlink_metadata(&path).unwrap()).unwrap();
            edit(
                &path,
                &Change {
                    expected,
                    value: 0o700,
                },
            )
            .unwrap();
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
                special | 0o700
            );
            if !directory {
                assert_eq!(fs::read(&path).unwrap(), b"original");
            }
        }
    }

    #[test]
    fn stale_permissions_and_symlink_replacements_do_not_change_the_target() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        let target = dir.path().join("target");
        fs::write(&path, b"a").unwrap();
        fs::write(&target, b"b").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        let change = Change {
            expected: read(&fs::metadata(&path).unwrap()).unwrap(),
            value: 0o777,
        };
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(edit(&path, &change), Err("permissionsChanged".into()));
        fs::remove_file(&path).unwrap();
        symlink(&target, &path).unwrap();
        assert_eq!(edit(&path, &change), Err("unsupported".into()));
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
