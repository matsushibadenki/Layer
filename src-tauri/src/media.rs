use serde::Serialize;
use std::path::Path;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Media {
    Local,
    Network,
    Removable,
    #[default]
    Unknown,
}

pub fn for_path(path: &Path) -> Media {
    detect(path).unwrap_or_default()
}

pub fn root_volume_name() -> Option<&'static str> {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSArray, NSString, NSURLVolumeNameKey, NSURL};
        use std::sync::OnceLock;

        static NAME: OnceLock<Option<String>> = OnceLock::new();
        NAME.get_or_init(|| {
            let url = NSURL::fileURLWithPath(&NSString::from_str("/"));
            let key = unsafe { NSURLVolumeNameKey };
            let keys = NSArray::from_slice(&[key]);
            let values = url.resourceValuesForKeys_error(&keys).ok()?;
            let name = values.objectForKey(key)?.downcast::<NSString>().ok()?;
            let name = name.to_string();
            (!name.is_empty()).then_some(name)
        })
        .as_deref()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
fn detect(path: &Path) -> Option<Media> {
    use objc2_foundation::{
        NSArray, NSNumber, NSString, NSURLVolumeIsLocalKey, NSURLVolumeIsRemovableKey, NSURL,
    };
    let canonical = std::fs::canonicalize(path).ok()?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(canonical.to_str()?));
    // Foundation exports these as NSString constants.
    let (local, removable) = unsafe { (NSURLVolumeIsLocalKey, NSURLVolumeIsRemovableKey) };
    let keys = NSArray::from_slice(&[local, removable]);
    let values = url.resourceValuesForKeys_error(&keys).ok()?;
    let local = values.objectForKey(local)?.downcast::<NSNumber>().ok()?;
    if !local.boolValue() {
        return Some(Media::Network);
    }
    let removable = values
        .objectForKey(removable)
        .and_then(|value| value.downcast::<NSNumber>().ok());
    Some(if removable.is_some_and(|value| value.boolValue()) {
        Media::Removable
    } else {
        Media::Local
    })
}

#[cfg(target_os = "linux")]
pub(crate) fn linux_mount_point(field: &[u8]) -> std::io::Result<std::path::PathBuf> {
    use std::{ffi::OsString, io, os::unix::ffi::OsStringExt, path::PathBuf};
    let mut bytes = Vec::with_capacity(field.len());
    let mut input = field.iter().copied();
    while let Some(byte) = input.next() {
        bytes.push(if byte == b'\\' {
            // mountinfo escapes spaces, tabs, linefeeds and backslashes.
            match (input.next(), input.next(), input.next()) {
                (Some(b'0'), Some(b'4'), Some(b'0')) => b' ',
                (Some(b'0'), Some(b'1'), Some(b'1')) => b'\t',
                (Some(b'0'), Some(b'1'), Some(b'2')) => b'\n',
                (Some(b'1'), Some(b'3'), Some(b'4')) => b'\\',
                _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "mountinfo")),
            }
        } else {
            byte
        });
    }
    Ok(PathBuf::from(OsString::from_vec(bytes)))
}

#[cfg(target_os = "linux")]
fn linux_mount_kind(mount_type: &[u8], relative: &Path) -> Media {
    if matches!(
        mount_type,
        b"nfs"
            | b"nfs4"
            | b"cifs"
            | b"smb3"
            | b"smbfs"
            | b"afs"
            | b"ceph"
            | b"glusterfs"
            | b"davfs"
            | b"fuse.davfs"
            | b"fuse.sshfs"
            | b"fuse.curlftpfs"
            | b"fuse.glusterfs"
            | b"fuse.ceph"
            | b"fuse.smbnetfs"
            | b"fuse.webdav"
    ) {
        return Media::Network;
    }
    if mount_type == b"fuse.gvfsd-fuse" {
        let scheme = relative
            .components()
            .next()
            .and_then(|c| c.as_os_str().to_str())
            .and_then(|name| name.split_once(':').map(|(scheme, _)| scheme));
        // A GVfs mount also contains non-network backends such as trash, MTP and archives.
        if matches!(
            scheme,
            Some("smb-share" | "sftp" | "ftp" | "afp-volume" | "dav" | "nfs")
        ) {
            return Media::Network;
        }
    }
    if matches!(mount_type, b"iso9660" | b"udf") {
        return Media::Removable;
    }
    Media::Local
}

#[cfg(target_os = "linux")]
fn linux_mount<'a>(
    path: &Path,
    device: &[u8],
    info: &'a [u8],
) -> Option<(&'a [u8], std::path::PathBuf)> {
    info.split(|&b| b == b'\n')
        .filter_map(|line| {
            let mut fields = line.split(|&b| b == b' ');
            if fields.nth(2)? != device {
                return None;
            }
            let mount = linux_mount_point(fields.nth(1)?).ok()?;
            let relative = path.strip_prefix(&mount).ok()?.to_owned();
            let kind = fields.skip_while(|field| *field != b"-").nth(1)?;
            Some((mount, kind, relative))
        })
        .max_by_key(|(mount, _, _)| mount.as_os_str().len())
        .map(|(_, kind, relative)| (kind, relative))
}

#[cfg(target_os = "linux")]
fn detect(path: &Path) -> Option<Media> {
    use std::{fs, os::unix::fs::MetadataExt, path::PathBuf};
    let canonical = fs::canonicalize(path).ok()?;
    let dev = fs::metadata(&canonical).ok()?.dev();
    let device = format!("{}:{}", rustix::fs::major(dev), rustix::fs::minor(dev));
    let info = fs::read("/proc/self/mountinfo").ok()?;
    let (mount_type, relative) = linux_mount(&canonical, device.as_bytes(), &info)?;
    let kind = linux_mount_kind(mount_type, &relative);
    if kind != Media::Local {
        return Some(kind);
    }
    let block = PathBuf::from("/sys/dev/block").join(device);
    let removable = fs::canonicalize(block).ok().and_then(|block_path| {
        block_path
            .ancestors()
            .take_while(|path| path.starts_with("/sys/devices"))
            .find_map(|path| fs::read_to_string(path.join("removable")).ok())
    });
    Some(if removable.is_some_and(|flag| flag.trim() == "1") {
        Media::Removable
    } else {
        Media::Local
    })
}

#[cfg(windows)]
fn detect(path: &Path) -> Option<Media> {
    use std::{
        os::windows::ffi::OsStrExt,
        path::{Component, Prefix},
    };
    use windows_sys::Win32::{
        Storage::FileSystem::{GetDriveTypeW, GetVolumePathNameW},
        System::WindowsProgramming::{
            DRIVE_CDROM, DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOTE, DRIVE_REMOVABLE,
        },
    };
    if matches!(path.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _)))
    {
        return Some(Media::Network);
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut volume = vec![0u16; 32768];
    // The API writes a nul-terminated volume root, which GetDriveTypeW accepts.
    let found =
        unsafe { GetVolumePathNameW(wide.as_ptr(), volume.as_mut_ptr(), volume.len() as u32) != 0 };
    if !found {
        volume = path
            .ancestors()
            .last()?
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
    }
    match unsafe { GetDriveTypeW(volume.as_ptr()) } {
        DRIVE_REMOTE => Some(Media::Network),
        DRIVE_REMOVABLE | DRIVE_CDROM => Some(Media::Removable),
        DRIVE_FIXED | DRIVE_RAMDISK => Some(Media::Local),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn temporary_local_directory_has_volume_information() {
        let temp = tempfile::tempdir().unwrap();
        assert_eq!(for_path(temp.path()), Media::Local);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn network_mounts_use_type_device_and_path_boundaries() {
        let info = br"1 0 8:1 / / rw - ext4 /dev/sda1 rw
2 1 0:3 / /mnt/Team\040Files rw - cifs //host/team rw
3 1 0:4 / /mnt/Team\040Files/local rw - tmpfs none rw";
        let network = Path::new("/mnt/Team Files/docs");
        let (kind, relative) = linux_mount(network, b"0:3", info).unwrap();
        assert_eq!(linux_mount_kind(kind, &relative), Media::Network);
        let (kind, relative) =
            linux_mount(Path::new("/mnt/Team Files/local/a"), b"0:4", info).unwrap();
        assert_eq!(linux_mount_kind(kind, &relative), Media::Local);
        assert!(linux_mount(Path::new("/mnt/Team Files2"), b"0:3", info).is_none());
        assert_eq!(
            linux_mount_kind(b"fuse.sshfs", Path::new("")),
            Media::Network
        );
        assert_eq!(
            linux_mount_kind(b"fuse.gvfsd-fuse", Path::new("smb-share:server=nas/a")),
            Media::Network
        );
        assert_eq!(
            linux_mount_kind(b"fuse.gvfsd-fuse", Path::new("mtp:device=usb/a")),
            Media::Local
        );
    }
}
