use crate::{filesystem::rename_without_overwrite, transfer::copy_item};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};
use zip::{write::SimpleFileOptions, ZipWriter};

fn checked(command: &mut Command) -> Result<(), String> {
    let result = command.output().map_err(|e| e.to_string())?;
    if result.status.success() {
        return Ok(());
    }
    let reason = String::from_utf8_lossy(&result.stderr).trim().to_owned();
    Err(if reason.is_empty() {
        "unsupported".into()
    } else {
        reason
    })
}

// Build privately, then publish with no replacement even when another window
// creates the same output name between choosing the name and publishing it.
fn publish(
    payload: &Path,
    directory: &Path,
    stem: &str,
    extension: &str,
) -> Result<PathBuf, String> {
    for index in 1.. {
        let suffix = if index == 1 {
            String::new()
        } else {
            format!(" {index}")
        };
        let target = directory.join(format!("{stem}{suffix}{extension}"));
        match rename_without_overwrite(payload, &target) {
            Ok(()) => return Ok(target),
            Err(_) if target.symlink_metadata().is_ok() => continue,
            Err(error) => return Err(error),
        }
    }
    unreachable!()
}

fn zip_item(writer: &mut ZipWriter<fs::File>, path: &Path, member: &str) -> Result<(), String> {
    let info = path.symlink_metadata().map_err(|e| e.to_string())?;
    let mut options = SimpleFileOptions::default().large_file(info.len() >= u32::MAX as u64);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        options = options.unix_permissions(info.permissions().mode());
    }
    if info.is_symlink() {
        let target = fs::read_link(path).map_err(|e| e.to_string())?;
        writer
            .add_symlink(member, target.to_str().ok_or("invalidPath")?, options)
            .map_err(|e| e.to_string())?;
    } else if info.is_dir() {
        writer
            .add_directory(format!("{member}/"), options)
            .map_err(|e| e.to_string())?;
        for child in fs::read_dir(path).map_err(|e| e.to_string())? {
            let child = child.map_err(|e| e.to_string())?;
            let name = child.file_name();
            zip_item(
                writer,
                &child.path(),
                &format!("{member}/{}", name.to_str().ok_or("invalidPath")?),
            )?;
        }
    } else if info.is_file() {
        writer
            .start_file(member, options)
            .map_err(|e| e.to_string())?;
        let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
        io::copy(&mut file, writer).map_err(|e| e.to_string())?;
    } else {
        return Err("unsupported".into());
    }
    Ok(())
}

pub fn archive(directory: &Path, paths: &[String]) -> Result<PathBuf, String> {
    let first = paths.first().ok_or("missing")?;
    let stage = tempfile::Builder::new()
        .prefix(".layer-archive-")
        .tempdir_in(directory)
        .map_err(|e| e.to_string())?;
    let payload = stage.path().join("archive");
    let mut writer = ZipWriter::new(fs::File::create(&payload).map_err(|e| e.to_string())?);
    for source in paths {
        let path = Path::new(source);
        let member = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("invalidPath")?;
        zip_item(&mut writer, path, member)?;
    }
    writer
        .finish()
        .and_then(|f| Ok(f.sync_all()?))
        .map_err(|e| e.to_string())?;
    let stem = if paths.len() == 1 {
        Path::new(first)
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("invalidPath")?
    } else {
        "Archive"
    };
    publish(&payload, directory, stem, ".zip")
}

pub fn sibling(source: &Path, alias: bool) -> Result<PathBuf, String> {
    let parent = source.parent().ok_or("invalidPath")?;
    let name = source
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("invalidPath")?;
    let stage = tempfile::Builder::new()
        .prefix(".layer-item-")
        .tempdir_in(parent)
        .map_err(|e| e.to_string())?;
    let payload = stage.path().join(if cfg!(windows) && alias {
        "item.lnk"
    } else {
        "item"
    });
    if alias {
        create_alias(source, &payload)?;
        return publish(
            &payload,
            parent,
            &format!("{name} alias"),
            if cfg!(windows) { ".lnk" } else { "" },
        );
    }
    copy_item(source, &payload).map_err(|e| e.to_string())?;
    let (stem, extension) = if source.is_dir() {
        (name, String::new())
    } else {
        (
            source.file_stem().and_then(|s| s.to_str()).unwrap_or(name),
            source
                .extension()
                .map(|s| format!(".{}", s.to_string_lossy()))
                .unwrap_or_default(),
        )
    };
    publish(&payload, parent, &format!("{stem} copy"), &extension)
}

#[cfg(target_os = "macos")]
fn file_url(path: &Path) -> Result<objc2::rc::Retained<objc2_foundation::NSURL>, String> {
    Ok(objc2_foundation::NSURL::fileURLWithPath(
        &objc2_foundation::NSString::from_str(path.to_str().ok_or("invalidPath")?),
    ))
}

#[cfg(target_os = "macos")]
fn create_alias(source: &Path, target: &Path) -> Result<(), String> {
    use objc2_foundation::{NSURLBookmarkCreationOptions, NSURL};
    let data = file_url(source)?
        .bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(
            NSURLBookmarkCreationOptions::SuitableForBookmarkFile,
            None,
            None,
        )
        .map_err(|e| e.to_string())?;
    NSURL::writeBookmarkData_toURL_options_error(&data, file_url(target)?.as_ref(), 0)
        .map_err(|e| e.to_string())
}
#[cfg(target_os = "linux")]
fn create_alias(source: &Path, target: &Path) -> Result<(), String> {
    std::os::unix::fs::symlink(source, target).map_err(|e| e.to_string())
}
#[cfg(windows)]
fn shell(script: &str, path: &Path) -> Command {
    let mut cmd = Command::new("powershell.exe");
    cmd.env("LAYER_ITEM", path)
        .args(["-NoProfile", "-NonInteractive", "-Command", script]);
    cmd
}
#[cfg(windows)]
fn create_alias(source: &Path, target: &Path) -> Result<(), String> {
    checked(shell("$ErrorActionPreference='Stop'; $s=(New-Object -ComObject WScript.Shell).CreateShortcut($env:LAYER_LINK); $s.TargetPath=$env:LAYER_ITEM; $s.Save()", source).env("LAYER_LINK",target))
}

pub fn trash(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    return checked(Command::new("gio").args(["trash", "--"]).arg(path));
    #[cfg(target_os = "macos")]
    return objc2_foundation::NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(file_url(path)?.as_ref(), None)
        .map_err(|e| e.to_string());
    #[cfg(windows)]
    return checked(&mut shell("$ErrorActionPreference='Stop'; Add-Type -AssemblyName Microsoft.VisualBasic; $p=$env:LAYER_ITEM; if ([IO.Directory]::Exists($p)) { [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteDirectory($p,'OnlyErrorDialogs','SendToRecycleBin') } else { [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile($p,'OnlyErrorDialogs','SendToRecycleBin') }", path));
}

pub fn reveal(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    return checked(Command::new("/usr/bin/open").arg("-R").arg(path));
    #[cfg(windows)]
    return Command::new("explorer.exe")
        .arg(format!("/select,{}", path.display()))
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string());
    #[cfg(target_os = "linux")]
    {
        let url = url::Url::from_file_path(path).map_err(|_| "invalidPath")?;
        // GVariant accepts JSON double-quoted strings. Encode apostrophes and control characters.
        let items = serde_json::to_string(&[url.as_str()]).map_err(|e| e.to_string())?;
        if checked(Command::new("gdbus").args([
            "call",
            "--session",
            "--dest",
            "org.freedesktop.FileManager1",
            "--object-path",
            "/org/freedesktop/FileManager1",
            "--method",
            "org.freedesktop.FileManager1.ShowItems",
            &items,
            "",
        ]))
        .is_ok()
        {
            return Ok(());
        }
        open::that_detached(path.parent().ok_or("invalidPath")?).map_err(|e| e.to_string())
    }
}

pub fn terminal(directory: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    return checked(
        Command::new("/usr/bin/open")
            .args(["-a", "Terminal"])
            .arg(directory),
    );
    #[cfg(windows)]
    return Command::new("cmd.exe")
        .args(["/D", "/C", "start", "", "cmd.exe", "/D"])
        .current_dir(directory)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string());
    #[cfg(target_os = "linux")]
    {
        for program in [
            "xdg-terminal-exec",
            "x-terminal-emulator",
            "gnome-terminal",
            "konsole",
            "xterm",
        ] {
            if Command::new(program).current_dir(directory).spawn().is_ok() {
                return Ok(());
            }
        }
        Err("unsupported".into())
    }
}

#[tauri::command]
pub async fn open_with(window: tauri::WebviewWindow, path: String) -> Result<(), String> {
    let dialog = rfd::AsyncFileDialog::new().set_parent(&window);
    #[cfg(target_os = "macos")]
    let dialog = dialog
        .set_directory("/Applications")
        .add_filter("Applications", &["app"]);
    #[cfg(target_os = "linux")]
    let dialog = dialog.set_directory("/usr/share/applications");
    #[cfg(windows)]
    let dialog = dialog.add_filter("Applications", &["exe"]);
    let Some(app) = dialog.pick_file().await else {
        return Ok(());
    };
    #[cfg(target_os = "macos")]
    let result = Command::new("/usr/bin/open")
        .arg("-a")
        .arg(app.path())
        .arg(&path)
        .spawn();
    #[cfg(target_os = "linux")]
    let result = {
        if app.path().extension().is_some_and(|s| s == "desktop") {
            // gio is the launcher. Its exit status reports invalid desktop entries.
            // Inherit its output so a long-running GUI cannot keep a pipe open.
            return tauri::async_runtime::spawn_blocking(move || {
                let status = Command::new("gio")
                    .arg("launch")
                    .arg(app.path())
                    .arg(path)
                    .status()
                    .map_err(|e| e.to_string())?;
                if status.success() {
                    Ok(())
                } else {
                    Err("appLaunchFailed".into())
                }
            })
            .await
            .map_err(|e| e.to_string())?;
        }
        Command::new(app.path()).arg(&path).spawn()
    };
    #[cfg(windows)]
    let result = Command::new(app.path()).arg(&path).spawn();
    result.map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn share_items(window: tauri::WebviewWindow, paths: Vec<String>) -> Result<(), String> {
    if paths.is_empty() {
        return Err("missing".into());
    }
    #[cfg(target_os = "macos")]
    {
        use objc2::AnyThread;
        use objc2_app_kit::{NSSharingServicePicker, NSWindow};
        use objc2_foundation::{NSArray, NSPoint, NSRect, NSRectEdge, NSSize};
        let (tx, rx) = tokio::sync::oneshot::channel();
        let host = window.clone();
        window
            .run_on_main_thread(move || {
                let result = (|| -> Result<(), String> {
                    let pointer = host.ns_window().map_err(|e| e.to_string())?;
                    // Tauri owns this NSWindow. Only borrow it during its main-thread callback.
                    let view = unsafe { &*pointer.cast::<NSWindow>() }
                        .contentView()
                        .ok_or("missing")?;
                    let urls = paths
                        .iter()
                        .map(|p| file_url(Path::new(p)))
                        .collect::<Result<Vec<_>, _>>()?;
                    let array = NSArray::from_retained_slice(&urls);
                    // File URLs are among the item types accepted by NSSharingServicePicker.
                    let picker = unsafe {
                        NSSharingServicePicker::initWithItems(
                            NSSharingServicePicker::alloc(),
                            array.cast_unchecked(),
                        )
                    };
                    let pos = view.convertPoint_fromView(
                        unsafe { &*pointer.cast::<NSWindow>() }.mouseLocationOutsideOfEventStream(),
                        None,
                    );
                    picker.showRelativeToRect_ofView_preferredEdge(
                        NSRect::new(NSPoint::new(pos.x, pos.y), NSSize::new(1., 1.)),
                        &view,
                        NSRectEdge::MaxY,
                    );
                    Ok(())
                })();
                let _ = tx.send(result);
            })
            .map_err(|e| e.to_string())?;
        return rx.await.map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "linux")]
    {
        let _ = window;
        let mut command = Command::new("xdg-email");
        for path in paths {
            command.arg("--attach").arg(path);
        }
        // Some mail clients keep xdg-email running until the compose window closes.
        return tauri::async_runtime::spawn_blocking(move || checked(&mut command))
            .await
            .map_err(|e| e.to_string())?;
    }
    #[cfg(windows)]
    {
        let _ = window;
        if paths.len() != 1 {
            return Err("unsupported".into());
        }
        return checked(&mut shell("$ErrorActionPreference='Stop'; $p=$env:LAYER_ITEM; $f=(New-Object -ComObject Shell.Application).Namespace([IO.Path]::GetDirectoryName($p)); $f.ParseName([IO.Path]::GetFileName($p)).InvokeVerb('modernshare')", Path::new(&paths[0])));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_and_archive_preserve_existing_names_and_contents(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("資料.v1");
        fs::create_dir(&folder)?;
        fs::write(folder.join(".notes"), b"abc")?;
        fs::write(dir.path().join("資料.v1 copy"), b"keep")?;
        let copy = sibling(&folder, false)?;
        assert_eq!(copy.file_name().unwrap(), "資料.v1 copy 2");
        assert_eq!(fs::read(copy.join(".notes"))?, b"abc");
        fs::write(dir.path().join("資料.v1.zip"), b"keep")?;
        let archive = archive(dir.path(), &[folder.to_str().unwrap().into()])?;
        assert_eq!(archive.file_name().unwrap(), "資料.v1 2.zip");
        let mut zip = zip::ZipArchive::new(fs::File::open(archive)?)?;
        assert!(zip.by_name("資料.v1/")?.is_dir());
        assert_eq!(io::read_to_string(zip.by_name("資料.v1/.notes")?)?, "abc");
        assert_eq!(fs::read(dir.path().join("資料.v1.zip"))?, b"keep");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn archive_stores_links_without_following_them() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let link = dir.path().join("loop");
        std::os::unix::fs::symlink(".", &link)?;
        let file = dir.path().join("text.txt");
        fs::write(&file, b"hello")?;
        let paths = [link.to_str().unwrap().into(), file.to_str().unwrap().into()];
        let mut zip = zip::ZipArchive::new(fs::File::open(archive(dir.path(), &paths)?)?)?;
        assert_eq!(zip.len(), 2);
        assert!(zip.by_name("loop")?.is_symlink());
        assert_eq!(io::read_to_string(zip.by_name("loop")?)?, ".");
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn finder_alias_contains_a_resolvable_bookmark() -> Result<(), Box<dyn std::error::Error>> {
        use objc2_foundation::{NSURLBookmarkResolutionOptions, NSURL};
        let dir = tempfile::tempdir()?;
        let original = dir.path().join("test.txt");
        fs::write(&original, b"hello")?;
        let alias = sibling(&original, true)?;
        let data = NSURL::bookmarkDataWithContentsOfURL_error(file_url(&alias)?.as_ref())
            .map_err(|e| e.to_string())?;
        let resolved = unsafe {
            NSURL::URLByResolvingBookmarkData_options_relativeToURL_bookmarkDataIsStale_error(
                &data,
                NSURLBookmarkResolutionOptions::WithoutUI,
                None,
                std::ptr::null_mut(),
            )
        }
        .map_err(|e| e.to_string())?;
        assert_eq!(
            fs::canonicalize(resolved.path().unwrap().to_string())?,
            fs::canonicalize(original)?
        );
        Ok(())
    }
}
