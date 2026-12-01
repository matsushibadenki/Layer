use std::path::{Path, PathBuf};
use url::Url;

/// Interpret user-entered locations. Paths selected from a file listing already
/// use the native representation and do not go through these shortcuts.
pub fn resolve(input: &str, current: &Path, home: Option<&Path>) -> Result<PathBuf, String> {
    let invalid = || "invalidPath".to_owned();
    if input.is_empty() || input.contains('\0') {
        return Err(invalid());
    }
    let path = if input
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"))
    {
        let mut url = Url::parse(input).map_err(|_| invalid())?;
        if url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
        {
            return Err(invalid());
        }
        if url.host_str() == Some("localhost") {
            url.set_host(None).map_err(|_| invalid())?;
        }
        url.to_file_path().map_err(|_| invalid())?
    } else if input == "~" {
        home.ok_or_else(invalid)?.to_path_buf()
    } else if let Some(rest) = home_relative(input) {
        // Concatenate without allowing a second root marker to replace home.
        let relative = Path::new(rest);
        if relative.has_root() || has_prefix(relative) {
            return Err(invalid());
        }
        home.ok_or_else(invalid)?.join(relative)
    } else {
        typed_native(input, current)?
    };
    if !path.is_absolute() || path.to_str().is_none() {
        return Err(invalid());
    }
    // Resolve dot components using the filesystem, preserving symlink semantics.
    canonical(&path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => "pathMissing".into(),
        std::io::ErrorKind::NotADirectory => "invalidPath".into(),
        std::io::ErrorKind::PermissionDenied => "pathDenied".into(),
        _ => error.to_string(),
    })
}

fn home_relative(input: &str) -> Option<&str> {
    input.strip_prefix("~/").or_else(|| {
        #[cfg(windows)]
        {
            input.strip_prefix("~\\")
        }
        #[cfg(not(windows))]
        {
            None
        }
    })
}

fn has_prefix(path: &Path) -> bool {
    matches!(
        path.components().next(),
        Some(std::path::Component::Prefix(_))
    )
}

#[cfg(windows)]
fn typed_native(input: &str, current: &Path) -> Result<PathBuf, String> {
    let normalized = input.replace('/', "\\");
    let path = Path::new(&normalized);
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    if has_prefix(path) {
        // Drive-relative paths depend on a process-wide per-drive working directory.
        return Err("invalidPath".into());
    }
    if path.has_root()
        && current
            .ancestors()
            .last()
            .is_none_or(|root| !root.is_absolute())
    {
        return Err("invalidPath".into());
    }
    // Windows PathBuf preserves the current drive/share prefix when joining a root-relative path.
    Ok(current.join(path))
}

#[cfg(not(windows))]
fn typed_native(input: &str, current: &Path) -> Result<PathBuf, String> {
    let bytes = input.as_bytes();
    let windows_drive =
        matches!(bytes, [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic());
    if windows_drive || input.starts_with("\\\\") {
        return Err("invalidPath".into());
    }
    Ok(current.join(input))
}

#[cfg(any(windows, test))]
pub fn valid_windows_name(name: &str) -> bool {
    if name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|c| c <= '\u{1f}' || "<>:\"/\\|?*".contains(c))
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    !stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

pub fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    // On Windows this removes an unnecessary verbatim prefix while preserving
    // it where needed for paths Win32 cannot represent in ordinary form.
    dunce::canonicalize(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_relative_home_and_file_urls() {
        let root = tempfile::tempdir().unwrap();
        let child = root.path().join("資料 #1");
        std::fs::create_dir(&child).unwrap();
        let expected = canonical(&child).unwrap();
        assert_eq!(
            resolve("./資料 #1", root.path(), None),
            Ok(expected.clone())
        );
        assert_eq!(
            resolve("~/資料 #1", root.path(), Some(root.path())),
            Ok(expected.clone())
        );
        let url = Url::from_directory_path(&child).unwrap();
        assert_eq!(resolve(url.as_str(), root.path(), None), Ok(expected));
        assert!(resolve("file:///missing#fragment", root.path(), None).is_err());
    }

    #[cfg(not(windows))]
    #[test]
    fn preserves_literal_unix_backslashes() {
        let root = tempfile::tempdir().unwrap();
        let child = root.path().join("folder\\name");
        std::fs::create_dir(&child).unwrap();
        assert_eq!(
            resolve("folder\\name", root.path(), None),
            Ok(canonical(&child).unwrap())
        );
        assert_eq!(
            resolve(r"C:\Users", root.path(), None),
            Err("invalidPath".into())
        );
    }

    #[test]
    fn windows_filename_rules_reject_devices_and_streams() {
        for name in [
            "CON.txt",
            "LPT¹",
            "file.",
            "file ",
            "file.txt:stream",
            "a\\b",
            "a?b",
        ] {
            assert!(!valid_windows_name(name), "{name}");
        }
        assert!(valid_windows_name("資料 #1.txt"));
    }

    #[cfg(windows)]
    #[test]
    fn accepts_both_windows_separators_and_unc() {
        assert_eq!(
            typed_native("C:/Users/Public", Path::new(r"D:\Work")).unwrap(),
            Path::new(r"C:\Users\Public")
        );
        assert_eq!(
            typed_native("//server/share/folder", Path::new(r"D:\Work")).unwrap(),
            Path::new(r"\\server\share\folder")
        );
        assert!(typed_native("C:Users", Path::new(r"D:\Work")).is_err());
    }
}
