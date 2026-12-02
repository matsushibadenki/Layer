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
use std::{collections::HashSet, future::Future, sync::Arc, time::Duration};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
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
    sessions: Mutex<Vec<Arc<ConnectionSession>>>,
}

struct ConnectionSession {
    id: String,
    key: String,
    google: bool,
    state: Mutex<Session>,
}

impl RemoteState {
    async fn session(&self, id: Option<&str>) -> Option<Arc<ConnectionSession>> {
        self.sessions
            .lock()
            .await
            .iter()
            .rev()
            .find(|session| id.is_none_or(|id| session.id == id))
            .cloned()
    }

    pub(crate) async fn profile(&self, id: &str) -> Result<(ServerProfile, String), String> {
        let session = self.session(Some(id)).await.ok_or("remoteDisconnected")?;
        let state = session.state.lock().await;
        Ok((state.profile.clone(), state.server.clone()))
    }

    pub(crate) async fn connected(&self, id: &str) -> bool {
        self.session(Some(id)).await.is_some()
    }

    pub(crate) async fn server_keys(&self) -> HashSet<String> {
        self.sessions
            .lock()
            .await
            .iter()
            .map(|session| session.key.clone())
            .collect()
    }

    pub(crate) async fn session_for_key(&self, key: &str) -> Option<String> {
        self.sessions
            .lock()
            .await
            .iter()
            .rev()
            .find(|session| session.key == key)
            .map(|session| session.id.clone())
    }

    pub(crate) async fn refresh_after_upload(&self, session_id: &str) {
        if let Some(connection) = self.session(Some(session_id)).await {
            let mut session = connection.state.lock().await;
            if let Some(path) = session
                .last_listing
                .as_ref()
                .map(|listing| listing.path.clone())
            {
                let _ = listing(&mut session, &path).await;
            }
        }
    }

    pub(crate) async fn transfer_client(&self, session_id: &str) -> Result<Client, String> {
        let session = self
            .session(Some(session_id))
            .await
            .ok_or("remoteDisconnected")?;
        let state = session.state.lock().await;
        bounded(state.client.duplicate_for_transfer()).await
    }
}

struct Session {
    id: String,
    client: Client,
    profile: ServerProfile,
    server: String,
    last_listing: Option<Listing>,
}

#[derive(Clone, Serialize)]
struct SessionChange<'a> {
    session_id: &'a str,
    connected: bool,
}

fn session_changed(app: &AppHandle, session_id: &str, connected: bool) {
    let _ = app.emit(
        "remote-session-changed",
        SessionChange {
            session_id,
            connected,
        },
    );
}

async fn install_session(
    app: &AppHandle,
    remote: &RemoteState,
    session: Session,
    listing: &Listing,
    owner: &str,
) {
    let id = session.id.clone();
    let key = session.profile.identity();
    let google = matches!(&session.client, Client::GoogleDrive(_));
    remote
        .sessions
        .lock()
        .await
        .push(Arc::new(ConnectionSession {
            id: id.clone(),
            key: key.clone(),
            google,
            state: Mutex::new(session),
        }));
    session_changed(app, &id, true);
    let target = app
        .get_webview_window(owner)
        .or_else(|| app.get_webview_window("main"));
    if let Some(window) = target {
        let _ = app.emit_to(window.label(), "remote-location-opened", listing);
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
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

pub(crate) fn checked_host(host: &str, port: u16) -> Result<&str> {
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
    let result = read_listing(session, path).await?;
    session.last_listing = Some(result.clone());
    Ok(result)
}

async fn read_listing(session: &mut Session, path: &str) -> Result<Listing, String> {
    let mut entries = bounded(session.client.list(path)).await?;
    entries.retain(|entry| !entry.name.is_empty() && !matches!(entry.name.as_str(), "." | ".."));
    entries.sort_by_cached_key(|entry| {
        (
            entry.file_type != FileEntryType::Directory,
            entry.name.to_lowercase(),
        )
    });
    Ok(Listing {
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
    })
}

#[tauri::command]
pub async fn probe_remote(host: String, port: u16) -> Result<String, String> {
    let host = checked_host(&host, port).map_err(|error| error.to_string())?;
    ssh::probe_host_key(host.trim_matches(['[', ']']), port).await
}

#[tauri::command]
pub async fn connect_remote(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, RemoteState>,
    config: Connection,
) -> Result<Listing, String> {
    let owner = crate::preferences::browser_origin(&app, &window);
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
    install_session(&app, &state, session, &result, &owner).await;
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
    window: WebviewWindow,
    state: State<'_, RemoteState>,
    config: S3Config,
    start_path: String,
) -> Result<Listing, String> {
    let owner = crate::preferences::browser_origin(&app, &window);
    let path = checked_path(&start_path)?;
    let profile = config.profile(path);
    let client = S3Client::new(config).map_err(|error| error.to_string())?;
    let mut session = Session {
        id: uuid::Uuid::new_v4().to_string(),
        server: format!("s3://{}", client.bucket()),
        client: Client::S3(client),
        profile,
        last_listing: None,
    };
    let result = listing(&mut session, path).await?;
    install_session(&app, &state, session, &result, &owner).await;
    Ok(result)
}

#[tauri::command]
pub async fn remote_use_bookmark(
    state: State<'_, RemoteState>,
    store: State<'_, crate::remote_store::Store>,
    id: String,
) -> Result<Option<Listing>, String> {
    let bookmark = store.bookmark(&id).map_err(|_| "remoteBookmarkMissing")?;
    let Some(id) = state.session_for_key(&bookmark.profile.identity()).await else {
        return Ok(None);
    };
    let Some(connection) = state.session(Some(&id)).await else {
        return Ok(None);
    };
    let mut session = connection.state.lock().await;
    let path = checked_path(&bookmark.profile.start_path)?;
    let path = match &session.client {
        Client::GoogleDrive(client) => bounded(client.resolve_bookmark_path(path)).await?,
        _ => path.to_owned(),
    };
    listing(&mut session, &path).await.map(Some)
}

#[tauri::command]
pub async fn remote_status(
    state: State<'_, RemoteState>,
    session_id: Option<String>,
) -> Result<Option<Listing>, String> {
    let Some(connection) = state.session(session_id.as_deref()).await else {
        return Ok(None);
    };
    let result = connection.state.lock().await.last_listing.clone();
    Ok(result)
}

#[tauri::command]
pub async fn browse_remote(
    state: State<'_, RemoteState>,
    path: String,
    session_id: Option<String>,
    remember: Option<bool>,
) -> Result<Listing, String> {
    let connection = state
        .session(session_id.as_deref())
        .await
        .ok_or("remoteDisconnected")?;
    let mut session = connection.state.lock().await;
    let path = checked_path(&path)?;
    if remember.unwrap_or(true) {
        listing(&mut session, path).await
    } else {
        read_listing(&mut session, path).await
    }
}

#[tauri::command]
pub async fn disconnect_remote(
    app: AppHandle,
    state: State<'_, RemoteState>,
    session_id: Option<String>,
) -> Result<(), String> {
    let connection = {
        let mut sessions = state.sessions.lock().await;
        let index = sessions
            .iter()
            .rposition(|session| session_id.as_ref().is_none_or(|id| &session.id == id));
        match index {
            Some(index) => sessions.remove(index),
            None if session_id.is_none() => return Ok(()),
            None => return Err("remoteDisconnected".into()),
        }
    };
    session_changed(&app, &connection.id, false);
    let mut session = connection.state.lock().await;
    let _ = bounded(async {
        match &mut session.client {
            Client::Ftp(client) => client.disconnect().await,
            Client::Sftp(client) => client.disconnect().await,
            Client::Smb(client) => client.disconnect().await,
            Client::WebDav(client) => client.disconnect().await,
            Client::S3(_) | Client::GoogleDrive(_) => Ok(()),
        }
    })
    .await;
    Ok(())
}

async fn clear_google_session(app: &AppHandle, remote: &RemoteState) {
    let mut sessions = remote.sessions.lock().await;
    sessions.retain(|session| {
        if session.google {
            session_changed(app, &session.id, false);
        }
        !session.google
    });
}

#[tauri::command]
pub async fn google_drive_status(google: State<'_, GoogleState>) -> Result<GoogleStatus, String> {
    Ok(google.status().await)
}

#[tauri::command]
pub async fn import_google_drive_credentials(
    app: AppHandle,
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
        clear_google_session(&app, &remote).await;
    }
    Ok(google.status().await)
}

#[tauri::command]
pub async fn authorize_google_drive(
    app: AppHandle,
    allow_upload: Option<bool>,
    google: State<'_, GoogleState>,
    remote: State<'_, RemoteState>,
) -> Result<GoogleStatus, String> {
    let _operation = google.flow.try_lock().map_err(|_| "googleBusy")?;
    google
        .authorize(allow_upload.unwrap_or(false))
        .await
        .map_err(|error| error.to_string())?;
    clear_google_session(&app, &remote).await;
    Ok(google.status().await)
}

#[tauri::command]
pub async fn sign_out_google_drive(
    app: AppHandle,
    google: State<'_, GoogleState>,
    remote: State<'_, RemoteState>,
) -> Result<GoogleStatus, String> {
    let _operation = google.flow.try_lock().map_err(|_| "googleBusy")?;
    google.disconnect().await;
    clear_google_session(&app, &remote).await;
    Ok(google.status().await)
}

#[tauri::command]
pub async fn connect_google_drive(
    app: AppHandle,
    window: WebviewWindow,
    start_path: Option<String>,
    expected_account: Option<String>,
    expected_email: Option<String>,
    google: State<'_, GoogleState>,
    remote: State<'_, RemoteState>,
) -> Result<Listing, String> {
    let _operation = google.flow.try_lock().map_err(|_| "googleBusy")?;
    let owner = crate::preferences::browser_origin(&app, &window);
    let client = google.client().await.map_err(|error| error.to_string())?;
    let path = checked_path(start_path.as_deref().unwrap_or("/"))?;
    let account = client.identity();
    if expected_account
        .as_ref()
        .is_some_and(|expected| expected != &account)
        || expected_account.is_none()
            && expected_email.as_deref().is_some_and(|expected| {
                !client
                    .email()
                    .is_some_and(|email| expected.eq_ignore_ascii_case(email))
            })
    {
        return Err("remoteQueueMatchingServer".into());
    }
    let path = bounded(client.resolve_bookmark_path(path)).await?;
    let mut session = Session {
        id: uuid::Uuid::new_v4().to_string(),
        profile: ServerProfile {
            protocol: "googleDrive".into(),
            start_path: path.clone(),
            account: Some(account),
            username: client.email().unwrap_or_default().to_owned(),
            ..Default::default()
        },
        client: Client::GoogleDrive(client),
        server: "Google Drive".into(),
        last_listing: None,
    };
    let root = listing(&mut session, &path).await?;
    install_session(&app, &remote, session, &root, &owner).await;
    Ok(root)
}

#[tauri::command]
pub async fn open_google_drive_file(
    remote: State<'_, RemoteState>,
    component: String,
    path: Option<String>,
    session_id: Option<String>,
) -> Result<(), String> {
    let id = {
        let connection = remote
            .session(session_id.as_deref())
            .await
            .filter(|session| session.google)
            .ok_or("remoteDisconnected")?;
        let mut session = connection.state.lock().await;
        if let Some(path) = path.as_deref() {
            let path = checked_path(path)?;
            if session
                .last_listing
                .as_ref()
                .is_none_or(|listing| listing.path != path)
            {
                listing(&mut session, path).await?;
            }
        }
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
