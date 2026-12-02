use crate::remote_store::{Bookmark, ServerProfile, Store};
use anyhow::{anyhow, ensure, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::File,
    io::{Read, Write},
    path::Path,
};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

const FORMAT: &str = "harbor-transfer-bookmarks";
const MAX_TEXT: usize = 5_000_000;
const MAX_BOOKMARKS: usize = 10_000;

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct BookmarkOptions {
    tags: String,
    key_passphrase_not_required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_directory: Option<String>,
    s3_preserve_empty_directories: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    transfer_max_concurrent: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transfer_bandwidth_limit_kbps: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transfer_retry_count: Option<u32>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct BookmarkFile {
    format: String,
    version: u8,
    #[serde(default)]
    exported_at: String,
    bookmarks: Vec<PortableBookmark>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct PortableBookmark {
    id: String,
    name: String,
    protocol: String,
    host: String,
    port: u16,
    username: String,
    initial_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    key_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    host_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    s3_region: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    s3_endpoint: Option<String>,
    #[serde(default)]
    s3_force_path_style: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    smb_share: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    smb_domain: Option<String>,
    #[serde(default)]
    smb_guest: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    google_drive_location_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    google_drive_location_id: Option<String>,
    #[serde(flatten)]
    options: BookmarkOptions,
}

fn nonempty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

fn short(text: &str, limit: usize) -> bool {
    text.encode_utf16().count() <= limit && !text.contains('\0')
}

impl PortableBookmark {
    fn into_bookmark(self) -> Result<Bookmark> {
        for field in [
            &self.id,
            &self.name,
            &self.host,
            &self.username,
            &self.initial_path,
            &self.options.tags,
        ] {
            ensure!(short(field, 4096));
        }
        for (value, limit) in [
            (&self.key_path, 4096),
            (&self.host_key, 4096),
            (&self.options.local_directory, 4096),
            (&self.s3_region, 4096),
            (&self.s3_endpoint, 4096),
            (&self.smb_share, 255),
            (&self.smb_domain, 255),
            (&self.google_drive_location_id, 512),
        ] {
            ensure!(value.as_deref().is_none_or(|text| short(text, limit)));
        }
        ensure!(self
            .options
            .transfer_max_concurrent
            .is_none_or(|value| (1..=16).contains(&value)));
        ensure!(self
            .options
            .transfer_bandwidth_limit_kbps
            .is_none_or(|value| value <= 10_485_760));
        ensure!(self
            .options
            .transfer_retry_count
            .is_none_or(|value| value <= 10));

        let id = self.id.trim();
        let host = self.host.trim();
        let username = self.username.trim();
        let name = self.name.trim();
        let protocol = self.protocol.as_str();
        ensure!(!id.is_empty() && !host.is_empty() && self.port > 0);
        ensure!(!id.chars().any(char::is_control) && !name.chars().any(char::is_control));
        ensure!(!host.chars().any(char::is_control) && !username.chars().any(char::is_control));
        ensure!(matches!(
            protocol,
            "sftp" | "cloudFtp" | "ftp" | "ftps" | "webdav" | "s3" | "smb" | "googleDrive"
        ));
        ensure!(
            !username.is_empty()
                || matches!(protocol, "s3" | "googleDrive")
                || protocol == "smb" && self.smb_guest
        );

        let mut path = self.initial_path.trim().to_owned();
        if protocol == "smb" {
            path = path.replace('\\', "/");
        }
        if !path.starts_with('/') {
            path.insert(0, '/');
        }
        let path = crate::remote::checked_path(&path).map_err(|error| anyhow!(error))?;
        let mut profile = ServerProfile {
            protocol: self.protocol.clone(),
            port: self.port,
            start_path: path.to_owned(),
            bookmark_options: Some(self.options),
            ..Default::default()
        };
        match protocol {
            "s3" => {
                profile.bucket = host.to_owned();
                profile.username = username.to_owned();
                profile.region = self.s3_region.unwrap_or_default().trim().to_owned();
                profile.endpoint = self
                    .s3_endpoint
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(crate::s3_client::validated_endpoint)
                    .transpose()?
                    .map(|value| value.to_string());
                profile.force_path_style = self.s3_force_path_style;
            }
            "googleDrive" => {
                profile.username = if username.contains('@') {
                    username.to_owned()
                } else {
                    String::new()
                };
                profile.start_path = crate::google_drive::portable_bookmark_path(
                    path,
                    self.google_drive_location_kind.as_deref(),
                    self.google_drive_location_id.as_deref(),
                )?;
            }
            _ => {
                profile.host = host.to_ascii_lowercase();
                profile.username = username.to_owned();
                if matches!(protocol, "sftp" | "cloudFtp") {
                    profile.key_path = self.key_path.and_then(nonempty);
                    profile.fingerprint = self
                        .host_key
                        .map(|value| value.trim().to_owned())
                        .and_then(nonempty);
                } else if protocol == "smb" {
                    profile.share = self.smb_share.unwrap_or_default().trim().to_owned();
                    ensure!(!profile.share.is_empty());
                    profile.domain = self.smb_domain.unwrap_or_default().trim().to_owned();
                    profile.guest = self.smb_guest;
                } else if matches!(protocol, "ftp" | "ftps") {
                    profile.guest = username.eq_ignore_ascii_case("anonymous");
                }
            }
        }
        Ok(Bookmark {
            id: id.to_owned(),
            name: if name.is_empty() {
                host.to_owned()
            } else {
                name.to_owned()
            },
            profile,
        })
    }

    fn from_bookmark(bookmark: Bookmark) -> Self {
        let Bookmark { id, name, profile } = bookmark;
        let mut host = profile.host;
        let mut port = profile.port;
        let mut username = profile.username;
        let mut initial_path = profile.start_path;
        let mut google_drive_location_kind = None;
        let mut google_drive_location_id = None;
        let s3 = profile.protocol == "s3";
        let smb = profile.protocol == "smb";
        if s3 {
            host = profile.bucket;
            if port == 0 {
                port = 443;
            }
        } else if profile.protocol == "googleDrive" {
            host = "drive.google.com".into();
            if port == 0 {
                port = 443;
            }
            if username.is_empty() {
                username = "Google Account".into();
            }
            (
                initial_path,
                google_drive_location_kind,
                google_drive_location_id,
            ) = crate::google_drive::split_bookmark_path(&initial_path);
        } else if matches!(profile.protocol.as_str(), "ftp" | "ftps")
            && username.is_empty()
            && profile.guest
        {
            username = "anonymous".into();
        }
        Self {
            id,
            name,
            protocol: profile.protocol,
            host,
            port,
            username,
            initial_path,
            key_path: profile.key_path.and_then(nonempty),
            host_key: profile.fingerprint.and_then(nonempty),
            s3_region: s3.then_some(profile.region).and_then(nonempty),
            s3_endpoint: profile.endpoint,
            s3_force_path_style: profile.force_path_style,
            smb_share: smb.then_some(profile.share).and_then(nonempty),
            smb_domain: smb.then_some(profile.domain).and_then(nonempty),
            smb_guest: smb && profile.guest,
            google_drive_location_kind,
            google_drive_location_id,
            options: profile.bookmark_options.unwrap_or_default(),
        }
    }
}

fn parse_bookmark_file(text: &str) -> Result<Vec<Bookmark>> {
    ensure!(short(text, MAX_TEXT));
    let file: BookmarkFile = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
    ensure!(file.format == FORMAT && file.version == 1 && file.bookmarks.len() <= MAX_BOOKMARKS);
    let mut seen = HashSet::new();
    let mut bookmarks = Vec::with_capacity(file.bookmarks.len());
    for portable in file.bookmarks.into_iter().rev() {
        let bookmark = portable.into_bookmark()?;
        if seen.insert(bookmark.id.clone()) {
            bookmarks.push(bookmark);
        }
    }
    bookmarks.reverse();
    Ok(bookmarks)
}

fn read_bookmarks(path: &Path) -> Result<Vec<Bookmark>, &'static str> {
    let cap = (MAX_TEXT as u64) * 3;
    let metadata = std::fs::metadata(path).map_err(|_| "remoteBookmarkReadFile")?;
    if !metadata.is_file() || metadata.len() > cap {
        return Err("remoteBookmarkInvalidFile");
    }
    let file = File::open(path).map_err(|_| "remoteBookmarkReadFile")?;
    let mut data = Vec::new();
    file.take(cap + 1)
        .read_to_end(&mut data)
        .map_err(|_| "remoteBookmarkReadFile")?;
    if data.len() as u64 > cap {
        return Err("remoteBookmarkInvalidFile");
    }
    let text = std::str::from_utf8(&data).map_err(|_| "remoteBookmarkInvalidFile")?;
    parse_bookmark_file(text).map_err(|_| "remoteBookmarkInvalidFile")
}

fn encode_bookmarks(bookmarks: Vec<Bookmark>, exported_at: String) -> Result<Vec<u8>> {
    ensure!(bookmarks.len() <= MAX_BOOKMARKS);
    let file = BookmarkFile {
        format: FORMAT.to_owned(),
        version: 1,
        exported_at,
        bookmarks: bookmarks
            .into_iter()
            .map(PortableBookmark::from_bookmark)
            .collect(),
    };
    let mut text = serde_json::to_string_pretty(&file)?;
    text.push('\n');
    ensure!(short(&text, MAX_TEXT));
    Ok(text.into_bytes())
}

fn write_bookmarks(path: &Path, data: &[u8]) -> Result<()> {
    let parent = path.parent().ok_or_else(|| anyhow!("invalidPath"))?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

#[tauri::command]
pub async fn remote_bookmark_import(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<Option<usize>, String> {
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .add_filter("JSON", &["json"])
        .pick_file()
        .await
    else {
        return Ok(None);
    };
    tauri::async_runtime::spawn_blocking(move || {
        let bookmarks = read_bookmarks(file.path())?;
        let count = bookmarks.len();
        if count > 0 {
            app.state::<Store>()
                .merge_bookmarks(bookmarks)
                .map_err(|_| "remoteQueueStorage")?;
            let _ = app.emit("remote-bookmarks-changed", ());
        }
        Ok(Some(count))
    })
    .await
    .map_err(|_| "remoteQueueStorage".to_owned())?
    .map_err(str::to_owned)
}

#[tauri::command]
pub async fn remote_bookmark_export(app: AppHandle, window: WebviewWindow) -> Result<bool, String> {
    let prepared = tauri::async_runtime::spawn_blocking(move || {
        let store = app.state::<Store>();
        let (bookmarks, date) = store.bookmark_export().map_err(|_| "remoteQueueStorage")?;
        if bookmarks.is_empty() {
            return Err("remoteBookmarkEmpty");
        }
        let name = format!(
            "Layer-Bookmarks-{}.json",
            date.split('T').next().unwrap_or(&date)
        );
        let data = encode_bookmarks(bookmarks, date).map_err(|_| "remoteBookmarkWriteFile")?;
        Ok((name, data))
    })
    .await
    .map_err(|_| "remoteQueueStorage".to_owned())?
    .map_err(str::to_owned)?;
    let (name, data) = prepared;
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .add_filter("JSON", &["json"])
        .set_file_name(name)
        .save_file()
        .await
    else {
        return Ok(false);
    };
    tauri::async_runtime::spawn_blocking(move || write_bookmarks(file.path(), &data))
        .await
        .map_err(|_| "remoteBookmarkWriteFile".to_owned())?
        .map(|_| true)
        .map_err(|_| "remoteBookmarkWriteFile".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn sample(id: &str, protocol: &str, host: &str) -> Value {
        json!({
            "id": id, "name": "作業用", "protocol": protocol, "host": host,
            "port": 22, "username": "example", "initialPath": "/日本語",
            "keyPath": null, "hostKey": null, "localDirectory": null, "tags": "work, 資料",
            "s3Region": null, "s3Endpoint": null, "smbShare": null, "smbDomain": null,
            "googleDriveLocationKind": null, "googleDriveLocationId": null,
            "transferMaxConcurrent": null, "transferBandwidthLimitKbps": null, "transferRetryCount": null,
            "password": "must-not-be-exported", "googleRefreshToken": "must-not-be-exported"
        })
    }

    fn catalog(bookmarks: &[Value]) -> String {
        json!({"format": FORMAT, "version": 1, "exportedAt": "2026-12-02T01:00:00Z", "bookmarks": bookmarks}).to_string()
    }

    #[test]
    fn bookmark_file_round_trips_protocols_and_ftp_client_options() -> Result<()> {
        let mut bookmarks: Vec<_> = [
            ("sftp", "dev.example"),
            ("cloudFtp", "cloud.example"),
            ("ftp", "ftp.example"),
            ("ftps", "ftps.example"),
            ("smb", "files.example"),
            ("webdav", "dav.example"),
            ("s3", "bucket-name"),
            ("googleDrive", "drive.google.com"),
        ]
        .into_iter()
        .map(|(protocol, host)| sample(protocol, protocol, host))
        .collect();
        bookmarks[0]["hostKey"] = json!("SHA256:example");
        bookmarks[0]["keyPath"] = json!("/home/example/.ssh/dev");
        bookmarks[0]["keyPassphraseNotRequired"] = json!(true);
        bookmarks[0]["transferMaxConcurrent"] = json!(4);
        bookmarks[0]["transferBandwidthLimitKbps"] = json!(8192);
        bookmarks[0]["transferRetryCount"] = json!(2);
        bookmarks[0]["localDirectory"] = json!("/home/example/資料");
        bookmarks[4]["smbShare"] = json!("team");
        bookmarks[4]["smbDomain"] = json!("WORKGROUP");
        bookmarks[4]["smbGuest"] = json!(true);
        bookmarks[4]["username"] = json!("");
        bookmarks[4]["initialPath"] = json!("\\日本語");
        bookmarks[6]["s3Region"] = json!("ap-northeast-1");
        bookmarks[6]["s3Endpoint"] = json!("https://objects.example/");
        bookmarks[6]["s3ForcePathStyle"] = json!(true);
        bookmarks[6]["s3PreserveEmptyDirectories"] = json!(true);
        bookmarks[7]["username"] = json!("test@example.com");
        bookmarks[7]["googleDriveLocationKind"] = json!("sharedDrive");
        bookmarks[7]["googleDriveLocationId"] = json!("Team_123");
        let parsed = parse_bookmark_file(&catalog(&bookmarks))?;
        assert_eq!(parsed[4].profile.start_path, "/日本語");
        assert!(parsed[4].profile.guest);
        assert_eq!(parsed[6].profile.bucket, "bucket-name");
        assert_eq!(parsed[7].profile.username, "test@example.com");
        assert!(parsed[7].profile.start_path.starts_with("/shared-drives/"));

        let data = encode_bookmarks(parsed, "2026-12-02T01:00:00.000Z".into())?;
        let text = std::str::from_utf8(&data)?;
        assert!(!text.contains("must-not-be-exported"));
        assert!(!text.contains(": null"));
        let wire: Value = serde_json::from_slice(&data)?;
        let saved = wire["bookmarks"].as_array().unwrap();
        for (original, exported) in bookmarks.iter().zip(saved) {
            for (key, value) in original.as_object().unwrap() {
                if !value.is_null()
                    && !matches!(
                        key.as_str(),
                        "password" | "googleRefreshToken" | "initialPath"
                    )
                {
                    assert_eq!(&exported[key], value, "{key}");
                }
            }
            assert_eq!(exported["initialPath"], "/日本語");
        }
        assert_eq!(parse_bookmark_file(text)?.len(), 8);
        Ok(())
    }

    #[test]
    fn bookmark_import_is_validated_before_merging_and_preserves_conflicting_targets() -> Result<()>
    {
        let temp = tempfile::tempdir()?;
        let store = Store::open(&temp.path().join("store"))?;
        let original = sample("shared-id", "sftp", "first.example");
        let other = sample("shared-id", "sftp", "second.example");
        let file = temp.path().join("harbor.json");
        std::fs::write(&file, catalog(&[original.clone()]))?;
        store.merge_bookmarks(read_bookmarks(&file).unwrap())?;

        let mut invalid = other.clone();
        invalid["port"] = json!(0);
        std::fs::write(&file, catalog(&[other.clone(), invalid]))?;
        assert!(matches!(
            read_bookmarks(&file),
            Err("remoteBookmarkInvalidFile")
        ));
        assert_eq!(store.bookmarks()?.len(), 1);

        for _ in 0..2 {
            store.merge_bookmarks(parse_bookmark_file(&catalog(&[other.clone()]))?)?;
        }
        assert_eq!(store.bookmark("shared-id")?.profile.host, "first.example");
        let (bookmarks, date) = store.bookmark_export()?;
        assert_eq!(bookmarks.len(), 2);
        assert_eq!(bookmarks[0].profile.host, "second.example");
        write_bookmarks(&file, &encode_bookmarks(bookmarks, date)?)?;
        assert_eq!(read_bookmarks(&file).unwrap().len(), 2);
        Ok(())
    }
}
