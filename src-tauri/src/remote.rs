use crate::{
    ftp_client::{FtpClient, FtpConfig},
    samba_client::{SambaClient, SambaConfig},
    sftp_client::{FileEntry, FileEntryType, SftpAuthMethod, SftpConfig, StandaloneSftpClient},
    ssh,
    webdav_client::{WebDavClient, WebDavConfig},
};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::{future::Future, time::Duration};
use tauri::State;
use tokio::sync::Mutex;

enum Client {
    Ftp(Box<FtpClient>),
    Sftp(StandaloneSftpClient),
    Smb(Box<SambaClient>),
    WebDav(WebDavClient),
}

impl Client {
    async fn list(&mut self, path: &str) -> Result<Vec<FileEntry>> {
        match self {
            Self::Ftp(client) => client.list_dir(path).await,
            Self::Sftp(client) => client.list_dir(path).await,
            Self::Smb(client) => client.list_dir(path).await,
            Self::WebDav(client) => client.list_dir(path).await,
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Protocol {
    Ftp,
    Ftps,
    Sftp,
    Smb,
    Webdav,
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
pub struct RemoteState(Mutex<Option<Session>>);

struct Session {
    client: Client,
    server: String,
    last_listing: Option<Listing>,
}

#[derive(Clone, Serialize)]
pub struct Listing {
    server: String,
    path: String,
    entries: Vec<FileEntry>,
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

fn checked_path(path: &str) -> Result<&str, String> {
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
        server: session.server.clone(),
        path: path.to_owned(),
        entries,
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
    state: State<'_, RemoteState>,
    config: Connection,
) -> Result<Listing, String> {
    let mut current = state.0.lock().await;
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
            Protocol::Sftp => {
                let fingerprint = config.fingerprint.filter(|value| !value.trim().is_empty());
                ensure!(fingerprint.is_some(), "remoteFingerprintRequired");
                let auth_method = match config.key_path.filter(|value| !value.is_empty()) {
                    Some(key_path) => SftpAuthMethod::PublicKey {
                        key_path,
                        passphrase: (!config.password.is_empty()).then_some(config.password),
                    },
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
    let mut session = Session {
        client,
        last_listing: None,
        server: format!("{host}:{}", config.port),
    };
    let result = listing(&mut session, path).await?;
    *current = Some(session);
    Ok(result)
}

#[tauri::command]
pub async fn remote_status(state: State<'_, RemoteState>) -> Result<Option<Listing>, String> {
    Ok(state
        .0
        .lock()
        .await
        .as_ref()
        .and_then(|session| session.last_listing.clone()))
}

#[tauri::command]
pub async fn browse_remote(state: State<'_, RemoteState>, path: String) -> Result<Listing, String> {
    let mut current = state.0.lock().await;
    let session = current.as_mut().ok_or("remoteDisconnected")?;
    listing(session, checked_path(&path)?).await
}

#[tauri::command]
pub async fn disconnect_remote(state: State<'_, RemoteState>) -> Result<(), String> {
    let session = state.0.lock().await.take();
    if let Some(Session { client, .. }) = session {
        let _ = bounded(async move {
            match client {
                Client::Ftp(mut client) => client.disconnect().await,
                Client::Sftp(mut client) => client.disconnect().await,
                Client::Smb(mut client) => client.disconnect().await,
                Client::WebDav(mut client) => client.disconnect().await,
            }
        })
        .await;
    }
    Ok(())
}
