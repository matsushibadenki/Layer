use crate::{
    ftp_client::{FtpClient, FtpConfig},
    google_drive::{self, GoogleDriveClient, GoogleState, GoogleStatus},
    remote_store::ServerProfile,
    s3_client::{S3Client, S3Config},
    samba_client::{SambaClient, SambaConfig},
    sftp_client::{FileEntry, FileEntryType, SftpAuthMethod, SftpConfig, StandaloneSftpClient},
    ssh,
    webdav_client::{WebDavClient, WebDavConfig},
};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::{future::Future, time::Duration};
use tauri::{AppHandle, State, WebviewWindow};
use tokio::sync::Mutex;

pub(crate) enum Client {
    Ftp(Box<FtpClient>),
    Sftp(StandaloneSftpClient),
    S3(S3Client),
    Smb(Box<SambaClient>),
    WebDav(WebDavClient),
    GoogleDrive(GoogleDriveClient),
}

impl Client {
    async fn duplicate_for_transfer(&self) -> Result<Self> {
        Ok(match self {
            Self::Ftp(client) => Self::Ftp(Box::new(client.duplicate().await?)),
            Self::Sftp(client) => Self::Sftp(client.duplicate().await?),
            Self::Smb(client) => Self::Smb(Box::new(client.duplicate().await?)),
            Self::WebDav(client) => Self::WebDav(client.clone()),
            Self::S3(client) => Self::S3(client.clone()),
            Self::GoogleDrive(client) => Self::GoogleDrive(client.clone()),
        })
    }

    pub(crate) async fn list(&mut self, path: &str) -> Result<Vec<FileEntry>> {
        match self {
            Self::Ftp(client) => client.list_dir(path).await,
            Self::Sftp(client) => client.list_dir(path).await,
            Self::S3(client) => client.list_dir(path).await,
            Self::Smb(client) => client.list_dir(path).await,
            Self::WebDav(client) => client.list_dir(path).await,
            Self::GoogleDrive(client) => client.list_dir(path).await,
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Protocol {
    Ftp,
    Ftps,
    Sftp,
    #[serde(rename = "cloudFtp")]
    CloudFtp,
    Smb,
    Webdav,
}

impl Protocol {
    fn name(self) -> &'static str {
        match self {
            Self::Ftp => "ftp",
            Self::Ftps => "ftps",
            Self::Sftp => "sftp",
            Self::CloudFtp => "cloudFtp",
            Self::Smb => "smb",
            Self::Webdav => "webdav",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    protocol: Protocol,
    host: String,
    port: u16,
    username: String,
    password: String,
    fingerprint: Option<String>,
    key_path: Option<String>,
    share: String,
    domain: String,
    guest: bool,
    start_path: String,
    allow_plain: bool,
}

#[derive(Default)]
pub struct RemoteState {
    session: Mutex<Option<Session>>,
}

impl RemoteState {
    pub(crate) async fn profile(
        &self,
        session_id: &str,
    ) -> Result<(ServerProfile, String), String> {
        let state = self.session.lock().await;
        let session = state
            .as_ref()
            .filter(|session| session.id == session_id)
            .ok_or("remoteDisconnected")?;
        Ok((session.profile.clone(), session.server.clone()))
    }

    pub(crate) async fn active(&self) -> Option<(String, String)> {
        let state = self.session.lock().await;
        state
            .as_ref()
            .map(|session| (session.id.clone(), session.profile.identity()))
    }

    pub(crate) async fn refresh_after_upload(&self, session_id: &str) {
        let mut state = self.session.lock().await;
        if let Some(session) = state.as_mut().filter(|session| session.id == session_id) {
            if let Some(path) = session
                .last_listing
                .as_ref()
                .map(|listing| listing.path.clone())
            {
                let _ = listing(session, &path).await;
            }
        }
    }

    pub(crate) async fn transfer_client(&self, session_id: &str) -> Result<Client, String> {
        let session = self.session.lock().await;
        let session = session
            .as_ref()
            .filter(|value| value.id == session_id)
            .ok_or("remoteDisconnected")?;
        bounded(session.client.duplicate_for_transfer()).await
    }
}

struct Session {
    id: String,
    client: Client,
    profile: ServerProfile,
    server: String,
    last_listing: Option<Listing>,
}

fn install_session(app: &AppHandle, current: &mut Option<Session>, session: Session) {
    let id = session.id.clone();
    let key = session.profile.identity();
    *current = Some(session);
    crate::remote_jobs::schedule(app.clone(), id, key);
}

#[derive(Clone, Serialize)]
pub struct Listing {
    session_id: String,
    can_upload: bool,
    server: String,
    path: String,
    entries: Vec<FileEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    google_path: Option<Vec<String>>,
}

fn checked_host(host: &str, port: u16) -> Result<&str> {
    let host = host.trim();
    let address = host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'));
    let valid = address.map_or_else(
        || {
            !host.is_empty()
                && host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
        },
        |address| address.parse::<std::net::Ipv6Addr>().is_ok(),
    );
    ensure!(port != 0 && valid, "remoteInvalidHost");
    Ok(host)
}

async fn bounded<T>(future: impl Future<Output = Result<T>>) -> Result<T, String> {
    tokio::time::timeout(Duration::from_secs(25), future)
        .await
        .map_err(|_| "remoteTimeout".to_string())?
        .map_err(|error| error.to_string())
}

pub(crate) fn checked_path(path: &str) -> Result<&str, String> {
    if !path.starts_with('/')
        || path.contains(['\\', '\0', '\r', '\n'])
        || path.split('/').any(|part| part == "." || part == "..")
    {
        return Err("invalidPath".into());
    }
    let normalized = path.trim_end_matches('/');
    Ok(if normalized.is_empty() {
        "/"
    } else {
        normalized
    })
}

async fn listing(session: &mut Session, path: &str) -> Result<Listing, String> {
    let mut entries = bounded(session.client.list(path)).await?;
    entries.retain(|entry| !entry.name.is_empty() && !matches!(entry.name.as_str(), "." | ".."));
    entries.sort_by_cached_key(|entry| {
        (
            entry.file_type != FileEntryType::Directory,
            entry.name.to_lowercase(),
        )
    });
    let result = Listing {
        session_id: session.id.clone(),
        can_upload: match &session.client {
            Client::GoogleDrive(client) => client.can_upload(path),
            _ => true,
        },
        server: session.server.clone(),
        path: path.to_owned(),
        entries,
        google_path: matches!(session.client, Client::GoogleDrive(_))
            .then(|| google_drive::display_path(path)),
    };
    session.last_listing = Some(result.clone());
    Ok(result)
}

#[tauri::command]
pub async fn probe_remote(host: String, port: u16) -> Result<String, String> {
    let host = checked_host(&host, port).map_err(|error| error.to_string())?;
    ssh::probe_host_key(host.trim_matches(['[', ']']), port).await
}

#[tauri::command]
pub async fn connect_remote(
    app: AppHandle,
    state: State<'_, RemoteState>,
    config: Connection,
) -> Result<Listing, String> {
    let mut current = state.session.lock().await;
    let host = checked_host(&config.host, config.port)
        .map_err(|error| error.to_string())?
        .to_owned();
    let smb_path;
    let raw_path = if matches!(config.protocol, Protocol::Smb) {
        smb_path = config.start_path.replace('\\', "/");
        smb_path.as_str()
    } else {
        config.start_path.as_str()
    };
    let path = checked_path(raw_path)?;
    let profile = ServerProfile {
        protocol: config.protocol.name().to_owned(),
        host: host.to_ascii_lowercase(),
        port: config.port,
        username: config.username.clone(),
        start_path: path.to_owned(),
        fingerprint: config
            .fingerprint
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        key_path: config.key_path.clone(),
        share: config.share.clone(),
        domain: config.domain.clone(),
        guest: config.guest,
        allow_plain: config.allow_plain,
        ..Default::default()
    };
    let client = bounded(async {
        Ok(match config.protocol {
            Protocol::Ftp | Protocol::Ftps => {
                let ftps_enabled = matches!(config.protocol, Protocol::Ftps);
                ensure!(ftps_enabled || config.allow_plain, "remotePlain");
                ensure!(
                    !config.username.contains(['\r', '\n', '\0'])
                        && !config.password.contains(['\r', '\n', '\0']),
                    "unsupported"
                );
                let ftp = FtpConfig {
                    host: host.clone(),
                    port: config.port,
                    anonymous: config.guest,
                    username: config.username,
                    password: config.password,
                    ftps_enabled,
                };
                Client::Ftp(Box::new(FtpClient::connect(&ftp).await?))
            }
            Protocol::Sftp | Protocol::CloudFtp => {
                let fingerprint = config.fingerprint.filter(|value| !value.trim().is_empty());
                ensure!(fingerprint.is_some(), "remoteFingerprintRequired");
                let auth_method = match config.key_path.filter(|value| !value.trim().is_empty()) {
                    Some(key_path) => SftpAuthMethod::PublicKey {
                        key_path,
                        passphrase: (!config.password.is_empty()).then_some(config.password),
                    },
                    None if matches!(config.protocol, Protocol::CloudFtp) => {
                        anyhow::bail!("remoteCloudKeyRequired");
                    }
                    None => SftpAuthMethod::Password {
                        password: config.password,
                    },
                };
                Client::Sftp(
                    StandaloneSftpClient::connect(&SftpConfig {
                        host: host.trim_matches(['[', ']']).to_owned(),
                        port: config.port,
                        username: config.username,
                        auth_method,
                        expected_host_key: fingerprint,
                    })
                    .await?,
                )
            }
            Protocol::Smb => Client::Smb(Box::new(
                SambaClient::connect(SambaConfig {
                    host: host.clone(),
                    port: config.port,
                    share: config.share,
                    username: config.username,
                    password: config.password,
                    domain: config.domain,
                    guest: config.guest,
                    probe_path: path.to_owned(),
                })
                .await?,
            )),
            Protocol::Webdav => Client::WebDav(
                WebDavClient::connect(&WebDavConfig {
                    host: host.clone(),
                    port: config.port,
                    username: config.username,
                    password: config.password,
                    probe_path: path.to_owned(),
                })
                .await?,
            ),
        })
    })
    .await?;
    let server = format!("{host}:{}", config.port);
    let mut session = Session {
        id: uuid::Uuid::new_v4().to_string(),
        client,
        profile,
        last_listing: None,
        server: if matches!(config.protocol, Protocol::CloudFtp) {
            format!("Google Cloud FTP · {server}")
        } else {
            server
        },
    };
    let result = listing(&mut session, path).await?;
    install_session(&app, &mut current, session);
    Ok(result)
}

#[tauri::command]
pub async fn choose_remote_ssh_key(window: WebviewWindow) -> Result<Option<String>, String> {
    rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .pick_file()
        .await
        .map(|file| {
            file.path()
                .to_str()
                .map(str::to_owned)
                .ok_or("invalidPath".into())
        })
        .transpose()
}

#[tauri::command]
pub async fn connect_s3(
    app: AppHandle,
    state: State<'_, RemoteState>,
    config: S3Config,
    start_path: String,
) -> Result<Listing, String> {
    let path = checked_path(&start_path)?;
    let profile = config.profile(path);
    let client = S3Client::new(config).map_err(|error| error.to_string())?;
    let mut current = state.session.lock().await;
    let mut session = Session {
        id: uuid::Uuid::new_v4().to_string(),
        server: format!("s3://{}", client.bucket()),
        client: Client::S3(client),
        profile,
        last_listing: None,
    };
    let result = listing(&mut session, path).await?;
    install_session(&app, &mut current, session);
    Ok(result)
}

#[tauri::command]
pub async fn remote_use_bookmark(
    state: State<'_, RemoteState>,
    store: State<'_, crate::remote_store::Store>,
    id: String,
) -> Result<bool, String> {
    let bookmark = store.bookmark(&id).map_err(|_| "remoteBookmarkMissing")?;
    let mut state = state.session.lock().await;
    let Some(session) = state
        .as_mut()
        .filter(|session| session.profile.identity() == bookmark.profile.identity())
    else {
        return Ok(false);
    };
    listing(session, checked_path(&bookmark.profile.start_path)?).await?;
    Ok(true)
}

#[tauri::command]
pub async fn remote_status(state: State<'_, RemoteState>) -> Result<Option<Listing>, String> {
    Ok(state
        .session
        .lock()
        .await
        .as_ref()
        .and_then(|session| session.last_listing.clone()))
}

#[tauri::command]
pub async fn browse_remote(
    state: State<'_, RemoteState>,
    path: String,
    session_id: Option<String>,
) -> Result<Listing, String> {
    let mut current = state.session.lock().await;
    let session = current
        .as_mut()
        .filter(|session| session_id.as_ref().is_none_or(|id| session.id == *id))
        .ok_or("remoteDisconnected")?;
    listing(session, checked_path(&path)?).await
}

#[tauri::command]
pub async fn disconnect_remote(state: State<'_, RemoteState>) -> Result<(), String> {
    let session = state.session.lock().await.take();
    if let Some(Session { client, .. }) = session {
        let _ = bounded(async move {
            match client {
                Client::Ftp(mut client) => client.disconnect().await,
                Client::Sftp(mut client) => client.disconnect().await,
                Client::Smb(mut client) => client.disconnect().await,
                Client::WebDav(mut client) => client.disconnect().await,
                Client::S3(_) | Client::GoogleDrive(_) => Ok(()),
            }
        })
        .await;
    }
    Ok(())
}

async fn clear_google_session(remote: &RemoteState) {
    let mut current = remote.session.lock().await;
    if current
        .as_ref()
        .is_some_and(|session| matches!(session.client, Client::GoogleDrive(_)))
    {
        *current = None;
    }
}

#[tauri::command]
pub async fn google_drive_status(google: State<'_, GoogleState>) -> Result<GoogleStatus, String> {
    Ok(google.status().await)
}

#[tauri::command]
pub async fn import_google_drive_credentials(
    window: WebviewWindow,
    google: State<'_, GoogleState>,
    remote: State<'_, RemoteState>,
) -> Result<GoogleStatus, String> {
    let _operation = google.flow.try_lock().map_err(|_| "googleBusy")?;
    let file = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .add_filter("JSON", &["json"])
        .pick_file()
        .await;
    if let Some(file) = file {
        let path = file.path().to_owned();
        let credentials = tauri::async_runtime::spawn_blocking(move || {
            google_drive::import_client_credentials(&path)
        })
        .await
        .map_err(|_| "googleCredentials")?
        .map_err(|error| error.to_string())?;
        google.import(credentials).await;
        clear_google_session(&remote).await;
    }
    Ok(google.status().await)
}

#[tauri::command]
pub async fn authorize_google_drive(
    allow_upload: Option<bool>,
    google: State<'_, GoogleState>,
    remote: State<'_, RemoteState>,
) -> Result<GoogleStatus, String> {
    let _operation = google.flow.try_lock().map_err(|_| "googleBusy")?;
    google
        .authorize(allow_upload.unwrap_or(false))
        .await
        .map_err(|error| error.to_string())?;
    clear_google_session(&remote).await;
    Ok(google.status().await)
}

#[tauri::command]
pub async fn sign_out_google_drive(
    google: State<'_, GoogleState>,
    remote: State<'_, RemoteState>,
) -> Result<GoogleStatus, String> {
    let _operation = google.flow.try_lock().map_err(|_| "googleBusy")?;
    google.disconnect().await;
    clear_google_session(&remote).await;
    Ok(google.status().await)
}

#[tauri::command]
pub async fn connect_google_drive(
    app: AppHandle,
    start_path: Option<String>,
    expected_account: Option<String>,
    google: State<'_, GoogleState>,
    remote: State<'_, RemoteState>,
) -> Result<Listing, String> {
    let _operation = google.flow.try_lock().map_err(|_| "googleBusy")?;
    let client = google.client().await.map_err(|error| error.to_string())?;
    let path = checked_path(start_path.as_deref().unwrap_or("/"))?;
    let account = client.identity();
    if expected_account
        .as_ref()
        .is_some_and(|expected| expected != &account)
    {
        return Err("remoteQueueMatchingServer".into());
    }
    let mut session = Session {
        id: uuid::Uuid::new_v4().to_string(),
        profile: ServerProfile {
            protocol: "googleDrive".into(),
            start_path: path.to_owned(),
            account: Some(account),
            ..Default::default()
        },
        client: Client::GoogleDrive(client),
        server: "Google Drive".into(),
        last_listing: None,
    };
    let root = listing(&mut session, path).await?;
    install_session(&app, &mut *remote.session.lock().await, session);
    Ok(root)
}

#[tauri::command]
pub async fn open_google_drive_file(
    remote: State<'_, RemoteState>,
    component: String,
) -> Result<(), String> {
    let id = {
        let current = remote.session.lock().await;
        let session = current
            .as_ref()
            .filter(|session| matches!(session.client, Client::GoogleDrive(_)))
            .ok_or("remoteDisconnected")?;
        let visible_file = session.last_listing.as_ref().is_some_and(|listing| {
            listing.entries.iter().any(|entry| {
                entry.file_type == FileEntryType::File
                    && entry.path_component.as_deref() == Some(component.as_str())
            })
        });
        if !visible_file {
            return Err("missing".into());
        }
        google_drive::drive_file_id_from_component(&component).ok_or("invalidPath")?
    };
    let mut url = url::Url::parse("https://drive.google.com/open").map_err(|_| "googleBrowser")?;
    url.query_pairs_mut().append_pair("id", id);
    open::that_detached(url.as_str()).map_err(|_| "googleBrowser".into())
}
