// Linux returns EXDEV when a rename crosses mounts. Copy into a private sibling
// first. Hold the original under a private name only during the final commit.
use crate::filesystem::rename_exclusive;
use std::{
    collections::HashMap,
    fs, io,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    process::Command,
};

type Tree = HashMap<PathBuf, Stamp>;

#[derive(PartialEq)]
struct Stamp {
    dev: u64,
    ino: u64,
    size: u64,
    mode: u32,
    kind: fs::FileType,
    color: Option<String>,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    fn new(path: &Path, m: &fs::Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            size: m.len(),
            mode: m.mode(),
            kind: m.file_type(),
            color: crate::color_label::read(path),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        }
    }
}

fn error(e: io::Error) -> String {
    match e.kind() {
        io::ErrorKind::AlreadyExists => "exists".into(),
        io::ErrorKind::PermissionDenied => "pathDenied".into(),
        _ => e.to_string(),
    }
}

fn contains_mount(root: &Path) -> io::Result<bool> {
    for line in fs::read("/proc/self/mountinfo")?.split(|&b| b == b'\n') {
        let Some(field) = line.split(|&b| b == b' ').nth(4) else {
            continue;
        };
        if crate::media::linux_mount_point(field)?.starts_with(root) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn scan(path: &Path, relative: &Path, tree: &mut Tree) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(error)?;
    if !(metadata.is_file() || metadata.is_dir() || metadata.is_symlink()) {
        return Err("unsupported".into());
    }
    tree.insert(relative.to_owned(), Stamp::new(path, &metadata));
    if metadata.is_dir() {
        for child in fs::read_dir(path).map_err(error)? {
            let child = child.map_err(error)?;
            scan(&child.path(), &relative.join(child.file_name()), tree)?;
        }
    }
    Ok(())
}

fn snapshot(path: &Path) -> Result<Tree, String> {
    if contains_mount(path).map_err(error)? {
        return Err("moveMounted".into());
    }
    let mut tree = Tree::new();
    scan(path, Path::new(""), &mut tree)?;
    Ok(tree)
}

fn commit(held: &Path, staged: &Path, target: &Path, original: &Tree) -> Result<(), String> {
    let mut current = snapshot(held)?;
    // Renaming the root changes just its ctime. All descendants must match.
    let root = Path::new("");
    current.get_mut(root).unwrap().changed = original[root].changed;
    if current != *original {
        return Err("moveChanged".into());
    }
    rename_exclusive(staged, target).map_err(error)?;
    // Flush data and the new directory entry on the destination mount before
    // removing the only remaining copy on the source mount.
    let destination = fs::File::open(target.parent().ok_or("invalidPath")?).map_err(error)?;
    rustix::fs::syncfs(&destination).map_err(|e| error(e.into()))?;

    remove_copied(held, root, original).map_err(|_| "moveCleanup".into())
}

// Walk only verified directories through pinned descriptors. Unlisted names and
// replacements are left in place, including edits from an open directory handle.
fn remove_copied(path: &Path, relative: &Path, original: &Tree) -> io::Result<()> {
    let changed = || io::Error::other("source changed");
    let expected = original.get(relative).ok_or_else(changed)?;
    let metadata = fs::symlink_metadata(path)?;
    if (metadata.dev(), metadata.ino(), metadata.mode())
        != (expected.dev, expected.ino, expected.mode)
    {
        return Err(changed());
    }
    if !metadata.is_dir() {
        if (metadata.mtime(), metadata.mtime_nsec(), metadata.len())
            != (expected.modified.0, expected.modified.1, expected.size)
        {
            return Err(changed());
        }
        return fs::remove_file(path);
    }
    let flags = rustix::fs::OFlags::DIRECTORY | rustix::fs::OFlags::NOFOLLOW;
    let dir = fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits() as i32)
        .open(path)?;
    let pinned = dir.metadata()?;
    if (pinned.dev(), pinned.ino()) != (expected.dev, expected.ino) {
        return Err(changed());
    }
    let anchor = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()));
    for child in fs::read_dir(&anchor)? {
        let name = child?.file_name();
        remove_copied(&anchor.join(&name), &relative.join(&name), original)?;
    }
    fs::remove_dir(path)
}

pub fn move_item(source: &Path, target: &Path) -> Result<(), String> {
    let parent = fs::canonicalize(source.parent().ok_or("invalidPath")?).map_err(error)?;
    let source = parent.join(source.file_name().ok_or("invalidPath")?);
    let original = snapshot(&source)?;
    let destination = target.parent().ok_or("invalidPath")?;
    let dest = fs::metadata(destination).map_err(error)?;
    if original
        .values()
        .any(|m| (m.dev, m.ino) == (dest.dev(), dest.ino()))
    {
        return Err("insideSource".into());
    }
    let stage = tempfile::Builder::new()
        .prefix(".layer-copy-")
        .tempdir_in(destination)
        .map_err(error)?;
    let staged = stage.path().join("item");
    // GNU cp preserves relative links, hard links, timestamps, mode and xattrs.
    let result = Command::new("cp")
        .args(["--archive", "--preserve=xattr", "--one-file-system", "--"])
        .arg(&source)
        .arg(&staged)
        .output()
        .map_err(error)?;
    if !result.status.success() {
        return Err(String::from_utf8_lossy(&result.stderr).trim().into());
    }
    // Different filename rules (e.g. case folding) must not merge two entries.
    let copy = snapshot(&staged)?;
    if copy.len() != original.len()
        || original.iter().any(|(path, before)| {
            copy.get(path).is_none_or(|after| {
                before.kind != after.kind
                    || before.color != after.color
                    || (!before.kind.is_dir() && before.size != after.size)
            })
        })
    {
        return Err("moveIncompatible".into());
    }
    if Stamp::new(&source, &fs::symlink_metadata(&source).map_err(error)?)
        != original[Path::new("")]
    {
        return Err("moveChanged".into());
    }

    let holding = tempfile::Builder::new()
        .prefix(".layer-move-")
        .tempdir_in(&parent)
        .map_err(error)?;
    let held = holding.path().join(source.file_name().unwrap());
    // Disarm automatic recursive cleanup before putting user data here. A
    // competing file at the old name must never be replaced during recovery.
    let holding = holding.keep();
    let result = rename_exclusive(&source, &held)
        .map_err(error)
        .and_then(|()| {
            let result = commit(&held, &staged, target, &original);
            if result.is_err() && rename_exclusive(&held, &source).is_err() {
                return Err(format!("moveRecovery\n{}", held.display()));
            }
            result
        });
    let _ = fs::remove_dir(holding);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_collision_and_source_edits_keep_both_items() {
        let source = tempfile::tempdir().unwrap();
        let held = source.path().join("held");
        fs::create_dir(&held).unwrap();
        let child = held.join("doc");
        fs::write(&child, b"original").unwrap();
        let original = snapshot(&held).unwrap();
        let staged = source.path().join("copied");
        fs::create_dir(&staged).unwrap();
        let occupied = source.path().join("new");
        fs::write(&occupied, b"keep").unwrap();
        assert!(commit(&held, &staged, &occupied, &original).is_err());
        assert_eq!(fs::read(&occupied).unwrap(), b"keep");
        fs::write(&child, b"updated").unwrap();
        assert_eq!(
            commit(&held, &staged, &occupied, &original),
            Err("moveChanged".into())
        );
        assert_eq!(fs::read(child).unwrap(), b"updated");
    }

    #[test]
    fn excludes_mount_roots_and_preserves_link_targets() {
        assert!(contains_mount(Path::new("/")).unwrap());
        let folder = tempfile::tempdir().unwrap();
        let link = folder.path().join("mounted");
        std::os::unix::fs::symlink("/proc", &link).unwrap();
        assert_eq!(snapshot(&link).unwrap().len(), 1);
    }

    #[test]
    fn real_cross_mount_batch_preserves_metadata_and_can_retry_a_collision() {
        use crate::transfer::Clipboard;
        let root = tempfile::tempdir().unwrap();
        let mount = std::env::var_os("LAYER_TEST_OTHER_MOUNT").unwrap_or_else(|| "/dev/shm".into());
        let Ok(dest) = tempfile::tempdir_in(&mount) else {
            eprintln!("Cross-mount test needs a writable second filesystem");
            assert!(std::env::var_os("LAYER_TEST_OTHER_MOUNT").is_none());
            return;
        };
        if fs::metadata(root.path()).unwrap().dev() == fs::metadata(dest.path()).unwrap().dev() {
            assert!(
                std::env::var_os("LAYER_TEST_OTHER_MOUNT").is_none(),
                "Expected distinct filesystems"
            );
            return;
        }
        let folder = root.path().join("資料");
        fs::create_dir(&folder).unwrap();
        let doc = folder.join("a");
        fs::write(&doc, b"data").unwrap();
        crate::color_label::write(&doc, "blue").unwrap();
        fs::hard_link(&doc, folder.join("b")).unwrap();
        std::os::unix::fs::symlink("missing", folder.join("link")).unwrap();
        let stamp = fs::metadata(&doc).unwrap();
        let second = root.path().join("two");
        fs::write(&second, b"two").unwrap();
        let taken = dest.path().join("two");
        fs::write(&taken, b"existing").unwrap();
        let mut batch = Clipboard {
            paths: vec![folder.clone(), second.clone()],
            cutting: true,
        };
        let (done, err) = batch.paste(dest.path());
        let output = dest.path().join("資料");
        assert_eq!(done, [output.clone()], "{err:?}");
        assert_eq!(err, Some(("two".into(), "exists".into())));
        assert_eq!(batch.paths, [second.clone()]);
        assert!(!folder.exists());
        assert_eq!(fs::read(output.join("a")).unwrap(), b"data");
        let got = fs::metadata(output.join("a")).unwrap();
        assert_eq!(got.ino(), fs::metadata(output.join("b")).unwrap().ino());
        assert_eq!(
            (got.mtime(), got.mtime_nsec()),
            (stamp.mtime(), stamp.mtime_nsec())
        );
        assert_eq!(
            crate::color_label::read(&output.join("a")).as_deref(),
            Some("blue")
        );
        assert_eq!(
            fs::read_link(output.join("link")).unwrap(),
            Path::new("missing")
        );
        assert_eq!(fs::read(&taken).unwrap(), b"existing");
        fs::remove_file(&taken).unwrap();
        assert_eq!(batch.paste(dest.path()), (vec![taken], None));
        assert!(!second.exists());
    }
}
