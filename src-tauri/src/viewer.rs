use crate::{windows::Browsers, Document};
use futures_util::stream;
use http_body_util::{combinators::UnsyncBoxBody, BodyExt, Full, StreamBody};
use hyper::{
    body::{Bytes, Frame, Incoming},
    header,
    server::conn::http1,
    service::service_fn,
    Method, Request, Response, StatusCode,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde::Serialize;
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom},
    net::{Ipv4Addr, SocketAddr},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};
use tauri::{AppHandle, Manager, WebviewWindow};
use tokio::{
    net::TcpListener,
    sync::{OnceCell, Semaphore},
};
use uuid::Uuid;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Image,
    Video,
    Audio,
    File,
}

pub fn kind(path: &Path) -> Kind {
    format(path).map_or(Kind::File, |(kind, _)| kind)
}

fn format(path: &Path) -> Option<(Kind, &'static str)> {
    use Kind::{Audio, Image, Video};
    Some(
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" => (Image, "image/jpeg"),
            "png" | "apng" => (Image, "image/png"),
            "gif" => (Image, "image/gif"),
            "webp" => (Image, "image/webp"),
            "avif" => (Image, "image/avif"),
            "svg" => (Image, "image/svg+xml"),
            "bmp" => (Image, "image/bmp"),
            "ico" => (Image, "image/vnd.microsoft.icon"),
            "tif" | "tiff" => (Image, "image/tiff"),
            "heic" => (Image, "image/heic"),
            "mp4" | "m4v" => (Video, "video/mp4"),
            "mov" => (Video, "video/quicktime"),
            "webm" => (Video, "video/webm"),
            "ogv" => (Video, "video/ogg"),
            "mp3" => (Audio, "audio/mpeg"),
            "wav" => (Audio, "audio/wav"),
            "flac" => (Audio, "audio/flac"),
            "ogg" | "oga" | "opus" => (Audio, "audio/ogg"),
            "m4a" => (Audio, "audio/mp4"),
            "aac" => (Audio, "audio/aac"),
            _ => return None,
        },
    )
}

struct Asset {
    file: Mutex<File>,
    bytes: u64,
    modified: Option<SystemTime>,
    mime: &'static str,
    thumbnail_owner: Option<String>,
}

impl Asset {
    fn open(path: &Path) -> io::Result<Self> {
        let (_, mime) = format(path).ok_or(io::ErrorKind::InvalidInput)?;
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
        }
        let file = options.open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            file: Mutex::new(file),
            bytes: metadata.len(),
            modified: metadata.modified().ok(),
            mime,
            thumbnail_owner: None,
        })
    }

    fn read(&self, offset: u64, count: usize) -> io::Result<Bytes> {
        let mut bytes = vec![0; count];
        let mut file = self
            .file
            .lock()
            .map_err(|_| io::Error::other("Preview file lock failed"))?;
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(&mut bytes)?;
        Ok(bytes.into())
    }
}

type Assets = Arc<Mutex<HashMap<Uuid, Arc<Asset>>>>;

pub struct Lease {
    id: Uuid,
    assets: Assets,
    bytes: u64,
    modified: Option<SystemTime>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Ok(mut assets) = self.assets.lock() {
            assets.remove(&self.id);
        }
    }
}

#[derive(Default)]
pub struct Streams(OnceCell<Server>);

struct Server {
    addr: SocketAddr,
    assets: Assets,
}

impl Server {
    async fn start() -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let addr = listener.local_addr()?;
        let assets = Assets::default();
        let active = assets.clone();
        let connections = Arc::new(Semaphore::new(24));
        tauri::async_runtime::spawn(async move {
            let host = addr.to_string();
            while let Ok((socket, _)) = listener.accept().await {
                let Ok(permit) = connections.clone().try_acquire_owned() else {
                    continue;
                };
                let assets = active.clone();
                let host = host.clone();
                tauri::async_runtime::spawn(async move {
                    let _permit = permit;
                    let _ = http1::Builder::new()
                        .timer(TokioTimer::new())
                        .header_read_timeout(Duration::from_secs(8))
                        .keep_alive(false)
                        .serve_connection(
                            TokioIo::new(socket),
                            service_fn(move |request| {
                                let response = serve(request, &host, &assets);
                                async { Ok::<_, io::Error>(response) }
                            }),
                        )
                        .await;
                });
            }
        });
        Ok(Self { addr, assets })
    }

    fn publish(
        &self,
        mut asset: Asset,
        thumbnail_owner: Option<&str>,
    ) -> Result<(Lease, String), String> {
        let id = Uuid::new_v4();
        let mut assets = self.assets.lock().map_err(|_| "viewerUnavailable")?;
        if let Some(owner) = thumbnail_owner {
            if assets
                .values()
                .filter(|asset| asset.thumbnail_owner.as_deref() == Some(owner))
                .count()
                >= 4
            {
                return Err("viewerUnavailable".into());
            }
            asset.thumbnail_owner = Some(owner.into());
        }
        let lease = Lease {
            id,
            assets: self.assets.clone(),
            bytes: asset.bytes,
            modified: asset.modified,
        };
        assets.insert(id, Arc::new(asset));
        Ok((lease, self.url(id)))
    }

    fn url(&self, id: Uuid) -> String {
        format!("http://{}/{id}", self.addr)
    }
}

fn is_selected(document: &Document, path: &str) -> bool {
    document.mode == "viewer"
        && document.selection.as_slice() == [path]
        && document.entries.iter().any(|entry| {
            entry.path == path && entry.kind == "file" && (document.hidden || !entry.hidden)
        })
}

#[tauri::command]
pub async fn viewer_media(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
) -> Result<String, String> {
    let label = window.label();
    let document = app.state::<Browsers>().get(label)?;
    let streams = app.state::<Streams>();
    streams
        .0
        .get_or_try_init(Server::start)
        .await
        .map_err(|_| "viewerUnavailable")?;
    tauri::async_runtime::spawn_blocking(move || {
        {
            let document = document.lock().map_err(|_| "viewerUnavailable")?;
            if !is_selected(&document, &path) {
                return Err("missing".into());
            }
        }
        let asset = Asset::open(Path::new(&path)).map_err(|_| "viewerUnavailable")?;
        let mut document = document.lock().map_err(|_| "viewerUnavailable")?;
        if !is_selected(&document, &path) {
            return Err("missing".into());
        }
        let streams = app.state::<Streams>();
        let server = streams.0.get().ok_or("viewerUnavailable")?;
        if let Some(lease) = &document.viewer_lease {
            if lease.bytes == asset.bytes && lease.modified == asset.modified {
                return Ok(server.url(lease.id));
            }
        }
        let (lease, url) = server.publish(asset, None)?;
        document.viewer_lease = Some(lease);
        Ok(url)
    })
    .await
    .map_err(|_| "viewerUnavailable".to_owned())?
}

#[derive(Serialize)]
pub struct ThumbnailSource {
    url: String,
    token: String,
}

fn thumbnail_available(document: &Document, path: &str) -> bool {
    matches!(document.mode.as_str(), "viewer" | "viewerGrid")
        && document.entries.iter().any(|entry| {
            entry.path == path
                && entry.kind == "file"
                && (document.hidden || !entry.hidden)
                && matches!(entry.viewer_kind, Kind::Image | Kind::Video)
        })
}

#[tauri::command]
pub async fn viewer_thumbnail(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
) -> Result<ThumbnailSource, String> {
    let owner = window.label().to_owned();
    let document = app.state::<Browsers>().get(&owner)?;
    let streams = app.state::<Streams>();
    streams
        .0
        .get_or_try_init(Server::start)
        .await
        .map_err(|_| "viewerUnavailable")?;
    tauri::async_runtime::spawn_blocking(move || {
        {
            let document = document.lock().map_err(|_| "viewerUnavailable")?;
            if !thumbnail_available(&document, &path) {
                return Err("missing".into());
            }
        }
        let asset = Asset::open(Path::new(&path)).map_err(|_| "viewerUnavailable")?;
        let document = document.lock().map_err(|_| "viewerUnavailable")?;
        if !thumbnail_available(&document, &path) {
            return Err("missing".into());
        }
        let streams = app.state::<Streams>();
        let server = streams.0.get().ok_or("viewerUnavailable")?;
        let (lease, url) = server.publish(asset, Some(&owner))?;
        let token = lease.id.to_string();
        // A closed WebView may not get a chance to release its decoder source.
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(16)).await;
            drop(lease);
        });
        Ok(ThumbnailSource { url, token })
    })
    .await
    .map_err(|_| "viewerUnavailable".to_owned())?
}

#[tauri::command]
pub fn release_viewer_thumbnail(
    window: WebviewWindow,
    streams: tauri::State<'_, Streams>,
    token: String,
) {
    let (Ok(id), Some(server)) = (Uuid::parse_str(&token), streams.0.get()) else {
        return;
    };
    if let Ok(mut assets) = server.assets.lock() {
        if assets
            .get(&id)
            .and_then(|asset| asset.thumbnail_owner.as_deref())
            == Some(window.label())
        {
            assets.remove(&id);
        }
    }
}

// Returns a half-open byte interval; suffix and open-ended ranges both allow seeking.
fn byte_range(value: &str, length: u64) -> Option<(u64, u64)> {
    let (start, end) = value.strip_prefix("bytes=")?.split_once('-')?;
    if length == 0 {
        return None;
    }
    if start.is_empty() {
        let suffix = end.parse::<u64>().ok().filter(|&n| n > 0)?;
        return Some((length.saturating_sub(suffix), length));
    }
    let start = start.parse::<u64>().ok().filter(|&n| n < length)?;
    let end = if end.is_empty() {
        length
    } else {
        end.parse::<u64>().ok()?.saturating_add(1).min(length)
    };
    (start < end).then_some((start, end))
}

type Body = UnsyncBoxBody<Bytes, io::Error>;

fn empty() -> Body {
    Full::new(Bytes::new())
        .map_err(|never| match never {})
        .boxed_unsync()
}

fn serve(request: Request<Incoming>, host: &str, assets: &Assets) -> Response<Body> {
    let response = Response::builder()
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header("Content-Security-Policy", "default-src 'none'; sandbox");
    let asset = (|| {
        if !matches!(*request.method(), Method::GET | Method::HEAD)
            || request.headers().get(header::HOST)?.to_str().ok()? != host
        {
            return None;
        }
        let id = Uuid::parse_str(request.uri().path().strip_prefix('/')?).ok()?;
        assets.lock().ok()?.get(&id).cloned()
    })();
    let Some(asset) = asset else {
        return response
            .status(StatusCode::NOT_FOUND)
            .body(empty())
            .unwrap();
    };
    let length = asset.bytes;
    let mut response = response.header(header::ACCEPT_RANGES, "bytes");
    if asset.thumbnail_owner.is_some() {
        // The thumbnail decoder needs an untainted canvas. The URL is scoped
        // to a single authorized file and revoked once the frame is captured.
        response = response.header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*");
    }
    let (start, end, response) = if let Some(value) = request.headers().get(header::RANGE) {
        let Some((start, end)) = value.to_str().ok().and_then(|v| byte_range(v, length)) else {
            return response
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{length}"))
                .body(empty())
                .unwrap();
        };
        (
            start,
            end,
            response.status(StatusCode::PARTIAL_CONTENT).header(
                header::CONTENT_RANGE,
                format!("bytes {start}-{}/{length}", end - 1),
            ),
        )
    } else {
        (0, length, response)
    };
    let mime = asset.mime;
    let body = if request.method() == Method::HEAD || start == end {
        empty()
    } else {
        let chunks = stream::try_unfold((asset, start), move |(asset, offset)| async move {
            if offset == end {
                return Ok(None);
            }
            let count = (end - offset).min(128 * 1024) as usize;
            let reader = asset.clone();
            let bytes = tokio::task::spawn_blocking(move || reader.read(offset, count))
                .await
                .map_err(io::Error::other)??;
            Ok(Some((Frame::data(bytes), (asset, offset + count as u64))))
        });
        StreamBody::new(chunks).boxed_unsync()
    };
    response
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, end - start)
        .body(body)
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_browser_ranges() {
        assert_eq!(byte_range("bytes=0-1", 30), Some((0, 2)));
        assert_eq!(byte_range("bytes=9-", 30), Some((9, 30)));
        assert_eq!(byte_range("bytes=-2", 30), Some((28, 30)));
        assert_eq!(byte_range("bytes=-999", 30), Some((0, 30)));
        assert_eq!(byte_range("bytes=15-500", 30), Some((15, 30)));
        for header in [
            "bytes=30-",
            "bytes=11-10",
            "bytes=-0",
            "bytes=1-2,5-9",
            "items=4-8",
        ] {
            assert_eq!(byte_range(header, 30), None);
        }
        assert_eq!(byte_range("bytes=0-", 0), None);
    }

    #[test]
    fn serves_only_registered_files_and_revokes_urls() {
        tauri::async_runtime::block_on(async {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("sound.WAV");
            std::fs::write(&path, b"0123456789").unwrap();
            let server = Server::start().await.unwrap();
            let (lease, url) = server.publish(Asset::open(&path).unwrap(), None).unwrap();
            let client = reqwest::Client::builder().no_proxy().build().unwrap();
            let partial = client
                .get(&url)
                .header(header::RANGE, "bytes=3-5")
                .send()
                .await
                .unwrap();
            assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
            assert_eq!(partial.headers()[header::CONTENT_RANGE], "bytes 3-5/10");
            assert_eq!(partial.headers()[header::CONTENT_TYPE], "audio/wav");
            assert_eq!(partial.bytes().await.unwrap().as_ref(), b"345");
            let head = client.head(&url).send().await.unwrap();
            assert_eq!(head.headers()[header::CONTENT_LENGTH], "10");
            assert!(head.bytes().await.unwrap().is_empty());
            let invalid = client
                .get(&url)
                .header(header::HOST, "example.com")
                .send()
                .await
                .unwrap();
            assert_eq!(invalid.status(), StatusCode::NOT_FOUND);
            drop(lease);
            assert_eq!(
                client.get(&url).send().await.unwrap().status(),
                StatusCode::NOT_FOUND
            );
        });
    }
}
