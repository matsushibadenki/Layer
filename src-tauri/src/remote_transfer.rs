// Transfer dispatch and staged downloads adapted from FTP-client.
use crate::{remote::Client, sftp_client::FileEntryType};
use anyhow::{anyhow, ensure, Result};
use std::{future::ready, path::Path, time::Duration};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub(crate) fn valid_component(name: &str) -> bool {
    !name.is_empty() && !matches!(name, "." | "..") && !name.contains(['/', '\\', '\0', '\r', '\n'])
}

pub(crate) fn remote_child(parent: &str, name: &str) -> String {
    format!("{}/{name}", parent.trim_end_matches('/'))
}

pub(crate) fn check_unused(
    name: &str,
    entries: &[crate::sftp_client::FileEntry],
    case_insensitive: bool,
) -> Result<()> {
    let occupied = entries.iter().any(|entry| {
        entry.name == name || (case_insensitive && entry.name.to_lowercase() == name.to_lowercase())
    });
    ensure!(!occupied, "remoteTransferExists");
    Ok(())
}

pub(crate) fn local_suggestion(name: &str) -> &str {
    if !valid_component(name) {
        return "";
    }
    #[cfg(windows)]
    if !crate::local_path::valid_windows_name(name) {
        return "";
    }
    name
}

pub async fn stream_file(
    reader: &mut (impl AsyncRead + Unpin),
    writer: &mut (impl AsyncWrite + Unpin),
    expected: Option<u64>,
    mut progress: impl FnMut(u64, u64),
) -> Result<u64> {
    let mut buffer = vec![0; 64 * 1024];
    let mut transferred = 0;
    loop {
        let count = reader.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        writer.write_all(&buffer[..count]).await?;
        transferred += count as u64;
        progress(transferred, expected.unwrap_or(0));
    }
    ensure!(
        expected.is_none_or(|bytes| bytes == transferred),
        "remoteDownloadIntegrity"
    );
    writer.flush().await?;
    Ok(transferred)
}

async fn check_ftp_target(client: &mut Client, target: &str) -> Result<()> {
    if let Client::Ftp(ftp) = client {
        let exists = tokio::time::timeout(Duration::from_secs(12), ftp.path_exists(target))
            .await
            .map_err(|_| anyhow!("remoteTimeout"))??;
        ensure!(!exists, "remoteTransferExists");
    }
    Ok(())
}

pub(crate) struct UploadState<'a> {
    pub tag: &'a str,
    pub staged_parent: bool,
    pub s3_upload_id: Option<String>,
}

impl Client {
    pub(crate) async fn upload(
        &mut self,
        source: &Path,
        parent: &str,
        name: &str,
        state: UploadState<'_>,
        on_multipart: impl FnMut(&str) -> Result<()>,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<u64> {
        let stage_tag = state.tag;
        let owned_parent = state.staged_parent;
        ensure!(valid_component(name), "invalidName");
        let metadata = tokio::fs::metadata(source).await?;
        ensure!(metadata.is_file(), "remoteUploadRegularFile");
        let target = remote_child(parent, name);
        let insensitive = matches!(self, Self::Smb(_));
        let listing = tokio::time::timeout(Duration::from_secs(25), self.list(parent))
            .await
            .map_err(|_| anyhow!("remoteTimeout"))??;
        match self {
            Self::S3(client) => {
                if listing.iter().any(|entry| entry.name == name)
                    && client.owns_file(&target, stage_tag, metadata.len()).await?
                {
                    return Ok(metadata.len());
                }
                check_unused(name, &listing, insensitive)?;
                return client
                    .upload(
                        source,
                        &target,
                        stage_tag,
                        state.s3_upload_id.as_deref(),
                        on_multipart,
                        progress,
                    )
                    .await;
            }
            Self::GoogleDrive(client) => {
                if let Some(entry) = client
                    .find_transfer_item(parent, name, stage_tag, false)
                    .await?
                {
                    ensure!(entry.size == metadata.len(), "remoteUploadChanged");
                    return Ok(entry.size);
                }
                check_unused(name, &listing, insensitive)?;
                return client
                    .upload(source, parent, name, stage_tag, progress)
                    .await;
            }
            _ => {}
        }
        if let Some(entry) = listing.iter().find(|entry| entry.name == name) {
            ensure!(
                owned_parent && entry.file_type == FileEntryType::File,
                "remoteTransferExists"
            );
            self.remove_transfer_file(&target, false).await?;
        } else {
            check_unused(name, &listing, insensitive)?;
            if owned_parent {
                if let Self::Ftp(ftp) = self {
                    if ftp.path_exists(&target).await? {
                        self.remove_transfer_file(&target, false).await?;
                    }
                }
            } else {
                check_ftp_target(self, &target).await?;
            }
        }
        progress(0, metadata.len());
        let local = source.to_str().ok_or_else(|| anyhow!("invalidPath"))?;
        let stage = remote_child(parent, &format!(".layer-upload-{stage_tag}.part"));
        let progress = |sent, total| {
            progress(sent, total);
            ready(Ok(()))
        };
        let result = async {
            let sent = match self {
                Self::Ftp(client) => {
                    client
                        .upload_file_with_progress(local, &stage, progress)
                        .await?
                }
                Self::Sftp(client) => {
                    client
                        .upload_file_with_progress(local, &stage, progress)
                        .await?
                }
                Self::Smb(client) => {
                    client
                        .upload_file_with_progress(local, &stage, progress)
                        .await?
                }
                Self::WebDav(client) => client.upload_file(local, &stage).await?,
                _ => unreachable!(),
            };
            ensure!(sent == metadata.len(), "remoteUploadChanged");
            let entries = tokio::time::timeout(Duration::from_secs(25), self.list(parent))
                .await
                .map_err(|_| anyhow!("remoteTimeout"))??;
            check_unused(name, &entries, insensitive)?;
            check_ftp_target(self, &target).await?;
            match self {
                Self::Ftp(client) => client.rename(&stage, &target).await,
                Self::Sftp(client) => client.rename(&stage, &target).await,
                Self::Smb(client) => client.rename(&stage, &target).await,
                Self::WebDav(client) => client.rename(&stage, &target).await,
                _ => unreachable!(),
            }?;
            Ok(sent)
        }
        .await;
        if result.is_err() {
            let _ = tokio::time::timeout(
                Duration::from_secs(12),
                self.remove_transfer_file(&stage, true),
            )
            .await;
        }
        result
    }

    async fn remove_transfer_file(&mut self, path: &str, reconnect: bool) -> Result<()> {
        match self {
            Self::Ftp(client) if reconnect => client.duplicate().await?.delete_file(path).await,
            Self::Ftp(client) => client.delete_file(path).await,
            Self::Sftp(client) => client.delete_file(path).await,
            Self::Smb(client) => client.delete_file(path).await,
            Self::WebDav(client) => client.delete(path).await,
            _ => unreachable!(),
        }
    }

    pub(crate) async fn download(
        &mut self,
        remote: &str,
        path: &Path,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<u64> {
        let text_path = path.to_str().ok_or_else(|| anyhow!("invalidPath"))?;
        let report = |read, total| {
            progress(read, total);
            ready(Ok(()))
        };
        match self {
            Self::Ftp(client) => {
                client
                    .download_file_resumable_with_progress(remote, text_path, 0, report)
                    .await
            }
            Self::Sftp(client) => {
                client
                    .download_file_with_progress(remote, text_path, report)
                    .await
            }
            Self::Smb(client) => {
                client
                    .download_file_with_progress(remote, text_path, report)
                    .await
            }
            Self::WebDav(client) => {
                client
                    .download_file_resumable_with_progress(remote, text_path, 0, report)
                    .await
            }
            Self::S3(client) => {
                client
                    .download(remote, path, |read, total| progress(read, total))
                    .await
            }
            Self::GoogleDrive(client) => {
                client
                    .download(remote, path, |read, total| progress(read, total))
                    .await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn streamed_download_requires_the_expected_byte_count() {
        let mut data = Vec::new();
        assert_eq!(
            stream_file(&mut &b"layer"[..], &mut data, Some(6), |_, _| {})
                .await
                .unwrap_err()
                .to_string(),
            "remoteDownloadIntegrity"
        );
        let mut data = Vec::new();
        assert_eq!(
            stream_file(&mut &b"layer"[..], &mut data, Some(5), |_, _| {})
                .await
                .unwrap(),
            5
        );
        assert_eq!(data, b"layer");
    }
}
