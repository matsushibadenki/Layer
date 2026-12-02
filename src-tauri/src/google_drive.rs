// OAuth and Drive navigation adapted from FTP-client's Google Drive engine.
use crate::sftp_client::{FileEntry, FileEntryType};
use anyhow::{anyhow, bail, ensure, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use futures_util::TryStreamExt;
use reqwest::{Client, RequestBuilder, Response, StatusCode, Url};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    io::Read,
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Mutex,
};

const DRIVE_API: &str = "https://www.googleapis.com/drive/v3";
const TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
const AUTHORIZATION_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const USERINFO_ENDPOINT: &str = "https://openidconnect.googleapis.com/v1/userinfo";
const DRIVE_UPLOAD_API: &str = "https://www.googleapis.com/upload/drive/v3";
const DRIVE_WRITE_SCOPE: &str = "https://www.googleapis.com/auth/drive";
const RESUMABLE_CHUNK_SIZE: usize = 8 * 1024 * 1024;
const DRIVE_SCOPE: &str = "https://www.googleapis.com/auth/drive.readonly";
const DRIVE_PATH_PREFIX: &str = "~gdrive~";
const FOLDER_MIME: &str = "application/vnd.google-apps.folder";
const MAX_LIST_ENTRIES: usize = 100_000;
const MAX_PAGES: usize = 1_000;

#[derive(Default)]
pub struct GoogleState {
    settings: Mutex<Session>,
    pub(crate) flow: Mutex<()>,
}

#[derive(Default)]
struct Session {
    credentials: Option<Arc<GoogleInstalledCredentials>>,
    account: Option<Arc<Account>>,
}

#[derive(Deserialize)]
struct GoogleCredentialsFile {
    installed: GoogleInstalledCredentials,
}

#[derive(Deserialize)]
pub(crate) struct GoogleInstalledCredentials {
    client_id: String,
    client_secret: String,
}

struct Account {
    credentials: Arc<GoogleInstalledCredentials>,
    http: Client,
    write_access: bool,
    identity: String,
    email: Option<String>,
    authorization: Mutex<Authorization>,
}

struct Authorization {
    access_token: String,
    refresh_token: String,
    expires_at: u64,
}

#[derive(Serialize)]
pub struct GoogleStatus {
    configured: bool,
    authorized: bool,
    write_access: bool,
    email: Option<String>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: Option<u64>,
    refresh_token: Option<String>,
    scope: Option<String>,
}

#[derive(Deserialize)]
struct UserInfo {
    sub: Option<String>,
    email: Option<String>,
}

impl GoogleState {
    pub async fn status(&self) -> GoogleStatus {
        let settings = self.settings.lock().await;
        GoogleStatus {
            configured: settings.credentials.is_some(),
            authorized: settings.account.is_some(),
            write_access: settings
                .account
                .as_ref()
                .is_some_and(|account| account.write_access),
            email: settings
                .account
                .as_ref()
                .and_then(|account| account.email.clone()),
        }
    }

    pub async fn import(&self, credentials: GoogleInstalledCredentials) {
        let mut settings = self.settings.lock().await;
        settings.credentials = Some(Arc::new(credentials));
        settings.account = None;
    }

    pub async fn authorize(&self, allow_upload: bool) -> Result<()> {
        let creds = self
            .settings
            .lock()
            .await
            .credentials
            .clone()
            .ok_or_else(|| anyhow!("googleCredentials"))?;
        let account = authorize(creds, allow_upload).await?;
        self.settings.lock().await.account = Some(Arc::new(account));
        Ok(())
    }

    pub async fn client(&self) -> Result<GoogleDriveClient> {
        let account = self
            .settings
            .lock()
            .await
            .account
            .clone()
            .ok_or_else(|| anyhow!("googleSignInRequired"))?;
        Ok(GoogleDriveClient { account })
    }

    pub async fn disconnect(&self) {
        self.settings.lock().await.account = None;
    }
}

pub(crate) fn import_client_credentials(path: &Path) -> Result<GoogleInstalledCredentials> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|_| anyhow!("googleCredentials"))?
        .take(65_537)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow!("googleCredentials"))?;
    parse_client_credentials(&bytes)
}

fn parse_client_credentials(bytes: &[u8]) -> Result<GoogleInstalledCredentials> {
    ensure!(bytes.len() <= 65_536, "googleCredentials");
    let mut file: GoogleCredentialsFile =
        serde_json::from_slice(bytes).map_err(|_| anyhow!("googleCredentials"))?;
    file.installed.client_id = file.installed.client_id.trim().to_owned();
    file.installed.client_secret = file.installed.client_secret.trim().to_owned();
    let stem = file
        .installed
        .client_id
        .strip_suffix(".apps.googleusercontent.com");
    ensure!(
        file.installed.client_id.len() <= 512
            && stem.is_some_and(|id| !id.is_empty()
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'))
            && (1..=512).contains(&file.installed.client_secret.len()),
        "googleCredentials"
    );
    Ok(file.installed)
}

async fn authorize(
    credentials: Arc<GoogleInstalledCredentials>,
    allow_upload: bool,
) -> Result<Account> {
    let drive_scope = if allow_upload {
        DRIVE_WRITE_SCOPE
    } else {
        DRIVE_SCOPE
    };
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|_| anyhow!("googleAuth"))?;
    let port = listener
        .local_addr()
        .map_err(|_| anyhow!("googleAuth"))?
        .port();
    let redirect = format!("http://127.0.0.1:{port}/oauth/google");
    let verifier = random_token()?;
    let state = random_token()?;
    let challenge = URL_SAFE_NO_PAD.encode(openssl::sha::sha256(verifier.as_bytes()));
    let mut url = Url::parse(AUTHORIZATION_ENDPOINT)?;
    url.query_pairs_mut().extend_pairs([
        ("client_id", credentials.client_id.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("response_type", "code"),
        ("scope", &format!("openid email {drive_scope}")),
        ("access_type", "offline"),
        ("prompt", "consent"),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("state", state.as_str()),
    ]);
    open::that_detached(url.as_str()).map_err(|_| anyhow!("googleBrowser"))?;
    let code = tokio::time::timeout(
        Duration::from_secs(300),
        callback(listener, &redirect, &state),
    )
    .await
    .map_err(|_| anyhow!("googleTimeout"))??;
    let http = Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .user_agent("Layer/Google-Drive")
        .build()?;
    let token = exchange(
        &http,
        &credentials,
        &[
            ("code", &code),
            ("code_verifier", &verifier),
            ("grant_type", "authorization_code"),
            ("redirect_uri", &redirect),
        ],
    )
    .await?;
    ensure!(
        token.scope.as_deref().is_none_or(|scope| scope
            .split_ascii_whitespace()
            .any(|value| value == drive_scope)),
        "googleDenied"
    );
    let refresh_token = token
        .refresh_token
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("googleAuth"))?;
    let user = match http
        .get(USERINFO_ENDPOINT)
        .bearer_auth(&token.access_token)
        .send()
        .await
    {
        Ok(response) if response.status().is_success() => response.json::<UserInfo>().await.ok(),
        _ => None,
    };
    Ok(Account {
        credentials,
        http,
        write_access: allow_upload,
        identity: user
            .as_ref()
            .and_then(|user| user.sub.clone().or_else(|| user.email.clone()))
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        email: user.and_then(|user| user.email),
        authorization: Mutex::new(Authorization {
            access_token: token.access_token,
            refresh_token,
            expires_at: unix_time().saturating_add(token.expires_in.unwrap_or(3600)),
        }),
    })
}

async fn exchange(
    http: &Client,
    credentials: &GoogleInstalledCredentials,
    fields: &[(&str, &str)],
) -> Result<TokenResponse> {
    let mut fields = fields.to_vec();
    fields.extend([
        ("client_id", credentials.client_id.as_str()),
        ("client_secret", credentials.client_secret.as_str()),
    ]);
    let response = http
        .post(TOKEN_ENDPOINT)
        .form(&fields)
        .send()
        .await
        .map_err(|_| anyhow!("googleDriveApi"))?;
    ensure!(response.status().is_success(), "googleAuth");
    let token: TokenResponse = response.json().await.map_err(|_| anyhow!("googleAuth"))?;
    ensure!(!token.access_token.is_empty(), "googleAuth");
    Ok(token)
}

fn callback_code(redirect: &str, line: &str, state: &str) -> Option<Result<String>> {
    let mut fields = line.split_ascii_whitespace();
    if fields.next()? != "GET" {
        return None;
    }
    let query = fields.next()?.strip_prefix("/oauth/google?")?;
    let url = Url::parse(&format!("{redirect}?{query}")).ok()?;
    let mut received = std::collections::HashMap::new();
    for (key, value) in url.query_pairs() {
        if received
            .insert(key.into_owned(), value.into_owned())
            .is_some()
        {
            return None;
        }
    }
    if received.get("state")?.as_str() != state {
        return None;
    }
    if received.contains_key("error") {
        return Some(Err(anyhow!("googleDenied")));
    }
    received
        .remove("code")
        .filter(|code| !code.is_empty())
        .map(Ok)
}

async fn callback(listener: TcpListener, redirect: &str, state: &str) -> Result<String> {
    loop {
        let (mut socket, _) = listener.accept().await.map_err(|_| anyhow!("googleAuth"))?;
        let line = tokio::time::timeout(Duration::from_secs(2), async {
            let mut input = Vec::new();
            let mut buffer = [0; 1024];
            while input.len() < 8192 {
                let received = socket.read(&mut buffer).await.ok()?;
                if received == 0 {
                    return None;
                }
                input.extend_from_slice(&buffer[..received]);
                if let Some(end) = input.windows(2).position(|part| part == b"\r\n") {
                    return String::from_utf8(input[..end].to_vec()).ok();
                }
            }
            None
        })
        .await
        .ok()
        .flatten();
        let result = line.and_then(|line| callback_code(redirect, &line, state));
        let response = if result.as_ref().is_some_and(Result::is_ok) {
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nReturn to Layer. / Layer に戻ってください。 / 请返回 Layer。"
        } else {
            "HTTP/1.1 400 Bad Request\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nSign-in was not completed. / 認証は完了しませんでした。 / 登录未完成。"
        };
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            socket.write_all(response.as_bytes()),
        )
        .await;
        if let Some(result) = result {
            return result;
        }
    }
}

fn random_token() -> Result<String> {
    let mut bytes = [0; 48];
    openssl::rand::rand_bytes(&mut bytes).map_err(|_| anyhow!("googleAuth"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Account {
    async fn access_token(&self) -> Result<String> {
        let mut authorization = self.authorization.lock().await;
        if authorization.expires_at <= unix_time().saturating_add(60) {
            let token = exchange(
                &self.http,
                &self.credentials,
                &[
                    ("refresh_token", &authorization.refresh_token),
                    ("grant_type", "refresh_token"),
                ],
            )
            .await?;
            authorization.access_token = token.access_token;
            if let Some(refresh) = token.refresh_token.filter(|value| !value.is_empty()) {
                authorization.refresh_token = refresh;
            }
            authorization.expires_at = unix_time().saturating_add(token.expires_in.unwrap_or(3600));
        }
        Ok(authorization.access_token.clone())
    }
}

#[derive(Clone)]
pub struct GoogleDriveClient {
    account: Arc<Account>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriveFile {
    id: String,
    name: String,
    mime_type: String,
    size: Option<String>,
    modified_time: Option<String>,
    #[serde(default)]
    trashed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriveFileList {
    #[serde(default)]
    files: Vec<DriveFile>,
    next_page_token: Option<String>,
    #[serde(default)]
    incomplete_search: bool,
}

#[derive(Deserialize)]
struct SharedDrive {
    id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SharedDriveList {
    #[serde(default)]
    drives: Vec<SharedDrive>,
    next_page_token: Option<String>,
}

impl GoogleDriveClient {
    pub(crate) fn identity(&self) -> String {
        self.account.identity.clone()
    }

    pub(crate) fn email(&self) -> Option<&str> {
        self.account.email.as_deref()
    }

    pub(crate) async fn resolve_bookmark_path(&self, path: &str) -> Result<String> {
        let mut segments = path.split('/').filter(|segment| !segment.is_empty());
        let Some(root) = segments.next() else {
            return Ok("/".to_owned());
        };
        let mut resolved = format!("/{root}");
        for part in segments {
            resolved.push('/');
            if drive_file_id_from_component(part).is_some() {
                resolved.push_str(part);
            } else if let Some((name, id)) = part
                .rsplit_once('\u{1f}')
                .filter(|(_, id)| valid_file_id(id))
            {
                resolved.push_str(&encode_drive_path_component(name, id));
            } else {
                resolved.pop();
                let entries = self.list_dir(&resolved).await?;
                let mut matches = entries.iter().filter(|entry| {
                    entry.file_type == FileEntryType::Directory && entry.name == part
                });
                let component = matches
                    .next()
                    .and_then(|entry| entry.path_component.as_deref())
                    .ok_or_else(|| anyhow!("pathMissing"))?;
                ensure!(matches.next().is_none(), "remoteBookmarkDriveAmbiguous");
                resolved.push('/');
                resolved.push_str(component);
            }
        }
        Ok(resolved)
    }

    pub(crate) async fn find_transfer_item(
        &self,
        parent: &str,
        name: &str,
        owner: &str,
        directory: bool,
    ) -> Result<Option<FileEntry>> {
        let parent_id = upload_parent(parent).ok_or_else(|| anyhow!("invalidPath"))?;
        let name_query = name.replace('\\', "\\\\").replace('\'', "\\'");
        let mime = if directory {
            "mimeType ="
        } else {
            "mimeType !="
        };
        let query = format!("'{parent_id}' in parents and trashed = false and name = '{name_query}' and {mime} '{FOLDER_MIME}' and appProperties has {{ key='layerTransfer' and value='{owner}' }}");
        let result = self.list_files(&query, None).await?;
        if result.len() > 1 {
            bail!("remoteTransferExists");
        }
        Ok(result.into_iter().next())
    }

    pub(crate) async fn create_directory(
        &self,
        parent: &str,
        name: &str,
        owner: &str,
    ) -> Result<String> {
        ensure!(self.can_upload(parent), "remoteDriveReadOnly");
        let parent_id = upload_parent(parent).ok_or_else(|| anyhow!("invalidPath"))?;
        let response = self
            .account
            .http
            .post(format!("{DRIVE_API}/files"))
            .bearer_auth(self.account.access_token().await?)
            .query(&[
                ("supportsAllDrives", "true"),
                ("fields", "id,name,mimeType"),
            ])
            .json(
                &serde_json::json!({ "name": name, "mimeType": FOLDER_MIME, "parents": [parent_id],
                    "appProperties": { "layerTransfer": owner } }),
            )
            .send()
            .await
            .map_err(|_| anyhow!("remoteUploadFailed"))?;
        ensure!(response.status().is_success(), "remoteUploadFailed");
        let created: DriveFile = response
            .json()
            .await
            .map_err(|_| anyhow!("remoteUploadFailed"))?;
        ensure!(
            valid_file_id(&created.id) && created.mime_type == FOLDER_MIME && created.name == name,
            "remoteUploadFailed"
        );
        Ok(encode_drive_path_component(&created.name, &created.id))
    }

    pub fn can_upload(&self, path: &str) -> bool {
        self.account.write_access && upload_parent(path).is_some()
    }

    // The resumable create flow comes from FTP-client. Only files.create is used
    // so a transfer cannot update an existing Drive item.
    pub async fn upload(
        &self,
        source: &Path,
        path: &str,
        name: &str,
        owner: &str,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<u64> {
        ensure!(self.account.write_access, "remoteDriveReadOnly");
        let parent = upload_parent(path).ok_or_else(|| anyhow!("invalidPath"))?;
        let mut file = tokio::fs::File::open(source).await?;
        let total = file.metadata().await?.len();
        let http = &self.account.http;
        let response = http
            .post(format!("{DRIVE_UPLOAD_API}/files"))
            .bearer_auth(self.account.access_token().await?)
            .query(&[("uploadType", "resumable"), ("supportsAllDrives", "true")])
            .header("X-Upload-Content-Type", "application/octet-stream")
            .header("X-Upload-Content-Length", total)
            .json(&serde_json::json!({ "name": name, "parents": [parent], "appProperties": { "layerTransfer": owner } }))
            .send()
            .await
            .map_err(|_| anyhow!("remoteUploadFailed"))?;
        ensure!(response.status().is_success(), "remoteUploadFailed");
        let upload_url = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|header| header.to_str().ok())
            .and_then(|value| Url::parse(value).ok())
            .filter(|url| {
                url.scheme() == "https"
                    && matches!(
                        url.host_str(),
                        Some("www.googleapis.com" | "upload.googleapis.com")
                    )
                    && url.port().is_none()
                    && url.username().is_empty()
                    && url.password().is_none()
            })
            .ok_or_else(|| anyhow!("remoteUploadFailed"))?;
        let result = async {
            if total == 0 {
                let response = http
                    .put(upload_url.clone())
                    .header(reqwest::header::CONTENT_LENGTH, 0)
                    .body(Vec::new())
                    .send()
                    .await
                    .map_err(|_| anyhow!("remoteUploadFailed"))?;
                ensure!(response.status().is_success(), "remoteUploadFailed");
                return Ok(0);
            }
            let mut sent = 0;
            while sent < total {
                let length = (total - sent).min(RESUMABLE_CHUNK_SIZE as u64) as usize;
                let mut chunk = vec![0; length];
                file.read_exact(&mut chunk).await?;
                let end = sent + length as u64 - 1;
                let response = http
                    .put(upload_url.clone())
                    .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                    .header(reqwest::header::CONTENT_LENGTH, length)
                    .header(
                        reqwest::header::CONTENT_RANGE,
                        format!("bytes {sent}-{end}/{total}"),
                    )
                    .body(chunk)
                    .send()
                    .await
                    .map_err(|_| anyhow!("remoteUploadFailed"))?;
                if end + 1 == total {
                    ensure!(response.status().is_success(), "remoteUploadFailed");
                } else {
                    ensure!(
                        response.status() == StatusCode::PERMANENT_REDIRECT,
                        "remoteUploadFailed"
                    );
                    ensure!(
                        response
                            .headers()
                            .get(reqwest::header::RANGE)
                            .and_then(|value| value.to_str().ok())
                            .and_then(|value| value.strip_prefix("bytes=0-"))
                            .and_then(|value| value.parse::<u64>().ok())
                            == Some(end),
                        "remoteUploadFailed"
                    );
                }
                sent = end + 1;
                progress(sent, total);
            }
            Ok(sent)
        }
        .await;
        if result.is_err() {
            // Cancel the resumable session, without deleting any Drive file.
            let _ =
                tokio::time::timeout(Duration::from_secs(8), http.delete(upload_url).send()).await;
        }
        result
    }

    pub async fn download(
        &self,
        remote: &str,
        target: &Path,
        progress: impl FnMut(u64, u64),
    ) -> Result<u64> {
        let id = remote
            .rsplit('/')
            .next()
            .and_then(drive_file_id_from_component)
            .ok_or_else(|| anyhow!("invalidPath"))?;
        let file_url = format!("{DRIVE_API}/files/{id}");
        let token = self.account.access_token().await?;
        let file: DriveFile = read_page(
            self.account
                .http
                .get(&file_url)
                .bearer_auth(&token)
                .query(&[
                    ("fields", "id,name,mimeType,size,trashed"),
                    ("supportsAllDrives", "true"),
                ]),
        )
        .await?;
        ensure!(
            !file.trashed && file.mime_type != FOLDER_MIME,
            "remoteDownloadMissing"
        );
        let request = if let Some((mime, _)) = export_format(&file.mime_type) {
            self.account
                .http
                .get(format!("{file_url}/export"))
                .query(&[("mimeType", mime)])
        } else {
            ensure!(
                !file.mime_type.starts_with("application/vnd.google-apps."),
                "remoteDriveExportUnavailable"
            );
            self.account
                .http
                .get(file_url)
                .query(&[("alt", "media"), ("supportsAllDrives", "true")])
        };
        let response = send_with_retry(request.bearer_auth(token)).await?;
        ensure!(response.status().is_success(), "remoteDownloadFailed");
        let total = response.content_length();
        let mut body = tokio_util::io::StreamReader::new(
            response.bytes_stream().map_err(std::io::Error::other),
        );
        let mut file = tokio::fs::File::create(target).await?;
        crate::remote_transfer::stream_file(&mut body, &mut file, total, progress).await
    }

    pub async fn list_dir(&self, path: &str) -> Result<Vec<FileEntry>> {
        let parts: Vec<_> = path
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        match parts.as_slice() {
            [] => Ok(["my-drive", "shared-with-me", "shared-drives"]
                .into_iter()
                .map(|key| directory(key.to_owned(), key.to_owned()))
                .collect()),
            ["shared-drives"] => self.list_shared_drives().await,
            _ => {
                let (query, shared_drive) = listing_query(&parts)?;
                self.list_files(&query, shared_drive).await
            }
        }
    }

    async fn list_files(&self, query: &str, shared_drive: Option<&str>) -> Result<Vec<FileEntry>> {
        let mut entries = Vec::new();
        let mut page_token = None;
        let mut seen_pages = HashSet::new();
        loop {
            let mut request = self
                .account
                .http
                .get(format!("{DRIVE_API}/files"))
                .bearer_auth(self.account.access_token().await?)
                .query(&[
                    ("q", query),
                    ("spaces", "drive"),
                    ("pageSize", "1000"),
                    (
                        "fields",
                        "nextPageToken,incompleteSearch,files(id,name,mimeType,size,modifiedTime)",
                    ),
                    ("supportsAllDrives", "true"),
                    ("includeItemsFromAllDrives", "true"),
                ]);
            if let Some(token) = page_token.as_ref() {
                request = request.query(&[("pageToken", token)]);
            }
            if let Some(drive_id) = shared_drive {
                request = request.query(&[("corpora", "drive"), ("driveId", drive_id)]);
            }
            let page: DriveFileList = read_page(request).await?;
            ensure!(!page.incomplete_search, "googleDriveApi");
            for file in page.files {
                if !valid_file_id(&file.id) {
                    continue;
                }
                let mut entry = directory(
                    file.name.clone(),
                    encode_drive_path_component(&file.name, &file.id),
                );
                entry.file_type = if file.mime_type == FOLDER_MIME {
                    FileEntryType::Directory
                } else {
                    FileEntryType::File
                };
                entry.size = file.size.and_then(|value| value.parse().ok()).unwrap_or(0);
                if let Some((_, extension)) = export_format(&file.mime_type) {
                    entry.download_name = Some(format!("{}.{extension}", file.name));
                }
                entry.modified = file.modified_time;
                entries.push(entry);
            }
            page_token = next_page(page.next_page_token, &mut seen_pages, entries.len())?;
            if page_token.is_none() {
                return Ok(entries);
            }
        }
    }

    async fn list_shared_drives(&self) -> Result<Vec<FileEntry>> {
        let mut drives = Vec::new();
        let mut page_token = None;
        let mut seen_pages = HashSet::new();
        loop {
            let mut request = self
                .account
                .http
                .get(format!("{DRIVE_API}/drives"))
                .bearer_auth(self.account.access_token().await?)
                .query(&[
                    ("pageSize", "100"),
                    ("fields", "nextPageToken,drives(id,name)"),
                ]);
            if let Some(token) = page_token.as_ref() {
                request = request.query(&[("pageToken", token)]);
            }
            let page: SharedDriveList = read_page(request).await?;
            drives.extend(
                page.drives
                    .into_iter()
                    .filter(|drive| valid_file_id(&drive.id))
                    .map(|drive| {
                        let component = encode_drive_path_component(&drive.name, &drive.id);
                        directory(drive.name, component)
                    }),
            );
            page_token = next_page(page.next_page_token, &mut seen_pages, drives.len())?;
            if page_token.is_none() {
                return Ok(drives);
            }
        }
    }
}

fn upload_parent(path: &str) -> Option<&str> {
    match path {
        "/my-drive" => Some("root"),
        _ => path
            .rsplit('/')
            .next()
            .and_then(drive_file_id_from_component),
    }
}

fn export_format(mime: &str) -> Option<(&'static str, &'static str)> {
    Some(match mime {
        "application/vnd.google-apps.document" => (
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "docx",
        ),
        "application/vnd.google-apps.spreadsheet" => (
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            "xlsx",
        ),
        "application/vnd.google-apps.presentation" => (
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            "pptx",
        ),
        "application/vnd.google-apps.drawing" => ("application/pdf", "pdf"),
        "application/vnd.google-apps.script" => ("application/vnd.google-apps.script+json", "json"),
        _ => return None,
    })
}

fn directory(name: String, component: String) -> FileEntry {
    FileEntry {
        name,
        path_component: Some(component),
        download_name: None,
        size: 0,
        modified: None,
        permissions: None,
        file_type: FileEntryType::Directory,
        owner: None,
        group: None,
    }
}

fn listing_query<'a>(parts: &[&'a str]) -> Result<(String, Option<&'a str>)> {
    let (root, folders) = parts.split_first().ok_or_else(|| anyhow!("invalidPath"))?;
    if *root == "shared-with-me" && folders.is_empty() {
        return Ok(("sharedWithMe = true and trashed = false".into(), None));
    }
    let shared_drive = match *root {
        "my-drive" | "shared-with-me" => None,
        "shared-drives" => Some(
            drive_file_id_from_component(folders.first().copied().unwrap_or_default())
                .ok_or_else(|| anyhow!("invalidPath"))?,
        ),
        _ => bail!("invalidPath"),
    };
    let mut parent = "root";
    for component in folders {
        parent = drive_file_id_from_component(component).ok_or_else(|| anyhow!("invalidPath"))?;
    }
    Ok((
        format!("'{parent}' in parents and trashed = false"),
        shared_drive,
    ))
}

async fn read_page<T: serde::de::DeserializeOwned>(request: RequestBuilder) -> Result<T> {
    let response = send_with_retry(request).await?;
    match response.status() {
        StatusCode::UNAUTHORIZED => bail!("googleAuth"),
        status if !status.is_success() => bail!("googleDriveApi"),
        _ => response.json().await.map_err(|_| anyhow!("googleDriveApi")),
    }
}

async fn send_with_retry(request: RequestBuilder) -> Result<Response> {
    for attempt in 0..3 {
        let response = request
            .try_clone()
            .ok_or_else(|| anyhow!("googleDriveApi"))?
            .send()
            .await
            .map_err(|_| anyhow!("googleDriveApi"))?;
        if attempt == 2
            || !(response.status() == StatusCode::TOO_MANY_REQUESTS
                || response.status().is_server_error())
        {
            return Ok(response);
        }
        tokio::time::sleep(Duration::from_millis(300 << attempt)).await;
    }
    unreachable!()
}

fn next_page(
    token: Option<String>,
    seen: &mut HashSet<String>,
    entries: usize,
) -> Result<Option<String>> {
    ensure!(entries <= MAX_LIST_ENTRIES, "googleTooMany");
    let token = token.filter(|token| !token.is_empty());
    if let Some(token) = &token {
        ensure!(
            seen.len() < MAX_PAGES && seen.insert(token.clone()),
            "googleTooMany"
        );
    }
    Ok(token)
}

fn valid_file_id(id: &str) -> bool {
    (1..=512).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

fn encode_drive_path_component(name: &str, file_id: &str) -> String {
    format!(
        "{DRIVE_PATH_PREFIX}{}~{file_id}",
        URL_SAFE_NO_PAD.encode(name.as_bytes())
    )
}

pub fn drive_file_id_from_component(component: &str) -> Option<&str> {
    component
        .strip_prefix(DRIVE_PATH_PREFIX)?
        .rsplit_once('~')
        .map(|(_, id)| id)
        .filter(|id| valid_file_id(id))
}

pub(crate) fn portable_bookmark_path(
    path: &str,
    kind: Option<&str>,
    id: Option<&str>,
) -> Result<String> {
    let scope = match kind.unwrap_or("myDrive") {
        "myDrive" => "/my-drive".to_owned(),
        "sharedWithMe" => "/shared-with-me".to_owned(),
        "sharedDrive" => {
            let id = id
                .filter(|id| valid_file_id(id))
                .ok_or_else(|| anyhow!("invalidPath"))?;
            format!("/shared-drives/{}", encode_drive_path_component(id, id))
        }
        _ => bail!("invalidPath"),
    };
    Ok(format!("{scope}{}", path.trim_end_matches('/')))
}

pub(crate) fn split_bookmark_path(path: &str) -> (String, Option<String>, Option<String>) {
    let path = path.trim_start_matches('/');
    let (root, tail) = path.split_once('/').unwrap_or((path, ""));
    let (tail, kind, id) = match root {
        "my-drive" => (tail, Some("myDrive"), None),
        "shared-with-me" => (tail, Some("sharedWithMe"), None),
        "shared-drives" => {
            let (drive, tail) = tail.split_once('/').unwrap_or((tail, ""));
            (
                tail,
                Some("sharedDrive"),
                drive_file_id_from_component(drive),
            )
        }
        _ => (path, None, None),
    };
    let kind = kind.filter(|kind| *kind != "sharedDrive" || id.is_some());
    (
        format!("/{tail}"),
        kind.map(str::to_owned),
        id.map(str::to_owned),
    )
}

pub fn display_path(path: &str) -> Vec<String> {
    path.split('/')
        .filter(|component| !component.is_empty())
        .map(|component| {
            let name = component
                .strip_prefix(DRIVE_PATH_PREFIX)
                .and_then(|payload| payload.rsplit_once('~'))
                .and_then(|(name, _)| URL_SAFE_NO_PAD.decode(name.as_bytes()).ok())
                .and_then(|name| String::from_utf8(name).ok());
            name.unwrap_or_else(|| component.to_owned())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_desktop_credentials_and_rejects_oversized_input() {
        let desktop = br#"{"installed":{"client_id":"test-id.apps.googleusercontent.com","client_secret":"fake-test"}}"#;
        assert!(parse_client_credentials(desktop).is_ok());
        assert!(parse_client_credentials(br#"{"web":{"client_id":"test-id.apps.googleusercontent.com","client_secret":"fake-test"}}"#).is_err());
        assert!(parse_client_credentials(&vec![0; 65_537]).is_err());
    }

    #[test]
    fn callback_ignores_wrong_state_path_and_duplicate_parameters() {
        let base = "http://127.0.0.1:1234/oauth/google";
        for message in [
            "GET /favicon.ico HTTP/1.1",
            "GET /oauth/google?state=wrong&code=test HTTP/1.1",
            "GET /oauth/google?state=right&code=first&code=second HTTP/1.1",
        ] {
            assert!(callback_code(base, message, "right").is_none());
        }
        let code = callback_code(
            base,
            "GET /oauth/google?state=right&code=test HTTP/1.1",
            "right",
        );
        assert_eq!(code.unwrap().unwrap(), "test");
        assert!(callback_code(
            base,
            "GET /oauth/google?state=right&error=access_denied HTTP/1.1",
            "right"
        )
        .unwrap()
        .is_err());
    }

    #[test]
    fn distinguishes_shared_drives_and_duplicate_file_names() {
        let folder = encode_drive_path_component("同名/a", "first");
        let other = encode_drive_path_component("同名/a", "second");
        let drive = encode_drive_path_component("共有", "shared-id");
        assert_ne!(folder, other);
        assert_eq!(
            display_path(&format!("/shared-drives/{drive}/{folder}")),
            ["shared-drives", "共有", "同名/a"]
        );
        assert_eq!(
            listing_query(&["shared-drives", &drive, &folder]).unwrap(),
            (
                "'first' in parents and trashed = false".into(),
                Some("shared-id")
            )
        );
        assert!(listing_query(&["my-drive", "~gdrive~YQ~'query"]).is_err());
    }

    #[test]
    fn pagination_stops_at_repeated_tokens() {
        let mut seen = HashSet::new();
        assert!(next_page(Some("page".into()), &mut seen, 2).is_ok());
        assert!(next_page(Some("page".into()), &mut seen, 3).is_err());
    }
}
