use anyhow::Result;
use russh::*;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, SeekFrom};

use crate::ssh::Client;

fn decode_private_key(
    key_content: &str,
    passphrase: Option<&str>,
    key_path: &str,
) -> Result<russh_keys::key::KeyPair> {
    if key_content.trim_start().starts_with("PuTTY-User-Key-File-") {
        let encrypted = !key_content
            .lines()
            .any(|line| line.trim() == "Encryption: none");
        if encrypted && passphrase.is_none() {
            return Err(anyhow::anyhow!(
                "This PuTTY PPK key is encrypted. Enter its passphrase and try again."
            ));
        }
        let ppk_key = ssh_key_ppk::PrivateKey::from_ppk(key_content, passphrase.map(ToOwned::to_owned))
            .map_err(|error| {
                if encrypted {
                    anyhow::anyhow!(
                        "Failed to decrypt PuTTY PPK key from {}. Check the key passphrase. Details: {}",
                        key_path,
                        error
                    )
                } else {
                    anyhow::anyhow!("Failed to load PuTTY PPK key from {}: {}", key_path, error)
                }
            })?;
        let openssh = ppk_key
            .to_openssh(ssh_key_ppk::LineEnding::LF)
            .map_err(|error| anyhow::anyhow!("Failed to convert PuTTY PPK key: {}", error))?;
        return russh_keys::decode_secret_key(openssh.as_str(), None).map_err(|error| {
            anyhow::anyhow!("Failed to prepare PuTTY PPK key for SFTP: {}", error)
        });
    }

    let decoded = russh_keys::decode_secret_key(key_content, passphrase);
    let decoded = match decoded {
        Ok(key) => return Ok(key),
        Err(error) if passphrase.is_some() && key_is_already_decrypted(&error.to_string()) => {
            // A stale Keychain passphrase may still exist after the bookmark
            // is changed to an unencrypted key. Such a key is valid and must
            // be decoded without trying to decrypt it.
            russh_keys::decode_secret_key(key_content, None)
        }
        Err(error) => Err(error),
    };
    decoded.map_err(|error| {
        let detail = error.to_string();
        let lower = detail.to_lowercase();
        if lower.contains("encrypted") || lower.contains("passphrase") || lower.contains("password") {
            anyhow::anyhow!("Failed to decrypt SSH key. Please provide the correct passphrase.")
        } else {
            anyhow::anyhow!(
                "Failed to load SSH key from {}: {}. The file must contain a supported OpenSSH, PEM, or PuTTY PPK private key.",
                key_path,
                detail
            )
        }
    })
}

fn key_is_already_decrypted(error: &str) -> bool {
    error
        .to_ascii_lowercase()
        .contains("private key is already decrypted")
}

/// Configuration for a standalone SFTP connection (SSH transport, no PTY).
#[derive(Debug, Clone, Deserialize)]
pub struct SftpConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_method: SftpAuthMethod,
    pub expected_host_key: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type")]
pub enum SftpAuthMethod {
    Password {
        password: String,
    },
    PublicKey {
        key_path: String,
        passphrase: Option<String>,
    },
}

/// A single file/directory entry returned from directory listings.
/// Used by both local and remote (SFTP/FTP) file operations.
#[derive(Debug, Clone, Serialize)]
pub struct FileEntry {
    pub name: String,
    /// Protocol-specific stable path component. Google Drive uses this to
    /// distinguish duplicate names by file ID while preserving the visible name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path_component: Option<String>,
    /// Suggested local name when a remote-native document must be exported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_name: Option<String>,
    pub size: u64,
    pub modified: Option<String>,
    pub permissions: Option<String>,
    pub file_type: FileEntryType,
    /// Owning user (symbolic name where the backend can resolve it, numeric
    /// uid otherwise). `None` when the listing doesn't carry the column.
    pub owner: Option<String>,
    /// Owning group (symbolic name or numeric gid). `None` when absent.
    pub group: Option<String>,
}

/// Backward-compatible alias for code that still references RemoteFileEntry.
pub type RemoteFileEntry = FileEntry;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub enum FileEntryType {
    File,
    Directory,
    Symlink,
}

pub(crate) async fn list_sftp_dir(sftp: &SftpSession, path: &str) -> Result<Vec<RemoteFileEntry>> {
    let entries = sftp
        .read_dir(path)
        .await
        .map_err(|e| anyhow::anyhow!("Failed to list directory '{}': {}", path, e))?;

    let mut result = Vec::new();
    for entry in entries {
        let name = entry.file_name();
        if name == "." || name == ".." {
            continue;
        }

        let attrs = entry.metadata();
        let file_type = if attrs.is_dir() {
            FileEntryType::Directory
        } else if attrs.is_symlink() {
            FileEntryType::Symlink
        } else {
            FileEntryType::File
        };

        result.push(RemoteFileEntry {
            name,
            path_component: None,
            download_name: None,
            size: attrs.size.unwrap_or(0),
            modified: attrs.mtime.map(|t| chrono_from_unix_timestamp(t as u64)),
            permissions: attrs.permissions.map(format_permissions),
            file_type,
            // SFTP exposes numeric ids only — map them to strings so the UI can
            // render something real instead of a placeholder.
            owner: attrs.uid.map(|uid| uid.to_string()),
            group: attrs.gid.map(|gid| gid.to_string()),
        });
    }

    result.sort_by(|a, b| {
        let a_is_dir = matches!(a.file_type, FileEntryType::Directory);
        let b_is_dir = matches!(b.file_type, FileEntryType::Directory);
        b_is_dir
            .cmp(&a_is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    Ok(result)
}

/// Standalone SFTP client — opens an SSH connection and SFTP subsystem
/// channel without allocating a PTY.
pub struct StandaloneSftpClient {
    session: Option<Arc<client::Handle<Client>>>,
    sftp: Option<SftpSession>,
    config: Option<SftpConfig>,
}

impl StandaloneSftpClient {
    #[cfg(test)]
    pub fn new() -> Self {
        Self {
            session: None,
            sftp: None,
            config: None,
        }
    }

    /// Establish an SSH connection, authenticate, and open the SFTP subsystem.
    pub async fn connect(config: &SftpConfig) -> Result<Self> {
        let ssh_config = client::Config {
            preferred: russh::Preferred {
                key: std::borrow::Cow::Borrowed(crate::ssh::PREFERRED_HOST_KEY_ALGOS),
                ..russh::Preferred::DEFAULT
            },
            ..client::Config::default()
        };
        let connection_timeout = Duration::from_secs(10);

        let mut ssh_session = tokio::time::timeout(
            connection_timeout,
            client::connect(
                Arc::new(ssh_config),
                (&config.host[..], config.port),
                Client::require(config.expected_host_key.clone()),
            ),
        )
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "SFTP connection timed out after 10 seconds. Please check the host and network."
            )
        })?
        .map_err(|e| {
            anyhow::anyhow!(
                "Failed to connect to {}:{}: {}",
                config.host,
                config.port,
                e
            )
        })?;

        // Authenticate
        let authenticated = match &config.auth_method {
            SftpAuthMethod::Password { password } => ssh_session
                .authenticate_password(&config.username, password)
                .await
                .map_err(|e| anyhow::anyhow!("SFTP password authentication failed: {}", e))?,
            SftpAuthMethod::PublicKey {
                key_path,
                passphrase,
            } => {
                let expanded_path = if key_path.starts_with("~/") {
                    if let Ok(home) = std::env::var("HOME") {
                        key_path.replacen("~", &home, 1)
                    } else {
                        key_path.clone()
                    }
                } else {
                    key_path.clone()
                };

                if !std::path::Path::new(&expanded_path).exists() {
                    return Err(anyhow::anyhow!(
                        "SSH key file not found: {}. Please check the file path.",
                        key_path
                    ));
                }

                // `decode_secret_key` accepts key material, not a filesystem
                // path. Read it here so public-key authentication works for
                // the copied standalone client as well.
                let key_content = std::fs::read_to_string(&expanded_path)
                    .map_err(|e| {
                        anyhow::anyhow!("Failed to read SSH key from {}: {}", key_path, e)
                    })?
                    .replace("\r\n", "\n");
                let key = decode_private_key(&key_content, passphrase.as_deref(), key_path)?;

                ssh_session
                    .authenticate_publickey(&config.username, Arc::new(key))
                    .await
                    .map_err(|e| {
                        anyhow::anyhow!(
                            "SFTP public key authentication failed: {}. The key may not be authorized on the server.",
                            e
                        )
                    })?
            }
        };

        if !authenticated {
            return Err(anyhow::anyhow!(
                "SFTP authentication failed. Please check your credentials."
            ));
        }

        let session = Arc::new(ssh_session);

        // Open an SFTP subsystem channel (no PTY)
        let channel = session.channel_open_session().await?;
        channel.request_subsystem(true, "sftp").await?;
        let sftp = SftpSession::new(channel.into_stream()).await?;

        Ok(Self {
            session: Some(session),
            sftp: Some(sftp),
            config: Some(config.clone()),
        })
    }

    #[cfg(test)]
    pub fn is_connected(&self) -> bool {
        self.session.is_some() && self.sftp.is_some()
    }

    pub async fn disconnect(&mut self) -> Result<()> {
        // Drop SFTP session first
        self.sftp.take();
        // Disconnect SSH session
        if let Some(session) = self.session.take() {
            match Arc::try_unwrap(session) {
                Ok(session) => {
                    let _ = session
                        .disconnect(Disconnect::ByApplication, "", "English")
                        .await;
                }
                Err(arc_session) => {
                    drop(arc_session);
                }
            }
        }
        Ok(())
    }

    pub async fn reconnect(&mut self) -> Result<()> {
        let config = self
            .config
            .clone()
            .ok_or_else(|| anyhow::anyhow!("SFTP reconnect settings are unavailable."))?;
        let _ = self.disconnect().await;
        *self = Self::connect(&config).await?;
        Ok(())
    }

    pub async fn duplicate(&self) -> Result<Self> {
        let config = self
            .config
            .clone()
            .ok_or_else(|| anyhow::anyhow!("SFTP transfer settings are unavailable."))?;
        Self::connect(&config).await
    }

    // ===== File Operations =====

    pub(crate) fn sftp_session(&self) -> Result<&SftpSession> {
        self.sftp
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("SFTP session not connected"))
    }

    /// List directory contents at `path`.
    pub async fn list_dir(&self, path: &str) -> Result<Vec<RemoteFileEntry>> {
        list_sftp_dir(self.sftp_session()?, path).await
    }

    /// Download a remote file to a local path. Returns bytes downloaded.
    pub async fn download_file(&self, remote_path: &str, local_path: &str) -> Result<u64> {
        self.download_file_with_progress(remote_path, local_path, |_, _| async { Ok(()) })
            .await
    }

    pub async fn download_file_with_progress<F, Fut>(
        &self,
        remote_path: &str,
        local_path: &str,
        on_progress: F,
    ) -> Result<u64>
    where
        F: FnMut(u64, u64) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        self.download_file_resumable_with_progress(remote_path, local_path, 0, on_progress)
            .await
    }

    pub async fn download_file_resumable_with_progress<F, Fut>(
        &self,
        remote_path: &str,
        local_path: &str,
        requested_offset: u64,
        mut on_progress: F,
    ) -> Result<u64>
    where
        F: FnMut(u64, u64) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        let sftp = self
            .sftp
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("SFTP session not connected"))?;
        let total_size = sftp
            .metadata(remote_path)
            .await
            .ok()
            .and_then(|metadata| metadata.size)
            .unwrap_or(0);

        let local_size = tokio::fs::metadata(local_path)
            .await
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        let offset = requested_offset.min(local_size).min(total_size);

        let mut remote_file = sftp
            .open(remote_path)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to open remote file '{}': {}", remote_path, e))?;

        remote_file.seek(SeekFrom::Start(offset)).await?;
        let mut local_file = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(offset == 0)
            .open(local_path)
            .await?;
        local_file.set_len(offset).await?;
        local_file.seek(SeekFrom::Start(offset)).await?;
        let mut temp_buf = vec![0u8; 32768];
        let mut total_bytes = offset;
        on_progress(total_bytes, total_size).await?;

        loop {
            let n = remote_file.read(&mut temp_buf).await?;
            if n == 0 {
                break;
            }
            local_file.write_all(&temp_buf[..n]).await?;
            total_bytes += n as u64;
            on_progress(total_bytes, total_size).await?;
        }
        local_file.flush().await?;
        Ok(total_bytes)
    }

    /// Upload a local file to a remote path. Returns bytes uploaded.
    pub async fn upload_file(&self, local_path: &str, remote_path: &str) -> Result<u64> {
        self.upload_file_with_progress(local_path, remote_path, |_, _| async { Ok(()) })
            .await
    }

    pub async fn upload_file_with_progress<F, Fut>(
        &self,
        local_path: &str,
        remote_path: &str,
        on_progress: F,
    ) -> Result<u64>
    where
        F: FnMut(u64, u64) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        self.upload_file_resumable_with_progress(local_path, remote_path, 0, on_progress)
            .await
    }

    pub async fn upload_file_resumable_with_progress<F, Fut>(
        &self,
        local_path: &str,
        remote_path: &str,
        requested_offset: u64,
        mut on_progress: F,
    ) -> Result<u64>
    where
        F: FnMut(u64, u64) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        let sftp = self
            .sftp
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("SFTP session not connected"))?;

        let mut local_file = tokio::fs::File::open(local_path)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to read local file '{}': {}", local_path, e))?;
        let total_bytes = local_file.metadata().await?.len();

        let remote_size = sftp
            .metadata(remote_path)
            .await
            .ok()
            .and_then(|metadata| metadata.size)
            .unwrap_or(0);
        let offset = if requested_offset > 0
            && remote_size >= requested_offset
            && remote_size <= total_bytes
        {
            remote_size
        } else {
            0
        };
        let mut remote_file = if offset == 0 {
            sftp.create(remote_path).await
        } else {
            sftp.open_with_flags(remote_path, OpenFlags::WRITE).await
        }
        .map_err(|e| anyhow::anyhow!("Failed to open remote file '{}': {}", remote_path, e))?;
        local_file.seek(SeekFrom::Start(offset)).await?;
        remote_file.seek(SeekFrom::Start(offset)).await?;

        let mut buffer = vec![0u8; 32768];
        let mut transferred = offset;
        on_progress(transferred, total_bytes).await?;
        loop {
            let count = local_file.read(&mut buffer).await?;
            if count == 0 {
                break;
            }
            remote_file.write_all(&buffer[..count]).await?;
            transferred += count as u64;
            on_progress(transferred, total_bytes).await?;
        }
        remote_file.shutdown().await?;

        Ok(transferred)
    }

    /// Create a directory on the remote server.
    pub async fn create_dir(&self, path: &str) -> Result<()> {
        let sftp = self
            .sftp
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("SFTP session not connected"))?;

        sftp.create_dir(path)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to create directory '{}': {}", path, e))?;
        Ok(())
    }

    /// Rename a file or directory.
    pub async fn rename(&self, old_path: &str, new_path: &str) -> Result<()> {
        let sftp = self
            .sftp
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("SFTP session not connected"))?;

        sftp.rename(old_path, new_path).await.map_err(|e| {
            anyhow::anyhow!("Failed to rename '{}' to '{}': {}", old_path, new_path, e)
        })?;
        Ok(())
    }

    /// Change POSIX mode bits and/or the modification time without replacing
    /// the file contents. Fields left as `None` are not sent to the server.
    pub async fn set_metadata(
        &self,
        path: &str,
        permissions: Option<u32>,
        modified: Option<u32>,
        owner_id: Option<u32>,
        group_id: Option<u32>,
    ) -> Result<()> {
        let sftp = self
            .sftp
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("SFTP session not connected"))?;
        let attributes = FileAttributes {
            uid: owner_id,
            gid: group_id,
            permissions,
            mtime: modified,
            ..FileAttributes::default()
        };
        sftp.set_metadata(path, attributes).await.map_err(|error| {
            anyhow::anyhow!(
                "Failed to update file information for '{}': {}",
                path,
                error
            )
        })
    }

    /// Delete a file on the remote server.
    pub async fn delete_file(&self, path: &str) -> Result<()> {
        let sftp = self
            .sftp
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("SFTP session not connected"))?;

        sftp.remove_file(path)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to delete file '{}': {}", path, e))?;
        Ok(())
    }

    /// Delete a directory on the remote server.
    pub async fn delete_dir(&self, path: &str) -> Result<()> {
        let sftp = self
            .sftp
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("SFTP session not connected"))?;

        sftp.remove_dir(path)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to delete directory '{}': {}", path, e))?;
        Ok(())
    }
}

/// Convert a Unix timestamp (seconds since epoch) to ISO 8601 string.
fn chrono_from_unix_timestamp(secs: u64) -> String {
    use std::time::UNIX_EPOCH;
    let time = UNIX_EPOCH + Duration::from_secs(secs);
    // Format as ISO 8601
    let datetime: std::time::SystemTime = time;
    let since_epoch = datetime.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = since_epoch.as_secs();
    // Simple manual formatting: YYYY-MM-DD HH:MM:SS
    let days = secs / 86400;
    let remaining = secs % 86400;
    let hours = remaining / 3600;
    let minutes = (remaining % 3600) / 60;
    let seconds = remaining % 60;

    // Calculate year/month/day from days since epoch (1970-01-01)
    let (year, month, day) = days_to_ymd(days as i64);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        year, month, day, hours, minutes, seconds
    )
}

fn days_to_ymd(mut days: i64) -> (i64, u32, u32) {
    // Algorithm to convert days since 1970-01-01 to y/m/d
    days += 719468; // shift to 0000-03-01
    let era = if days >= 0 { days } else { days - 146096 } / 146097;
    let doe = (days - era * 146097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

/// Format Unix file permissions (mode bits) as a string like `rwxr-xr-x`.
fn format_permissions(mode: u32) -> String {
    let mut s = String::with_capacity(9);
    let flags = [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ];
    for (bit, ch) in flags.iter() {
        if mode & bit != 0 {
            s.push(*ch);
        } else {
            s.push('-');
        }
    }
    s
}

// =============================================================================
// Unit tests — Task 4.3
// =============================================================================
#[cfg(test)]
mod tests {
    use super::*;

    // ---- Helper function tests ----

    #[test]
    fn recognizes_an_already_decrypted_key_error() {
        assert!(key_is_already_decrypted(
            "SshKey: private key is already decrypted"
        ));
        assert!(!key_is_already_decrypted("incorrect passphrase"));
    }

    #[test]
    fn unencrypted_key_ignores_a_stale_keychain_passphrase() {
        let Ok(path) = std::env::var("SSH_TEST_UNENCRYPTED_KEY") else {
            return;
        };
        let content = std::fs::read_to_string(path).expect("read unencrypted test key");
        decode_private_key(&content, Some("stale-keychain-passphrase"), "test-key")
            .expect("decode unencrypted key without applying stale passphrase");
    }

    #[test]
    fn test_format_permissions_full() {
        assert_eq!(format_permissions(0o777), "rwxrwxrwx");
    }

    #[test]
    fn test_format_permissions_none() {
        assert_eq!(format_permissions(0o000), "---------");
    }

    #[test]
    fn test_format_permissions_typical_file() {
        assert_eq!(format_permissions(0o644), "rw-r--r--");
    }

    #[test]
    fn test_format_permissions_typical_dir() {
        assert_eq!(format_permissions(0o755), "rwxr-xr-x");
    }

    #[test]
    fn test_format_permissions_write_only() {
        assert_eq!(format_permissions(0o200), "-w-------");
    }

    #[test]
    fn test_chrono_from_unix_timestamp_epoch() {
        let result = chrono_from_unix_timestamp(0);
        assert_eq!(result, "1970-01-01 00:00:00");
    }

    #[test]
    fn test_chrono_from_unix_timestamp_known_date() {
        // 2024-01-01 00:00:00 UTC = 1704067200
        let result = chrono_from_unix_timestamp(1704067200);
        assert_eq!(result, "2024-01-01 00:00:00");
    }

    #[test]
    fn test_chrono_from_unix_timestamp_with_time() {
        // 2000-06-15 11:30:45 UTC = 961068645
        let result = chrono_from_unix_timestamp(961068645);
        assert_eq!(result, "2000-06-15 11:30:45");
    }

    #[test]
    fn test_days_to_ymd_epoch() {
        let (y, m, d) = days_to_ymd(0);
        assert_eq!((y, m, d), (1970, 1, 1));
    }

    #[test]
    fn test_days_to_ymd_known_date() {
        // 2024-01-01 = day 19723 from epoch
        let (y, m, d) = days_to_ymd(19723);
        assert_eq!((y, m, d), (2024, 1, 1));
    }

    // ---- StandaloneSftpClient unit tests ----

    #[test]
    fn test_new_client_is_disconnected() {
        let client = StandaloneSftpClient::new();
        assert!(!client.is_connected());
    }

    #[test]
    fn test_file_entry_type_serialization() {
        // Verify that FileEntryType variants serialize correctly
        let entry = RemoteFileEntry {
            name: "test.txt".to_string(),
            path_component: None,
            download_name: None,
            size: 1024,
            modified: Some("2024-01-01 00:00:00".to_string()),
            permissions: Some("rw-r--r--".to_string()),
            file_type: FileEntryType::File,
            owner: None,
            group: None,
        };
        let json = serde_json::to_string(&entry).unwrap();
        assert!(json.contains("\"name\":\"test.txt\""));
        assert!(json.contains("\"size\":1024"));
        assert!(json.contains("File"));
    }

    #[test]
    fn test_directory_entry_serialization() {
        let entry = RemoteFileEntry {
            name: "mydir".to_string(),
            path_component: None,
            download_name: None,
            size: 4096,
            modified: None,
            permissions: Some("rwxr-xr-x".to_string()),
            file_type: FileEntryType::Directory,
            owner: None,
            group: None,
        };
        let json = serde_json::to_string(&entry).unwrap();
        assert!(json.contains("Directory"));
        assert!(json.contains("\"modified\":null"));
    }

    #[test]
    fn test_symlink_entry_serialization() {
        let entry = RemoteFileEntry {
            name: "link".to_string(),
            path_component: None,
            download_name: None,
            size: 0,
            modified: None,
            permissions: None,
            file_type: FileEntryType::Symlink,
            owner: None,
            group: None,
        };
        let json = serde_json::to_string(&entry).unwrap();
        assert!(json.contains("Symlink"));
    }

    #[test]
    fn test_sftp_config_deserialization() {
        let json = r#"{"host":"10.0.0.1","port":22,"username":"admin","auth_method":{"type":"Password","password":"secret"}}"#;
        let config: SftpConfig = serde_json::from_str(json).unwrap();
        assert_eq!(config.host, "10.0.0.1");
        assert_eq!(config.port, 22);
        assert_eq!(config.username, "admin");
        match config.auth_method {
            SftpAuthMethod::Password { password } => assert_eq!(password, "secret"),
            _ => panic!("Expected Password auth method"),
        }
    }

    #[test]
    fn test_sftp_config_publickey_accepts_custom_port_key_extension_and_passphrase() {
        let json = r#"{"host":"server","port":10022,"username":"deploy","auth_method":{"type":"PublicKey","key_path":"/home/user/.ssh/production.key","passphrase":"key-secret"}}"#;
        let config: SftpConfig = serde_json::from_str(json).unwrap();
        assert_eq!(config.port, 10022);
        match config.auth_method {
            SftpAuthMethod::PublicKey {
                key_path,
                passphrase,
            } => {
                assert_eq!(key_path, "/home/user/.ssh/production.key");
                assert_eq!(passphrase.as_deref(), Some("key-secret"));
            }
            _ => panic!("Expected PublicKey auth method"),
        }
    }

    #[tokio::test]
    async fn test_disconnect_on_new_client_is_ok() {
        let mut client = StandaloneSftpClient::new();
        // Disconnecting a never-connected client should succeed
        let result = client.disconnect().await;
        assert!(result.is_ok());
        assert!(!client.is_connected());
    }

    /// Live SFTP coverage is opt-in so normal unit tests never require a
    /// network. `tests/integration/run.sh` provides the matching server.
    #[tokio::test]
    async fn test_sftp_live_crud_unicode_empty_directory_and_large_file() {
        let Ok(host) = std::env::var("SFTP_TEST_HOST") else {
            eprintln!("SKIP: SFTP_TEST_HOST not set");
            return;
        };
        let port = std::env::var("SFTP_TEST_PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(22);
        let username = std::env::var("SFTP_TEST_USER").unwrap_or_else(|_| "harbor".into());
        let password = std::env::var("SFTP_TEST_PASS").unwrap_or_else(|_| "harbor".into());
        let expected_host_key = crate::ssh::probe_host_key(&host, port)
            .await
            .expect("probe SFTP host key");
        let config = SftpConfig {
            host,
            port,
            username,
            auth_method: SftpAuthMethod::Password { password },
            expected_host_key: Some(expected_host_key),
        };
        let mut client = StandaloneSftpClient::connect(&config)
            .await
            .expect("connect SFTP test server");
        let directory = "/upload/harbor_空フォルダ";
        let remote = format!("{directory}/港便り.bin");
        let renamed = format!("{directory}/港便り_確認済み.bin");
        let _ = client.delete_file(&renamed).await;
        let _ = client.delete_file(&remote).await;
        let _ = client.delete_dir(directory).await;

        client
            .create_dir(directory)
            .await
            .expect("create empty Unicode directory");
        assert!(client
            .list_dir(directory)
            .await
            .expect("list empty directory")
            .is_empty());

        let upload = std::env::temp_dir().join("harbor_sftp_large_upload.bin");
        let partial_upload = std::env::temp_dir().join("harbor_sftp_partial_upload.bin");
        let download = std::env::temp_dir().join("harbor_sftp_large_download.bin");
        let content = vec![0x5a; 16 * 1024 * 1024 + 17];
        let resume_offset = 512 * 1024;
        tokio::fs::write(&upload, &content)
            .await
            .expect("write upload fixture");
        tokio::fs::write(&partial_upload, &content[..resume_offset])
            .await
            .expect("write partial upload fixture");
        client
            .upload_file(partial_upload.to_str().unwrap(), &remote)
            .await
            .expect("upload partial file");
        client
            .upload_file_resumable_with_progress(
                upload.to_str().unwrap(),
                &remote,
                resume_offset as u64,
                |_, _| async { Ok(()) },
            )
            .await
            .expect("resume SFTP upload");
        client
            .set_metadata(&remote, Some(0o640), Some(1_787_706_123), None, None)
            .await
            .expect("set SFTP metadata");
        let metadata_entry = client
            .list_dir(directory)
            .await
            .expect("list metadata")
            .into_iter()
            .find(|entry| entry.name == "港便り.bin")
            .expect("metadata entry");
        assert_eq!(metadata_entry.permissions.as_deref(), Some("rw-r-----"));
        assert_eq!(
            metadata_entry.modified.as_deref(),
            Some("2026-08-26 01:02:03")
        );
        client
            .rename(&remote, &renamed)
            .await
            .expect("rename Unicode path");
        let interrupted = client
            .download_file_resumable_with_progress(
                &renamed,
                download.to_str().unwrap(),
                0,
                |done, _| async move {
                    if done >= resume_offset as u64 {
                        Err(anyhow::anyhow!("simulated connection interruption"))
                    } else {
                        Ok(())
                    }
                },
            )
            .await;
        assert!(
            interrupted.is_err(),
            "the injected interruption must stop the first download"
        );
        let saved_offset = tokio::fs::metadata(&download)
            .await
            .expect("partial download metadata")
            .len();
        assert!(saved_offset >= resume_offset as u64 && saved_offset < content.len() as u64);
        client
            .disconnect()
            .await
            .expect("disconnect interrupted session");
        client
            .reconnect()
            .await
            .expect("reconnect interrupted session");
        client
            .download_file_resumable_with_progress(
                &renamed,
                download.to_str().unwrap(),
                saved_offset,
                |_, _| async { Ok(()) },
            )
            .await
            .expect("resume SFTP download");
        assert_eq!(
            tokio::fs::read(&download).await.expect("read download"),
            content
        );

        client
            .delete_file(&renamed)
            .await
            .expect("delete test file");
        client
            .delete_dir(directory)
            .await
            .expect("delete test directory");
        let _ = tokio::fs::remove_file(upload).await;
        let _ = tokio::fs::remove_file(partial_upload).await;
        let _ = tokio::fs::remove_file(download).await;
        client.disconnect().await.expect("disconnect");
        client
            .reconnect()
            .await
            .expect("reconnect after disconnect");
        client
            .list_dir("/upload")
            .await
            .expect("list after reconnect");
        let mut parallel = client
            .duplicate()
            .await
            .expect("open parallel SFTP transfer session");
        parallel
            .list_dir("/upload")
            .await
            .expect("list through parallel SFTP session");
        parallel
            .disconnect()
            .await
            .expect("disconnect parallel SFTP session");
        client
            .disconnect()
            .await
            .expect("disconnect recovered session");
    }
}
