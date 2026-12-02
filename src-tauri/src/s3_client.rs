// Adapted from the FTP-client S3 connection and directory listing engine.
use crate::sftp_client::{FileEntry, FileEntryType};
use anyhow::{anyhow, ensure, Result};
use aws_credential_types::Credentials;
use aws_sdk_s3::{
    config::Region,
    error::ProvideErrorMetadata,
    primitives::{ByteStream, Length},
    types::EncodingType,
    types::{CompletedMultipartUpload, CompletedPart},
};
use openssl::sha::Sha256;
use percent_encoding::percent_decode_str;
use std::{collections::HashSet, path::Path};
use tokio::io::AsyncReadExt;

const MIN_MULTIPART_PART_SIZE: u64 = 8 * 1024 * 1024;
const MAX_MULTIPART_PART_SIZE: u64 = 5 * 1024 * 1024 * 1024;
const MAX_MULTIPART_PARTS: u64 = 10_000;

const MAX_LIST_ENTRIES: usize = 10_000;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct S3Config {
    region: String,
    bucket: String,
    endpoint: Option<String>,
    access_key_id: String,
    secret_access_key: String,
    session_token: Option<String>,
    force_path_style: bool,
}

impl S3Config {
    pub(crate) fn profile(&self, path: &str) -> crate::remote_store::ServerProfile {
        crate::remote_store::ServerProfile {
            protocol: "s3".into(),
            start_path: path.to_owned(),
            bucket: self.bucket.trim().to_owned(),
            region: self.region.trim().to_owned(),
            endpoint: self
                .endpoint
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .and_then(|value| url::Url::parse(value).ok())
                .map(|url| url.to_string()),
            force_path_style: self.force_path_style,
            ..Default::default()
        }
    }
}

pub(crate) fn validated_endpoint(endpoint: &str) -> Result<url::Url> {
    let parsed = url::Url::parse(endpoint).map_err(|_| anyhow!("remoteS3Endpoint"))?;
    ensure!(
        parsed.scheme() == "https"
            && parsed.host_str().is_some()
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.query().is_none()
            && parsed.fragment().is_none(),
        "remoteS3Endpoint"
    );
    Ok(parsed)
}

#[derive(Clone)]
pub struct S3Client {
    client: aws_sdk_s3::Client,
    bucket: String,
}

impl S3Client {
    pub fn new(config: S3Config) -> Result<Self> {
        let bucket = config.bucket.trim();
        let region = config.region.trim();
        let access_key = config.access_key_id.trim();
        ensure!(
            !bucket.is_empty()
                && !region.is_empty()
                && !access_key.is_empty()
                && !config.secret_access_key.is_empty(),
            "remoteS3CredentialsRequired"
        );
        // Use only the credentials supplied for this session.
        let credentials = Credentials::new(
            access_key,
            config.secret_access_key,
            config
                .session_token
                .filter(|value| !value.trim().is_empty()),
            None,
            "layer-server",
        );
        let mut builder = aws_sdk_s3::config::Builder::new()
            .behavior_version_latest()
            .region(Region::new(region.to_owned()))
            .credentials_provider(credentials)
            .force_path_style(config.force_path_style);
        if let Some(endpoint) = config
            .endpoint
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            builder = builder.endpoint_url(validated_endpoint(endpoint)?.as_str());
        }
        Ok(Self {
            client: aws_sdk_s3::Client::from_conf(builder.build()),
            bucket: bucket.to_owned(),
        })
    }

    pub fn bucket(&self) -> &str {
        &self.bucket
    }

    // A zero-byte marker gives empty folders a persistent S3 prefix.
    pub(crate) async fn create_directory(&self, path: &str, owner: &str) -> Result<()> {
        let key = format!("{}/", path.strip_prefix('/').unwrap_or(path));
        self.client
            .put_object()
            .bucket(&self.bucket)
            .key(key)
            .if_none_match("*")
            .metadata("layer-transfer", owner)
            .body(ByteStream::from_static(&[]))
            .send()
            .await
            .map_err(|error| {
                write_error(
                    error
                        .as_service_error()
                        .and_then(ProvideErrorMetadata::code),
                )
            })?;
        Ok(())
    }

    pub(crate) async fn owns_directory(&self, path: &str, owner: &str) -> Result<bool> {
        let key = format!("{}/", path.strip_prefix('/').unwrap_or(path));
        let result = self
            .client
            .head_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await;
        Ok(result
            .ok()
            .and_then(|response| {
                response
                    .metadata()
                    .and_then(|map| map.get("layer-transfer").cloned())
            })
            .is_some_and(|marker| marker == owner))
    }

    pub(crate) async fn owns_file(&self, key: &str, owner: &str, size: u64) -> Result<bool> {
        let result = self
            .client
            .head_object()
            .bucket(&self.bucket)
            .key(key.strip_prefix('/').unwrap_or(key))
            .send()
            .await;
        Ok(result.ok().is_some_and(|response| {
            response
                .content_length()
                .and_then(|length| u64::try_from(length).ok())
                == Some(size)
                && response
                    .metadata()
                    .and_then(|map| map.get("layer-transfer"))
                    .is_some_and(|marker| marker == owner)
        }))
    }

    // Stream the source in bounded multipart ranges, as in FTP-client.
    pub async fn upload(
        &self,
        source: &Path,
        key: &str,
        owner: &str,
        previous_upload: Option<&str>,
        mut on_multipart: impl FnMut(&str) -> Result<()>,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<u64> {
        let key = key.strip_prefix('/').unwrap_or(key);
        if let Some(id) = previous_upload {
            self.abort_upload(key, id).await?;
        }
        let metadata = tokio::fs::metadata(source).await?;
        let total = metadata.len();
        let checksum = sha256_file(source).await?;
        if total == 0 {
            self.client
                .put_object()
                .bucket(&self.bucket)
                .key(key)
                .metadata("harbor-sha256", &checksum)
                .metadata("layer-transfer", owner)
                .if_none_match("*")
                .body(ByteStream::from_static(&[]))
                .send()
                .await
                .map_err(|error| {
                    write_error(
                        error
                            .as_service_error()
                            .and_then(ProvideErrorMetadata::code),
                    )
                })?;
            return Ok(0);
        }
        let part_size = multipart_part_size(total)?;
        let upload = self
            .client
            .create_multipart_upload()
            .bucket(&self.bucket)
            .key(key)
            .metadata("harbor-sha256", &checksum)
            .metadata("layer-transfer", owner)
            .send()
            .await
            .map_err(|_| anyhow!("remoteUploadFailed"))?;
        let id = upload
            .upload_id()
            .ok_or_else(|| anyhow!("remoteUploadFailed"))?;

        let result = async {
            on_multipart(id)?;
            let mut parts = Vec::new();
            let mut sent = 0;
            while sent < total {
                let length = part_size.min(total - sent);
                let body = ByteStream::read_from()
                    .path(source)
                    .offset(sent)
                    .length(Length::Exact(length))
                    .buffer_size(64 * 1024)
                    .build()
                    .await?;
                let number = parts.len() as i32 + 1;
                let part = self
                    .client
                    .upload_part()
                    .bucket(&self.bucket)
                    .key(key)
                    .upload_id(id)
                    .part_number(number)
                    .body(body)
                    .send()
                    .await
                    .map_err(|_| anyhow!("remoteUploadFailed"))?;
                let tag = part.e_tag().ok_or_else(|| anyhow!("remoteUploadFailed"))?;
                parts.push(
                    CompletedPart::builder()
                        .part_number(number)
                        .e_tag(tag)
                        .build(),
                );
                sent += length;
                progress(sent, total);
            }
            ensure!(
                sha256_file(source).await? == checksum,
                "remoteUploadChanged"
            );
            self.client
                .complete_multipart_upload()
                .bucket(&self.bucket)
                .key(key)
                .upload_id(id)
                .if_none_match("*")
                .multipart_upload(
                    CompletedMultipartUpload::builder()
                        .set_parts(Some(parts))
                        .build(),
                )
                .send()
                .await
                .map_err(|error| {
                    write_error(
                        error
                            .as_service_error()
                            .and_then(ProvideErrorMetadata::code),
                    )
                })?;
            Ok(sent)
        }
        .await;
        if result.is_err() {
            let _ = self.abort_upload(key, id).await;
        }
        result
    }

    async fn abort_upload(&self, key: &str, id: &str) -> Result<()> {
        let request = self
            .client
            .abort_multipart_upload()
            .bucket(&self.bucket)
            .key(key)
            .upload_id(id);
        let response = tokio::time::timeout(std::time::Duration::from_secs(10), request.send())
            .await
            .map_err(|_| anyhow!("remoteS3AbortPending"))?;
        match response {
            Ok(_) => Ok(()),
            Err(error)
                if error
                    .as_service_error()
                    .and_then(ProvideErrorMetadata::code)
                    == Some("NoSuchUpload") =>
            {
                Ok(())
            }
            Err(_) => Err(anyhow!("remoteS3AbortPending")),
        }
    }

    pub async fn download(
        &self,
        key: &str,
        target: &Path,
        progress: impl FnMut(u64, u64),
    ) -> Result<u64> {
        let output = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(key.strip_prefix('/').unwrap_or(key))
            .send()
            .await
            .map_err(|_| anyhow!("remoteDownloadFailed"))?;
        let total = output
            .content_length()
            .and_then(|value| u64::try_from(value).ok());
        let checksum = output
            .metadata()
            .and_then(|metadata| metadata.get("harbor-sha256"))
            .cloned();
        let mut body = output.body.into_async_read();
        let mut file = tokio::fs::File::create(target).await?;
        let written =
            crate::remote_transfer::stream_file(&mut body, &mut file, total, progress).await?;
        if let Some(expected) = checksum {
            ensure!(
                sha256_file(target).await? == expected,
                "remoteDownloadIntegrity"
            );
        }
        Ok(written)
    }

    pub async fn list_dir(&self, path: &str) -> Result<Vec<FileEntry>> {
        let path = path.strip_prefix('/').unwrap_or(path);
        let prefix = if path.is_empty() {
            String::new()
        } else {
            format!("{path}/")
        };
        let mut previous_token: Option<String> = None;
        let mut entries = Vec::new();
        let mut folder_names = HashSet::new();
        let mut file_names = HashSet::new();

        loop {
            let output = self
                .client
                .list_objects_v2()
                .bucket(&self.bucket)
                .prefix(&prefix)
                .delimiter("/")
                .encoding_type(EncodingType::Url)
                .set_continuation_token(previous_token.clone())
                .send()
                .await
                .map_err(|error| {
                    let code = error
                        .as_service_error()
                        .and_then(ProvideErrorMetadata::code);
                    anyhow!(match code {
                        Some(
                            "AccessDenied"
                            | "InvalidAccessKeyId"
                            | "InvalidToken"
                            | "ExpiredToken"
                            | "SignatureDoesNotMatch",
                        ) => "remoteS3AccessDenied",
                        Some("NoSuchBucket") => "remoteS3BucketMissing",
                        Some("AuthorizationHeaderMalformed" | "PermanentRedirect") =>
                            "remoteS3RegionMismatch",
                        _ => "remoteS3ListFailed",
                    })
                })?;
            let encoded = output.encoding_type() == Some(&EncodingType::Url);
            let decode_name = |value: &str| {
                if encoded {
                    percent_decode_str(value)
                        .decode_utf8()
                        .map(|value| value.into_owned())
                        .map_err(|_| anyhow!("remoteS3ListFailed"))
                } else {
                    Ok(value.to_owned())
                }
            };

            for common in output.common_prefixes() {
                let Some(value) = common.prefix() else {
                    continue;
                };
                let value = decode_name(value)?;
                let Some(name) = value
                    .strip_prefix(&prefix)
                    .and_then(|value| value.strip_suffix('/'))
                else {
                    continue;
                };
                if name.is_empty() || name.contains('/') || !folder_names.insert(name.to_owned()) {
                    continue;
                }
                entries.push(FileEntry {
                    name: name.to_string(),
                    path_component: None,
                    download_name: None,
                    size: 0,
                    modified: None,
                    permissions: None,
                    file_type: FileEntryType::Directory,
                    owner: None,
                    group: None,
                });
            }

            for object in output.contents() {
                let Some(key) = object.key() else { continue };
                let key = decode_name(key)?;
                let Some(name) = key.strip_prefix(&prefix) else {
                    continue;
                };
                if name.is_empty() || name.contains('/') || !file_names.insert(name.to_owned()) {
                    continue;
                }
                entries.push(FileEntry {
                    name: name.to_string(),
                    path_component: None,
                    download_name: None,
                    size: object.size().unwrap_or_default().max(0) as u64,
                    modified: object.last_modified().map(|value| value.secs().to_string()),
                    permissions: None,
                    file_type: FileEntryType::File,
                    owner: None,
                    group: None,
                });
            }

            ensure!(entries.len() <= MAX_LIST_ENTRIES, "remoteS3ListLimit");
            if !output.is_truncated().unwrap_or_default() {
                return Ok(entries);
            }
            let next = output
                .next_continuation_token()
                .filter(|token| !token.is_empty());
            ensure!(
                next.is_some() && next != previous_token.as_deref(),
                "remoteS3ListFailed"
            );
            previous_token = next.map(str::to_owned);
        }
    }
}

fn write_error(code: Option<&str>) -> anyhow::Error {
    anyhow!(match code {
        Some("PreconditionFailed" | "ConditionalRequestConflict") => "remoteTransferExists",
        Some("AccessDenied") => "remoteS3AccessDenied",
        _ => "remoteUploadFailed",
    })
}

async fn sha256_file(path: &Path) -> Result<String> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(hasher
        .finish()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn multipart_part_size(total: u64) -> Result<u64> {
    let required = total.div_ceil(MAX_MULTIPART_PARTS);
    let mebibyte = 1024 * 1024;
    let aligned = required.div_ceil(mebibyte) * mebibyte;
    let part_size = aligned.max(MIN_MULTIPART_PART_SIZE);
    if part_size > MAX_MULTIPART_PART_SIZE {
        return Err(anyhow!(
            "The file exceeds the S3 multipart object-size limit."
        ));
    }
    Ok(part_size)
}
