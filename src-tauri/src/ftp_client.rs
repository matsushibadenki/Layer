use anyhow::Result;
use rustls_platform_verifier::ConfigVerifierExt;
use serde::Deserialize;
use std::future::Future;
use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;
use suppaftp::tokio::{AsyncFtpStream, AsyncRustlsConnector, AsyncRustlsFtpStream};
use suppaftp::types::Mode;
use suppaftp::Status;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, SeekFrom};

use crate::sftp_client::{FileEntry, FileEntryType};

/// Configuration for an FTP/FTPS connection.
#[derive(Debug, Clone, Deserialize)]
pub struct FtpConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub ftps_enabled: bool,
    pub anonymous: bool,
}

/// Wrapper enum to handle both plain and TLS FTP streams.
enum FtpStreamKind {
    Plain(AsyncFtpStream),
    Secure(AsyncRustlsFtpStream),
}

/// Dispatch a method call to whichever stream variant is active.
macro_rules! ftp_stream {
    ($self:expr, $s:ident => $body:expr) => {{
        let kind = $self
            .stream
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("FTP session not connected"))?;
        match kind {
            FtpStreamKind::Plain($s) => $body,
            FtpStreamKind::Secure($s) => $body,
        }
    }};
}

async fn copy_upload<W, F, Fut>(
    reader: &mut tokio::fs::File,
    writer: &mut W,
    buffer: &mut [u8],
    total: u64,
    on_progress: &mut F,
) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
    F: FnMut(u64, u64) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    let mut transferred = 0;
    loop {
        let count = reader.read(buffer).await?;
        if count == 0 {
            break;
        }
        writer.write_all(&buffer[..count]).await?;
        transferred += count as u64;
        on_progress(transferred, total).await?;
    }
    anyhow::ensure!(transferred == total, "remoteUploadChanged");
    Ok(())
}

/// FTP/FTPS client using `suppaftp` with async support.
pub struct FtpClient {
    stream: Option<FtpStreamKind>,
    config: Option<FtpConfig>,
}

impl FtpClient {
    #[cfg(test)]
    pub fn new() -> Self {
        Self {
            stream: None,
            config: None,
        }
    }

    /// Connect to an FTP server, authenticate, and switch to binary transfer mode.
    pub async fn connect(config: &FtpConfig) -> Result<Self> {
        let addr = format!("{}:{}", config.host, config.port);

        tracing::info!(
            "FTP connecting to {} (ftps={}, anonymous={})",
            addr,
            config.ftps_enabled,
            config.anonymous
        );

        // Bound connection setup so an unreachable endpoint cannot stall a UI command.
        let timeout_duration = Duration::from_secs(15);

        let mut stream_kind = if config.ftps_enabled {
            // The S3 client also links AWS-LC, so rustls sees two compiled
            // crypto providers and cannot select one implicitly. Prefer ring
            // for FTPS while leaving any provider installed earlier intact.
            let _ =
                suppaftp::tokio_rustls::rustls::crypto::ring::default_provider().install_default();
            let ftp_stream =
                tokio::time::timeout(timeout_duration, AsyncRustlsFtpStream::connect(&addr))
                    .await
                    .map_err(|_| {
                        anyhow::anyhow!(
                            "FTPS connection timed out after 15s. Check host {} and port {}.",
                            config.host,
                            config.port
                        )
                    })?
                    .map_err(|e| anyhow::anyhow!("FTPS TCP connect to {} failed: {}", addr, e))?;

            tracing::info!("FTPS TCP connected, starting TLS handshake...");

            // Keep certificate validation enabled by default. A future UI may
            // offer a per-bookmark exception after an explicit confirmation,
            // but a copied development setting must never silently trust an
            // invalid FTPS certificate.
            let tls_config = suppaftp::tokio_rustls::rustls::ClientConfig::with_platform_verifier()
                .map_err(|error| {
                    anyhow::anyhow!("Could not initialize platform TLS verifier: {}", error)
                })?;
            #[cfg(test)]
            let tls_config = match std::env::var("FTP_TEST_CA_CERT") {
                Ok(path) => {
                    let pem = std::fs::read(&path).map_err(|error| {
                        anyhow::anyhow!("Could not read FTP_TEST_CA_CERT '{}': {}", path, error)
                    })?;
                    let mut pem_reader = std::io::Cursor::new(pem);
                    let certificates = rustls_pemfile::certs(&mut pem_reader)
                        .collect::<std::result::Result<Vec<_>, _>>()
                        .map_err(|error| {
                            anyhow::anyhow!("Invalid FTP_TEST_CA_CERT '{}': {}", path, error)
                        })?;
                    let mut roots = suppaftp::tokio_rustls::rustls::RootCertStore::empty();
                    let (added, ignored) = roots.add_parsable_certificates(certificates);
                    if added == 0 || ignored > 0 {
                        return Err(anyhow::anyhow!(
                            "FTP_TEST_CA_CERT '{}' did not contain a valid CA certificate",
                            path
                        ));
                    }
                    suppaftp::tokio_rustls::rustls::ClientConfig::builder()
                        .with_root_certificates(roots)
                        .with_no_client_auth()
                }
                Err(_) => tls_config,
            };
            let tls_connector = suppaftp::tokio_rustls::TlsConnector::from(Arc::new(tls_config));
            let secure_stream = ftp_stream
                .into_secure(
                    AsyncRustlsConnector::from(tls_connector),
                    config.host.trim_matches(['[', ']']),
                )
                .await
                .map_err(|e| anyhow::anyhow!("FTPS TLS handshake failed: {}", e))?;

            tracing::info!("FTPS TLS handshake complete");
            FtpStreamKind::Secure(secure_stream)
        } else {
            let ftp_stream = tokio::time::timeout(timeout_duration, AsyncFtpStream::connect(&addr))
                .await
                .map_err(|_| {
                    anyhow::anyhow!(
                        "FTP connection timed out after 15s. Check host {} and port {}.",
                        config.host,
                        config.port
                    )
                })?
                .map_err(|e| anyhow::anyhow!("FTP TCP connect to {} failed: {}", addr, e))?;

            tracing::info!("FTP TCP connected to {}", addr);
            FtpStreamKind::Plain(ftp_stream)
        };

        // Authenticate
        {
            let (user, pass) = if config.anonymous {
                ("anonymous", "anonymous@")
            } else {
                (config.username.as_str(), config.password.as_str())
            };
            tracing::info!("FTP authenticating as '{}'", user);
            match &mut stream_kind {
                FtpStreamKind::Plain(s) => s.login(user, pass).await,
                FtpStreamKind::Secure(s) => s.login(user, pass).await,
            }
            .map_err(|e| anyhow::anyhow!("FTP authentication failed for user '{}': {}", user, e))?;
        }

        tracing::info!("FTP authenticated successfully");

        // Never probe EPSV by issuing the command directly: EPSV allocates a
        // passive data listener, and abandoning that listener can block the
        // next transfer until the server's data timeout expires. Use EPSV for
        // literal IPv6 endpoints and PASV with the control peer substituted
        // for IPv4/DNS endpoints (the most interoperable NAT-safe default).
        let use_extended_passive = config
            .host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_ipv6());
        match &mut stream_kind {
            FtpStreamKind::Plain(s) if use_extended_passive => s.set_mode(Mode::ExtendedPassive),
            FtpStreamKind::Secure(s) if use_extended_passive => s.set_mode(Mode::ExtendedPassive),
            FtpStreamKind::Plain(s) => s.set_passive_nat_workaround(true),
            FtpStreamKind::Secure(s) => s.set_passive_nat_workaround(true),
        }
        tracing::info!(
            "FTP data connections will use {}",
            if use_extended_passive {
                "EPSV"
            } else {
                "PASV with NAT workaround"
            }
        );

        // UTF8 is optional and some legacy servers reject OPTS UTF8 ON. Only
        // send it when advertised, and keep the connection usable if the
        // option itself is refused.
        let features = match &mut stream_kind {
            FtpStreamKind::Plain(s) => s.feat().await.ok(),
            FtpStreamKind::Secure(s) => s.feat().await.ok(),
        };
        if features
            .as_ref()
            .is_some_and(|features| features.contains_key("UTF8"))
        {
            let result = match &mut stream_kind {
                FtpStreamKind::Plain(s) => s.opts("UTF8", Some("ON")).await,
                FtpStreamKind::Secure(s) => s.opts("UTF8", Some("ON")).await,
            };
            if let Err(error) = result {
                tracing::warn!(
                    "FTP server advertised UTF8 but rejected OPTS UTF8 ON: {}",
                    error
                );
            }
        }

        // Set binary transfer type
        {
            match &mut stream_kind {
                FtpStreamKind::Plain(s) => s.transfer_type(suppaftp::types::FileType::Binary).await,
                FtpStreamKind::Secure(s) => {
                    s.transfer_type(suppaftp::types::FileType::Binary).await
                }
            }
            .map_err(|e| anyhow::anyhow!("Failed to set binary transfer type: {}", e))?;
        }

        tracing::info!("FTP connection fully established to {}", addr);

        Ok(Self {
            stream: Some(stream_kind),
            config: Some(config.clone()),
        })
    }

    #[cfg(test)]
    pub fn is_connected(&self) -> bool {
        self.stream.is_some()
    }

    pub async fn disconnect(&mut self) -> Result<()> {
        if let Some(kind) = self.stream.take() {
            match kind {
                FtpStreamKind::Plain(mut s) => {
                    let _ = s.quit().await;
                }
                FtpStreamKind::Secure(mut s) => {
                    let _ = s.quit().await;
                }
            }
        }
        Ok(())
    }

    pub async fn reconnect(&mut self) -> Result<()> {
        let config = self
            .config
            .clone()
            .ok_or_else(|| anyhow::anyhow!("FTP reconnect settings are unavailable."))?;
        let _ = self.disconnect().await;
        *self = Self::connect(&config).await?;
        Ok(())
    }

    pub async fn duplicate(&self) -> Result<Self> {
        let config = self
            .config
            .clone()
            .ok_or_else(|| anyhow::anyhow!("FTP transfer settings are unavailable."))?;
        Self::connect(&config).await
    }

    // ===== File Operations =====

    /// List directory contents at `path`.
    pub async fn list_dir(&mut self, path: &str) -> Result<Vec<FileEntry>> {
        let entries: Vec<String> = ftp_stream!(self, s => {
            s.list(Some(path)).await.map_err(|e| {
                anyhow::anyhow!("Failed to list directory '{}': {}", path, e)
            })?
        });

        let mut result = Vec::new();
        for line in entries {
            if let Some(entry) = parse_ftp_list_line(&line) {
                if entry.name == "." || entry.name == ".." {
                    continue;
                }
                result.push(entry);
            }
        }

        // Sort: directories first, then by name
        result.sort_by(|a, b| {
            let a_is_dir = matches!(a.file_type, FileEntryType::Directory);
            let b_is_dir = matches!(b.file_type, FileEntryType::Directory);
            b_is_dir
                .cmp(&a_is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });

        Ok(result)
    }

    pub(crate) async fn directory_exists(&mut self, path: &str) -> Result<bool> {
        ftp_stream!(self, client => {
            let original = client.pwd().await?;
            if client.cwd(path).await.is_err() { return Ok(false); }
            client.cwd(&original).await?;
            Ok(true)
        })
    }

    pub async fn path_exists(&mut self, path: &str) -> Result<bool> {
        Ok(ftp_stream!(self, stream => {
            stream.mlst(Some(path)).await.is_ok() || stream.size(path).await.is_ok()
        }))
    }

    /// Download a remote file to a local path. Returns bytes downloaded.
    pub async fn download_file(&mut self, remote_path: &str, local_path: &str) -> Result<u64> {
        let data: Vec<u8> = ftp_stream!(self, s => {
            let mut data_stream = s.retr_as_stream(remote_path).await.map_err(|e| {
                anyhow::anyhow!("Failed to download file '{}': {}", remote_path, e)
            })?;
            let mut buf = Vec::new();
            data_stream.read_to_end(&mut buf).await.map_err(|e| {
                anyhow::anyhow!("Failed to read download stream: {}", e)
            })?;
            s.finalize_retr_stream(data_stream).await.map_err(|e| {
                anyhow::anyhow!("Failed to finalize download: {}", e)
            })?;
            buf
        });

        let total_bytes = data.len() as u64;
        tokio::fs::write(local_path, data).await?;
        Ok(total_bytes)
    }

    pub async fn download_file_resumable_with_progress<F, Fut>(
        &mut self,
        remote_path: &str,
        local_path: &str,
        requested_offset: u64,
        mut on_progress: F,
    ) -> Result<u64>
    where
        F: FnMut(u64, u64) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        let total = ftp_stream!(self, s => {
            s.size(remote_path).await.map_err(|error| {
                anyhow::anyhow!("Failed to inspect remote file '{}': {}", remote_path, error)
            })? as u64
        });
        let local_size = tokio::fs::metadata(local_path)
            .await
            .map(|value| value.len())
            .unwrap_or(0);
        let requested_offset = requested_offset.min(local_size).min(total);
        let offset = if requested_offset > 0 {
            ftp_stream!(self, s => {
                if s.resume_transfer(requested_offset as usize).await.is_ok() {
                    requested_offset
                } else {
                    0
                }
            })
        } else {
            0
        };
        let mut output = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(offset == 0)
            .open(local_path)
            .await?;
        output.set_len(offset).await?;
        output.seek(SeekFrom::Start(offset)).await?;
        let mut transferred = offset;
        on_progress(transferred, total).await?;
        ftp_stream!(self, s => {
            let mut data_stream = s.retr_as_stream(remote_path).await.map_err(|error| {
                anyhow::anyhow!("Failed to resume download '{}': {}", remote_path, error)
            })?;
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                let count = data_stream.read(&mut buffer).await?;
                if count == 0 { break; }
                output.write_all(&buffer[..count]).await?;
                transferred += count as u64;
                on_progress(transferred, total).await?;
            }
            output.flush().await?;
            s.finalize_retr_stream(data_stream).await.map_err(|error| {
                anyhow::anyhow!("Failed to finalize resumed download '{}': {}", remote_path, error)
            })?;
        });
        Ok(transferred)
    }

    pub async fn upload_file_resumable(
        &mut self,
        local_path: &str,
        remote_path: &str,
        requested_offset: u64,
    ) -> Result<u64> {
        let data = tokio::fs::read(local_path).await.map_err(|error| {
            anyhow::anyhow!("Failed to read local file '{}': {}", local_path, error)
        })?;
        let total = data.len() as u64;
        let remote_size =
            ftp_stream!(self, s => { s.size(remote_path).await.ok().unwrap_or(0) as u64 });
        let offset =
            if requested_offset > 0 && remote_size >= requested_offset && remote_size <= total {
                remote_size
            } else {
                0
            };
        if offset == 0 {
            return self.upload_file(local_path, remote_path).await;
        }
        let resume_supported =
            ftp_stream!(self, s => { s.resume_transfer(offset as usize).await.is_ok() });
        if !resume_supported {
            return self.upload_file(local_path, remote_path).await;
        }
        let stream = self
            .stream
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("FTP session not connected"))?;
        let mut reader = Cursor::new(&data[offset as usize..]);
        match stream {
            FtpStreamKind::Plain(stream) => {
                stream
                    .put_file(remote_path, &mut reader)
                    .await
                    .map_err(|error| {
                        anyhow::anyhow!("Failed to resume upload '{}': {}", remote_path, error)
                    })?;
            }
            FtpStreamKind::Secure(stream) => {
                let mut data_stream =
                    stream.put_with_stream(remote_path).await.map_err(|error| {
                        anyhow::anyhow!("Failed to resume upload '{}': {}", remote_path, error)
                    })?;
                tokio::io::copy(&mut reader, &mut data_stream).await?;
                data_stream.shutdown().await?;
                let mut tcp_stream = data_stream.into_tcp_stream()?;
                tcp_stream.shutdown().await?;
                let mut shutdown_response = Vec::new();
                tokio::time::timeout(
                    Duration::from_secs(10),
                    tcp_stream.read_to_end(&mut shutdown_response),
                )
                .await
                .map_err(|_| {
                    anyhow::anyhow!("FTPS server did not close resumed upload data connection")
                })??;
                drop(tcp_stream);
                tokio::time::timeout(
                    Duration::from_secs(30),
                    stream.finalize_put_stream(tokio::io::sink()),
                )
                .await
                .map_err(|_| anyhow::anyhow!("FTPS server did not confirm resumed upload"))??;
            }
        }
        Ok(total)
    }

    /// Upload a local file to a remote path. Returns bytes uploaded.
    pub async fn upload_file(&mut self, local_path: &str, remote_path: &str) -> Result<u64> {
        self.upload_file_with_progress(local_path, remote_path, |_, _| async { Ok(()) })
            .await
    }

    pub async fn upload_file_with_progress<F, Fut>(
        &mut self,
        local_path: &str,
        remote_path: &str,
        mut on_progress: F,
    ) -> Result<u64>
    where
        F: FnMut(u64, u64) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        let mut reader = tokio::fs::File::open(local_path).await?;
        let total_bytes = reader.metadata().await?.len();
        let mut buffer = vec![0; 64 * 1024];
        on_progress(0, total_bytes).await?;
        let stream = self
            .stream
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("FTP session not connected"))?;

        match stream {
            FtpStreamKind::Plain(stream) => {
                let mut data = stream.put_with_stream(remote_path).await?;
                copy_upload(
                    &mut reader,
                    &mut data,
                    &mut buffer,
                    total_bytes,
                    &mut on_progress,
                )
                .await?;
                stream.finalize_put_stream(data).await?;
            }
            FtpStreamKind::Secure(stream) => {
                // tokio-rustls sends TLS close_notify on shutdown but deliberately
                // keeps the underlying TCP socket open. Some FTPS servers wait for
                // a TCP FIN before replying with 226, which made uploads stall until
                // the server's ten-minute data timeout. Finish TLS first, unwrap the
                // socket, and let suppaftp close the TCP write side before it waits
                // for the control-channel completion response.
                let mut data_stream = stream.put_with_stream(remote_path).await.map_err(|e| {
                    anyhow::anyhow!("Failed to start upload for '{}': {}", remote_path, e)
                })?;
                copy_upload(
                    &mut reader,
                    &mut data_stream,
                    &mut buffer,
                    total_bytes,
                    &mut on_progress,
                )
                .await?;
                data_stream.shutdown().await.map_err(|e| {
                    anyhow::anyhow!("Failed to finish TLS upload for '{}': {}", remote_path, e)
                })?;
                let mut tcp_stream = data_stream.into_tcp_stream().map_err(|e| {
                    anyhow::anyhow!(
                        "Failed to close FTPS data connection for '{}': {}",
                        remote_path,
                        e
                    )
                })?;
                // Send a TCP FIN after close_notify, then drain the peer's TLS
                // shutdown response. Dropping a Linux socket with unread peer
                // data can emit RST and discard queued upload bytes.
                tcp_stream.shutdown().await.map_err(|e| {
                    anyhow::anyhow!("Failed to half-close FTPS upload '{}': {}", remote_path, e)
                })?;
                let mut shutdown_response = Vec::new();
                tokio::time::timeout(
                    Duration::from_secs(10),
                    tcp_stream.read_to_end(&mut shutdown_response),
                )
                .await
                .map_err(|_| {
                    anyhow::anyhow!(
                        "FTPS server did not close data connection '{}' within 10 seconds",
                        remote_path
                    )
                })?
                .map_err(|e| {
                    anyhow::anyhow!("Failed to drain FTPS shutdown for '{}': {}", remote_path, e)
                })?;
                drop(tcp_stream);
                tokio::time::timeout(
                    Duration::from_secs(30),
                    stream.finalize_put_stream(tokio::io::sink()),
                )
                .await
                .map_err(|_| {
                    anyhow::anyhow!(
                        "FTPS server did not confirm upload '{}' within 30 seconds",
                        remote_path
                    )
                })?
                .map_err(|e| {
                    anyhow::anyhow!("Failed to finalize upload '{}': {}", remote_path, e)
                })?;
            }
        }

        Ok(total_bytes)
    }

    /// Create a directory on the remote server.
    pub async fn create_dir(&mut self, path: &str) -> Result<()> {
        ftp_stream!(self, s => {
            s.mkdir(path).await.map_err(|e| {
                anyhow::anyhow!("Failed to create directory '{}': {}", path, e)
            })?
        });
        Ok(())
    }

    /// Rename a file or directory.
    pub async fn rename(&mut self, old_path: &str, new_path: &str) -> Result<()> {
        ftp_stream!(self, s => {
            s.rename(old_path, new_path).await.map_err(|e| {
                anyhow::anyhow!("Failed to rename '{}' to '{}': {}", old_path, new_path, e)
            })?
        });
        Ok(())
    }

    /// Change metadata using the widely implemented SITE CHMOD and MFMT
    /// extensions. Servers that do not support either extension return their
    /// original protocol error to the UI instead of silently succeeding.
    pub async fn set_metadata(
        &mut self,
        path: &str,
        permissions: Option<u32>,
        modified: Option<u32>,
        owner_id: Option<u32>,
        group_id: Option<u32>,
    ) -> Result<()> {
        if owner_id.is_some() || group_id.is_some() {
            return Err(anyhow::anyhow!(
                "FTP does not provide a portable owner or group change operation."
            ));
        }
        if let Some(mode) = permissions {
            ftp_stream!(self, s => {
                s.site(format!("CHMOD {:03o} {}", mode, path)).await.map_err(|error| {
                    anyhow::anyhow!("The FTP server could not change permissions for '{}': {}", path, error)
                })?
            });
        }
        if let Some(timestamp) = modified {
            let value = format_ftp_timestamp(timestamp as u64);
            ftp_stream!(self, s => {
                s.custom_command(
                    format!("MFMT {} {}", value, path),
                    &[Status::File, Status::RequestedFileActionOk],
                )
                .await
                .map_err(|error| {
                    anyhow::anyhow!("The FTP server could not change the modification date for '{}': {}", path, error)
                })?
            });
        }
        Ok(())
    }

    /// Delete a file on the remote server.
    pub async fn delete_file(&mut self, path: &str) -> Result<()> {
        ftp_stream!(self, s => {
            s.rm(path).await.map_err(|e| {
                anyhow::anyhow!("Failed to delete file '{}': {}", path, e)
            })?
        });
        Ok(())
    }

    /// Delete a directory on the remote server.
    pub async fn delete_dir(&mut self, path: &str) -> Result<()> {
        ftp_stream!(self, s => {
            s.rmdir(path).await.map_err(|e| {
                anyhow::anyhow!("Failed to delete directory '{}': {}", path, e)
            })?
        });
        Ok(())
    }
}

/// Parse a single line from the FTP LIST command (Unix `ls -l` format).
///
/// Supports the common variants encountered in the wild:
///   - `perms links owner group size mon day time name`            (9 tokens)
///   - `perms links owner size mon day time name`                  (8 tokens, busybox)
///   - `perms[+/.] ... system_u:object_r:... size mon day time name` (10+ tokens, ACL/SELinux)
///   - numeric or symbolic owner/group
///
/// The key invariant used to locate fields: the date triple (`Mon DD HH:MM` or
/// `Mon DD YYYY`) always sits immediately to the left of the file name, and
/// the size is the rightmost numeric token to the left of the date. Everything
/// after the date triple is the file name (preserving embedded spaces).
fn parse_ftp_list_line(line: &str) -> Option<FileEntry> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }

    // `ls -l` emits a "total NNN" summary as its first line — never a file entry.
    // Reject it explicitly so it doesn't get misparsed as a weird file.
    let tokens: Vec<&str> = line.split_whitespace().collect();
    if tokens.len() >= 2 && tokens[0].eq_ignore_ascii_case("total") {
        return None;
    }

    // Must start with a perms-like token (d/l/- followed by rwx/-).
    let perms_str = tokens.first()?;
    if !is_perms_token(perms_str) {
        return None;
    }

    let file_type = if perms_str.starts_with('d') {
        FileEntryType::Directory
    } else if perms_str.starts_with('l') {
        FileEntryType::Symlink
    } else {
        FileEntryType::File
    };

    // Locate the date triple by scanning for a recognised month abbreviation.
    // Layout to the right of `month_idx`: [month, day, time_or_year, name...].
    // We need at least 4 tokens from `month_idx` onward (month + day + date + name).
    let month_idx = (0..tokens.len().saturating_sub(3)).find(|&i| {
        is_month_abbr(tokens[i]) && is_day(tokens.get(i + 1)) && is_date_field(tokens.get(i + 2))
    })?;

    let month = tokens[month_idx];
    let day = tokens[month_idx + 1];
    let time_or_year = tokens[month_idx + 2];
    let modified = parse_ftp_modified(month, day, time_or_year);

    // Name is everything after the date triple (preserves embedded spaces).
    let name_raw = tokens[month_idx + 3..].join(" ");
    // For symlinks, strip the " -> target" suffix.
    let name = if matches!(file_type, FileEntryType::Symlink) {
        name_raw
            .split(" -> ")
            .next()
            .unwrap_or(&name_raw)
            .to_string()
    } else {
        name_raw
    };

    if name.is_empty() {
        return None;
    }

    // Size is the rightmost numeric token strictly left of the date triple.
    // (Falls back to 0 for listings without a size column — e.g. some minimal daemons.)
    // Its index lets us read owner/group relative to it (see below).
    let size_idx = tokens[..month_idx]
        .iter()
        .rposition(|t| t.parse::<u64>().is_ok());
    let size = size_idx
        .and_then(|i| tokens[i].parse::<u64>().ok())
        .unwrap_or(0);

    // Owner/group: `perms links owner group [context] size`. Owner is always the
    // 3rd column; group is the 4th when the size token sits at index 4 or later
    // (a size at index 3 is the no-group BusyBox variant, an optional SELinux
    // context column pushes size further right).
    let owner = tokens.get(2).map(|s| s.to_string());
    let group = match size_idx {
        Some(i) if i > 3 => tokens.get(3).map(|s| s.to_string()),
        _ => None,
    };

    Some(FileEntry {
        name,
        path_component: None,
        download_name: None,
        size,
        modified,
        permissions: Some(perms_str.to_string()),
        file_type,
        owner,
        group,
    })
}

/// True for a Unix permission string like `drwxr-xr-x`, `-rw-r--r--`,
/// `lrwxrwxrwx`, optionally with an ACL (`+`) or SELinux-context (`.`) suffix.
fn is_perms_token(s: &str) -> bool {
    // Bare perms are 10 chars: 1 type char (`d`/`l`/`-`) + 9 rwx/- chars.
    // An ACL (`+`) or SELinux-context (`.`) suffix adds one more char → 11.
    let bytes = s.as_bytes();
    let body_len = bytes.len();
    if !(10..=11).contains(&body_len) {
        return false;
    }
    if !matches!(bytes[0], b'd' | b'l' | b'-') {
        return false;
    }
    // Positions 1..=9 (9 chars) must all be r/w/x/-.
    bytes[1..10]
        .iter()
        .all(|&b| matches!(b, b'r' | b'w' | b'x' | b'-'))
}

fn is_month_abbr(s: &str) -> bool {
    matches!(
        s,
        "Jan"
            | "Feb"
            | "Mar"
            | "Apr"
            | "May"
            | "Jun"
            | "Jul"
            | "Aug"
            | "Sep"
            | "Oct"
            | "Nov"
            | "Dec"
    )
}

/// True for a day-of-month token: 1–2 digits, optionally with a trailing
/// non-digit (some locales pad with `_` etc.).
fn is_day(s: Option<&&str>) -> bool {
    let Some(s) = s else { return false };
    s.trim_end_matches(|c: char| !c.is_ascii_digit())
        .parse::<u32>()
        .map(|d| (1..=31).contains(&d))
        .unwrap_or(false)
}

/// True for the third date column: either `HH:MM` (recent file) or `YYYY` (older).
fn is_date_field(s: Option<&&str>) -> bool {
    let Some(s) = s else { return false };
    if s.contains(':') {
        // HH:MM — two colon-separated numeric parts.
        let parts: Vec<&str> = s.split(':').collect();
        parts.len() == 2
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    } else {
        // YYYY — a 4-digit year.
        s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit())
    }
}

/// Parse FTP `ls` date fields ("Mon DD HH:MM" or "Mon DD YYYY") into "yyyy-mm-dd hh:mm:ss".
fn parse_ftp_modified(month_str: &str, day_str: &str, time_or_year: &str) -> Option<String> {
    let month_num = match month_str {
        "Jan" => 1u32,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let day: u32 = day_str.parse().unwrap_or(1);

    if time_or_year.contains(':') {
        // Recent file: "HH:MM" — use current year, seconds = 00
        let parts: Vec<&str> = time_or_year.splitn(2, ':').collect();
        let hh: u32 = parts.first().and_then(|s| s.parse().ok()).unwrap_or(0);
        let mm: u32 = parts.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let current_year = {
            let days = now / 86400;
            let mut y = 1970i64;
            let mut rem = days as i64;
            loop {
                let dy = if is_leap_year(y) { 366 } else { 365 };
                if rem < dy {
                    break;
                }
                rem -= dy;
                y += 1;
            }
            y as u32
        };
        Some(format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:00",
            current_year, month_num, day, hh, mm
        ))
    } else {
        // Older file: "YYYY" — time is 00:00:00
        let year: u32 = time_or_year.parse().unwrap_or(1970);
        Some(format!("{:04}-{:02}-{:02} 00:00:00", year, month_num, day))
    }
}

fn is_leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

fn format_ftp_timestamp(timestamp: u64) -> String {
    let days = timestamp / 86_400;
    let seconds = timestamp % 86_400;
    let (year, month, day) = days_to_ymd(days as i64);
    format!(
        "{:04}{:02}{:02}{:02}{:02}{:02}",
        year,
        month,
        day,
        seconds / 3_600,
        (seconds % 3_600) / 60,
        seconds % 60
    )
}

fn days_to_ymd(mut days: i64) -> (i64, u32, u32) {
    days += 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let doe = (days - era * 146_097) as u32;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let day_of_year = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

// =============================================================================
// Integration tests — require a live FTP server
//
// The tests are gated behind the FTP_TEST_HOST env var so they are skipped
// in CI / normal `cargo test` runs.
// =============================================================================
#[cfg(test)]
mod tests {
    use super::*;

    /// Helper – read env vars or skip the test.
    fn test_config() -> Option<FtpConfig> {
        let host = std::env::var("FTP_TEST_HOST").ok()?;
        let user = std::env::var("FTP_TEST_USER").unwrap_or_else(|_| "xxxx".into());
        let pass = std::env::var("FTP_TEST_PASS").unwrap_or_else(|_| "xxxxxxx".into());
        let port: u16 = std::env::var("FTP_TEST_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(21);
        let ftps_enabled = std::env::var("FTP_TEST_TLS")
            .map(|value| matches!(value.as_str(), "1" | "true" | "TRUE"))
            .unwrap_or(false);
        Some(FtpConfig {
            host,
            port,
            username: user,
            password: pass,
            ftps_enabled,
            anonymous: false,
        })
    }

    // ---- 1. Connect & disconnect -----------------------------------------

    #[tokio::test]
    async fn test_ftp_connect_and_disconnect() {
        let Some(cfg) = test_config() else {
            eprintln!("SKIP: FTP_TEST_HOST not set");
            return;
        };

        let mut client = FtpClient::connect(&cfg)
            .await
            .expect("FTP connect should succeed");

        assert!(client.is_connected(), "client should be connected");

        client
            .disconnect()
            .await
            .expect("disconnect should succeed");
        assert!(!client.is_connected(), "client should be disconnected");

        client
            .reconnect()
            .await
            .expect("reconnect after disconnect should succeed");
        client.list_dir("/").await.expect("list after reconnect");
        let mut parallel = client
            .duplicate()
            .await
            .expect("open parallel FTP transfer session");
        parallel
            .list_dir("/")
            .await
            .expect("list through parallel FTP session");
        parallel
            .disconnect()
            .await
            .expect("disconnect parallel FTP session");
        client
            .disconnect()
            .await
            .expect("disconnect recovered session");
    }

    // ---- 2. Connect with wrong credentials --------------------------------

    #[tokio::test]
    async fn test_ftp_connect_bad_credentials() {
        let Some(mut cfg) = test_config() else {
            eprintln!("SKIP: FTP_TEST_HOST not set");
            return;
        };
        cfg.password = "wrong-password-definitely".into();

        let result = FtpClient::connect(&cfg).await;
        assert!(result.is_err(), "connect with bad password should fail");

        let err_msg = result.err().unwrap().to_string();
        eprintln!("Expected error: {}", err_msg);
        assert!(
            err_msg.to_lowercase().contains("auth")
                || err_msg.to_lowercase().contains("login")
                || err_msg.to_lowercase().contains("fail"),
            "error should mention authentication failure, got: {}",
            err_msg
        );
    }

    // ---- 3. List root directory -------------------------------------------

    #[tokio::test]
    async fn test_ftp_list_root() {
        let Some(cfg) = test_config() else {
            eprintln!("SKIP: FTP_TEST_HOST not set");
            return;
        };

        let mut client = FtpClient::connect(&cfg).await.expect("connect");

        let entries = client.list_dir("/").await.expect("list root directory");
        eprintln!("Root contains {} entries:", entries.len());
        for e in &entries {
            eprintln!("  {:?}  {:>10}  {}", e.file_type, e.size, e.name);
        }
        // Root should be listable (may be empty on fresh server)

        client.disconnect().await.ok();
    }

    // ---- 4. Full CRUD cycle: mkdir → upload → list → download → rename → delete

    #[tokio::test]
    async fn test_ftp_crud_cycle() {
        let Some(cfg) = test_config() else {
            eprintln!("SKIP: FTP_TEST_HOST not set");
            return;
        };

        let mut client = FtpClient::connect(&cfg).await.expect("connect");

        let test_dir = "/harbor_e2e_空フォルダ";
        let test_file_remote = format!("{}/港便り.txt", test_dir);
        let renamed_file_remote = format!("{}/港便り_確認済み.txt", test_dir);

        // --- Clean up from any previous failed run ---
        let _ = client.delete_file(&renamed_file_remote).await;
        let _ = client.delete_file(&test_file_remote).await;
        let _ = client.delete_dir(test_dir).await;

        // 4a. Create directory
        client
            .create_dir(test_dir)
            .await
            .expect("create_dir should succeed");
        eprintln!("Created directory: {}", test_dir);

        // 4b. Upload a file
        let tmp_upload = std::env::temp_dir().join("harbor_e2e_upload.txt");
        let tmp_partial_upload = std::env::temp_dir().join("harbor_e2e_partial_upload.txt");
        let upload_content = vec![b'H'; 2 * 1024 * 1024 + 17];
        let resume_offset = 512 * 1024;
        tokio::fs::write(&tmp_upload, &upload_content)
            .await
            .expect("write temp file");
        tokio::fs::write(&tmp_partial_upload, &upload_content[..resume_offset])
            .await
            .expect("write partial temp file");

        client
            .upload_file(tmp_partial_upload.to_str().unwrap(), &test_file_remote)
            .await
            .expect("partial upload should succeed");
        let uploaded_bytes = client
            .upload_file_resumable(
                tmp_upload.to_str().unwrap(),
                &test_file_remote,
                resume_offset as u64,
            )
            .await
            .expect("resumable upload should succeed");
        assert_eq!(uploaded_bytes, upload_content.len() as u64);
        eprintln!("Uploaded {} bytes to {}", uploaded_bytes, test_file_remote);
        client
            .set_metadata(
                &test_file_remote,
                Some(0o640),
                Some(1_787_706_123),
                None,
                None,
            )
            .await
            .expect("set FTP metadata");

        // 4c. List directory — should contain our file
        let entries = client.list_dir(test_dir).await.expect("list test dir");
        eprintln!("Directory {} contains {} entries", test_dir, entries.len());
        let found = entries.iter().any(|e| e.name == "港便り.txt");
        assert!(
            found,
            "uploaded file should appear in listing: {:?}",
            entries.iter().map(|e| &e.name).collect::<Vec<_>>()
        );
        let metadata_entry = entries
            .iter()
            .find(|entry| entry.name == "港便り.txt")
            .unwrap();
        assert!(metadata_entry
            .permissions
            .as_deref()
            .is_some_and(|value| value.ends_with("rw-r-----")));
        assert_eq!(
            metadata_entry.modified.as_deref(),
            Some("2026-08-26 01:02:00")
        );

        // 4d. Download the file and verify contents
        let tmp_download = std::env::temp_dir().join("harbor_e2e_download.txt");
        tokio::fs::write(&tmp_download, &upload_content[..resume_offset])
            .await
            .expect("write partial download");
        let downloaded_bytes = client
            .download_file_resumable_with_progress(
                &test_file_remote,
                tmp_download.to_str().unwrap(),
                resume_offset as u64,
                |_, _| async { Ok(()) },
            )
            .await
            .expect("resumable download should succeed");
        assert_eq!(downloaded_bytes, upload_content.len() as u64);

        let downloaded_data = tokio::fs::read(&tmp_download)
            .await
            .expect("read downloaded");
        assert_eq!(
            downloaded_data, upload_content,
            "downloaded content should match uploaded content"
        );
        eprintln!("Download verified: {} bytes match", downloaded_bytes);

        // 4e. Rename the file
        client
            .rename(&test_file_remote, &renamed_file_remote)
            .await
            .expect("rename should succeed");
        eprintln!("Renamed {} → {}", test_file_remote, renamed_file_remote);

        // Verify rename: old name gone, new name present
        let entries_after = client.list_dir(test_dir).await.expect("list after rename");
        assert!(
            !entries_after.iter().any(|e| e.name == "港便り.txt"),
            "old file name should be gone"
        );
        assert!(
            entries_after
                .iter()
                .any(|e| e.name == "港便り_確認済み.txt"),
            "renamed file should exist"
        );

        // 4f. Delete the file
        client
            .delete_file(&renamed_file_remote)
            .await
            .expect("delete_file should succeed");
        eprintln!("Deleted {}", renamed_file_remote);

        // 4g. Delete the directory
        client
            .delete_dir(test_dir)
            .await
            .expect("delete_dir should succeed");
        eprintln!("Deleted directory {}", test_dir);

        // Verify cleanup
        let root_entries = client.list_dir("/").await.expect("list root");
        assert!(
            !root_entries
                .iter()
                .any(|e| e.name == "harbor_e2e_空フォルダ"),
            "test directory should be removed"
        );
        eprintln!("Cleanup verified: test directory removed from root listing");

        // Cleanup temp files
        let _ = tokio::fs::remove_file(&tmp_upload).await;
        let _ = tokio::fs::remove_file(&tmp_partial_upload).await;
        let _ = tokio::fs::remove_file(&tmp_download).await;

        client.disconnect().await.ok();
        eprintln!("FTP CRUD E2E test PASSED ✓");
    }

    // ---- 5. Parse FTP LIST line -------------------------------------------

    #[test]
    fn test_parse_ftp_list_line_unix_dir() {
        let line = "drwxr-xr-x   2 user group  4096 Jan 15 12:00 mydir";
        let entry = parse_ftp_list_line(line).expect("should parse");
        assert_eq!(entry.name, "mydir");
        assert!(matches!(entry.file_type, FileEntryType::Directory));
        assert_eq!(entry.size, 4096);
        assert_eq!(entry.permissions.as_deref(), Some("drwxr-xr-x"));
        assert_eq!(entry.owner.as_deref(), Some("user"));
        assert_eq!(entry.group.as_deref(), Some("group"));
    }

    #[test]
    fn test_parse_ftp_list_line_unix_file() {
        let line = "-rw-r--r--   1 user group  12345 Feb 28 09:30 report.pdf";
        let entry = parse_ftp_list_line(line).expect("should parse");
        assert_eq!(entry.name, "report.pdf");
        assert!(matches!(entry.file_type, FileEntryType::File));
        assert_eq!(entry.size, 12345);
        assert_eq!(entry.owner.as_deref(), Some("user"));
        assert_eq!(entry.group.as_deref(), Some("group"));
    }

    #[test]
    fn test_parse_ftp_list_line_symlink() {
        let line = "lrwxrwxrwx   1 user group  10 Mar 01 00:00 link -> target";
        let entry = parse_ftp_list_line(line).expect("should parse");
        assert_eq!(entry.name, "link");
        assert!(matches!(entry.file_type, FileEntryType::Symlink));
    }

    #[test]
    fn test_parse_ftp_list_line_name_with_spaces() {
        let line = "-rw-r--r--   1 user group  100 Dec 25 23:59 my file name.txt";
        let entry = parse_ftp_list_line(line).expect("should parse");
        assert_eq!(entry.name, "my file name.txt");
    }

    #[test]
    fn test_parse_ftp_list_line_empty() {
        assert!(parse_ftp_list_line("").is_none());
        assert!(parse_ftp_list_line("   ").is_none());
    }

    #[test]
    fn test_parse_ftp_list_line_dot_entries() {
        // These are filtered out in list_dir, but the parser itself should parse them
        let line = "drwxr-xr-x   2 user group  4096 Jan 01 00:00 .";
        let entry = parse_ftp_list_line(line).expect("should parse");
        assert_eq!(entry.name, ".");
    }

    // ---- Regression tests for variable-column LIST formats ----
    //
    // The original parser used fixed indices `tokens[4..8]` which only worked
    // for the strict 9-token "perms links owner group size mon day time name"
    // layout. Real-world FTP servers (notably embedded / arcade-style boxes
    // running busybox or SELinux-enabled distros) emit:
    //   - 8-token lines (no `group` column)        → silently lost metadata
    //   - 10+ token lines (SELinux context / ACL)  → name leaked time tokens,
    //     producing the exact "12:32 dev" / "2000 Pacman" corruption users saw.
    //
    // These tests lock in the robust from-the-right parsing behaviour.

    #[test]
    fn test_parse_ftp_list_line_selinux_context_dir() {
        // 10 tokens — the bug that produced "12:32 dev" in the file name.
        let line = "drwxr-xr-x. 2 root root system_u:object_r:default_t 4096 Jan 15 12:32 dev";
        let entry = parse_ftp_list_line(line).expect("should parse");
        assert_eq!(entry.name, "dev");
        assert!(matches!(entry.file_type, FileEntryType::Directory));
        assert_eq!(entry.size, 4096);
        // SELinux context column sits between group and size — group still found.
        assert_eq!(entry.owner.as_deref(), Some("root"));
        assert_eq!(entry.group.as_deref(), Some("root"));
        // Time-format date must keep its time-of-day, not bleed into the name.
        assert!(
            entry
                .modified
                .as_deref()
                .unwrap_or("")
                .ends_with(" 12:32:00"),
            "modified should keep 12:32:00, got: {:?}",
            entry.modified
        );
    }

    #[test]
    fn test_parse_ftp_list_line_selinux_context_file_year() {
        // 11 tokens — the bug that produced "2000 Pacman" / "2000 gamelist.xml".
        let line =
            "-rw-r--r--. 1 root root system_u:object_r:default_t 85234 Nov 09  2000 gamelist.xml";
        let entry = parse_ftp_list_line(line).expect("should parse");
        assert_eq!(entry.name, "gamelist.xml");
        assert!(matches!(entry.file_type, FileEntryType::File));
        assert_eq!(entry.size, 85234);
        assert_eq!(entry.modified.as_deref(), Some("2000-11-09 00:00:00"));
    }

    #[test]
    fn test_parse_ftp_list_line_acl_extended() {
        // ACL `+` suffix on perms — extra columns must not corrupt parsing.
        let line = "drwxr-xr-x+  3 root root  4096 Feb 28  2024 with spaces in name";
        let entry = parse_ftp_list_line(line).expect("should parse");
        assert_eq!(entry.name, "with spaces in name");
        assert_eq!(entry.size, 4096);
        assert_eq!(entry.modified.as_deref(), Some("2024-02-28 00:00:00"));
    }

    #[test]
    fn test_parse_ftp_list_line_no_group_busybox() {
        // busybox/embedded omit the `group` column → 8 tokens. Must still
        // recover size + modified + permissions rather than falling back.
        let line = "-rw-r--r--   1 root  85234 Jul 27 12:46 gamelist.xml";
        let entry = parse_ftp_list_line(line).expect("should parse");
        assert_eq!(entry.name, "gamelist.xml");
        assert_eq!(entry.size, 85234);
        assert_eq!(entry.permissions.as_deref(), Some("-rw-r--r--"));
        // No group column → owner parsed, group left as None.
        assert_eq!(entry.owner.as_deref(), Some("root"));
        assert_eq!(entry.group, None);
        assert!(
            entry.modified.is_some(),
            "modified should be parsed, got None"
        );
    }

    #[test]
    fn test_parse_ftp_list_line_no_group_dir() {
        let line = "drwxr-xr-x   2 root  4096 Jan 15 12:32 dev";
        let entry = parse_ftp_list_line(line).expect("should parse");
        assert_eq!(entry.name, "dev");
        assert!(matches!(entry.file_type, FileEntryType::Directory));
        assert_eq!(entry.size, 4096);
        assert!(entry.modified.is_some());
        assert_eq!(entry.owner.as_deref(), Some("root"));
        assert_eq!(entry.group, None);
    }

    #[test]
    fn test_parse_ftp_list_line_numeric_owner_group() {
        let line = "drwxr-xr-x 2 1000 1000 4096 Mar 01 09:15 shared";
        let entry = parse_ftp_list_line(line).expect("should parse");
        assert_eq!(entry.name, "shared");
        assert_eq!(entry.size, 4096);
        assert_eq!(entry.owner.as_deref(), Some("1000"));
        assert_eq!(entry.group.as_deref(), Some("1000"));
    }

    #[test]
    fn test_parse_ftp_list_line_symlink_with_extra_columns() {
        let line =
            "lrwxrwxrwx. 1 root root system_u:object_r:default_t 10 Mar 01 00:00 link -> target";
        let entry = parse_ftp_list_line(line).expect("should parse");
        assert_eq!(entry.name, "link");
        assert!(matches!(entry.file_type, FileEntryType::Symlink));
    }

    #[test]
    fn test_parse_ftp_list_line_name_with_spaces_extra_columns() {
        // Spaces in the filename PLUS a SELinux context column.
        let line =
            "-rw-r--r--. 1 root root system_u:object_r:default_t 100 Dec 25 23:59 my file name.txt";
        let entry = parse_ftp_list_line(line).expect("should parse");
        assert_eq!(entry.name, "my file name.txt");
        assert_eq!(entry.size, 100);
    }

    #[test]
    fn test_parse_ftp_list_line_total_line_ignored() {
        // `ls -l` prepends a "total NNN" summary line — must not be parsed as an entry.
        assert!(parse_ftp_list_line("total 123").is_none());
        assert!(parse_ftp_list_line("total 0").is_none());
    }

    /// End-to-end regression test reproducing the exact user-reported symptoms
    /// on an arcade/emulator FTP server (MAME dirs: Pacman, SEGA, Taito, ...).
    ///
    /// Before the fix, SELinux-context listings produced:
    ///   - name = "12:32 dev", "2000 Pacman", "2000 gamelist.xml"
    ///   - modified = bogus dates parsed from misaligned size/perms tokens
    ///
    /// After the fix, every field is correctly extracted.
    #[test]
    fn test_parse_ftp_list_line_user_scenario_arcade_box() {
        let lines = [
            "drwxr-xr-x. 2 root root system_u:object_r:default_t 4096 Jan 15 12:32 dev",
            "drwxr-xr-x. 2 root root system_u:object_r:default_t 4096 Jan 15 12:32 proc",
            "drwxr-xr-x. 2 root root system_u:object_r:default_t 4096 Jan 15 12:32 sys",
            "drwxr-xr-x. 2 root root system_u:object_r:default_t 4096 Jul 25 12:46 Pacman",
            "drwxr-xr-x. 2 root root system_u:object_r:default_t 4096 Jul 25 12:46 SEGA",
            "drwxr-xr-x. 2 root root system_u:object_r:default_t 4096 Jul 25 12:46 Taito",
            "-rw-r--r--. 1 root root system_u:object_r:default_t 85234 Nov 09  2000 gamelist.xml",
        ];

        let dev = parse_ftp_list_line(lines[0]).expect("dev must parse");
        assert_eq!(dev.name, "dev");
        assert!(matches!(dev.file_type, FileEntryType::Directory));
        assert_eq!(dev.size, 4096);

        let pacman = parse_ftp_list_line(lines[3]).expect("Pacman must parse");
        assert_eq!(pacman.name, "Pacman");
        assert!(matches!(pacman.file_type, FileEntryType::Directory));

        let gamelist = parse_ftp_list_line(lines[6]).expect("gamelist.xml must parse");
        assert_eq!(gamelist.name, "gamelist.xml");
        assert!(matches!(gamelist.file_type, FileEntryType::File));
        assert_eq!(gamelist.size, 85234);
        assert_eq!(gamelist.modified.as_deref(), Some("2000-11-09 00:00:00"));
    }

    // ---- Task 5.4: Additional unit tests ----

    #[test]
    fn test_ftp_config_deserialization() {
        let json = r#"{"host":"192.168.1.1","port":21,"username":"user","password":"pass","ftps_enabled":false,"anonymous":false}"#;
        let config: FtpConfig = serde_json::from_str(json).unwrap();
        assert_eq!(config.host, "192.168.1.1");
        assert_eq!(config.port, 21);
        assert_eq!(config.username, "user");
        assert_eq!(config.password, "pass");
        assert!(!config.ftps_enabled);
        assert!(!config.anonymous);
    }

    #[test]
    fn test_ftp_config_anonymous() {
        let json = r#"{"host":"ftp.example.com","port":21,"username":"","password":"","ftps_enabled":false,"anonymous":true}"#;
        let config: FtpConfig = serde_json::from_str(json).unwrap();
        assert!(config.anonymous);
    }

    #[test]
    fn test_ftp_config_ftps_enabled() {
        let json = r#"{"host":"secure.example.com","port":990,"username":"admin","password":"secret","ftps_enabled":true,"anonymous":false}"#;
        let config: FtpConfig = serde_json::from_str(json).unwrap();
        assert!(config.ftps_enabled);
        assert_eq!(config.port, 990);
    }

    #[test]
    fn test_new_client_is_disconnected() {
        let client = FtpClient::new();
        assert!(!client.is_connected());
    }

    #[tokio::test]
    async fn test_disconnect_on_new_client_is_ok() {
        let mut client = FtpClient::new();
        let result = client.disconnect().await;
        assert!(result.is_ok());
        assert!(!client.is_connected());
    }

    #[test]
    fn test_parse_ftp_list_large_file_size() {
        let line = "-rw-r--r--   1 user group  9999999999 Dec 31 23:59 huge.iso";
        let entry = parse_ftp_list_line(line).expect("should parse");
        assert_eq!(entry.name, "huge.iso");
        assert_eq!(entry.size, 9999999999);
    }

    #[test]
    fn test_parse_ftp_list_zero_size() {
        let line = "-rw-r--r--   1 user group  0 Apr 01 00:00 empty.txt";
        let entry = parse_ftp_list_line(line).expect("should parse");
        assert_eq!(entry.size, 0);
    }

    #[test]
    fn formats_mfmt_timestamp_in_utc() {
        assert_eq!(format_ftp_timestamp(1_787_706_123), "20260826010203");
    }
}
