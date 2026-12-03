use crate::{
    lumapaint_preview, pdf_preview, vector_preview,
    windows::{self, Browsers},
    Document,
};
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
    Vector,
    Project,
    Pdf,
    Video,
    Audio,
    File,
}

impl Kind {
    pub(crate) fn is_image(self) -> bool {
        matches!(self, Self::Image | Self::Vector | Self::Project | Self::Pdf)
    }
}

pub fn kind(path: &Path) -> Kind {
    format(path).map_or(Kind::File, |(kind, _)| kind)
}

fn is_lumapaint(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("lumapaint"))
}

fn format(path: &Path) -> Option<(Kind, &'static str)> {
    if is_lumapaint(path) {
        return Some((Kind::Project, vector_preview::MIME));
    }
    if vector_preview::Format::for_path(path).is_some() {
        return Some((Kind::Vector, vector_preview::MIME));
    }
    use Kind::{Audio, Image, Video};
    Some(
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "pdf" => (Kind::Pdf, vector_preview::MIME),
            "jpg" | "jpeg" => (Image, "image/jpeg"),
            "png" | "apng" => (Image, "image/png"),
            "gif" => (Image, "image/gif"),
            "webp" => (Image, "image/webp"),
            "avif" => (Image, "image/avif"),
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

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileVersion {
    bytes: u64,
    modified: Option<SystemTime>,
}

struct Source {
    file: File,
    version: FileVersion,
}

impl Source {
    fn open(path: &Path) -> io::Result<Self> {
        format(path).ok_or(io::ErrorKind::InvalidInput)?;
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
            file,
            version: FileVersion {
                bytes: metadata.len(),
                modified: metadata.modified().ok(),
            },
        })
    }
}

enum Payload {
    Original(Mutex<File>),
    Preview(Bytes),
}

struct Asset {
    payload: Payload,
    bytes: u64,
    version: FileVersion,
    mime: &'static str,
    thumbnail_owner: Option<String>,
    page: Option<pdf_preview::Page>,
}

impl Asset {
    fn prepare(path: &Path, source: Source, size: vector_preview::Size) -> io::Result<Self> {
        Self::prepare_page(path, source, size, 0)
    }

    fn prepare_page(
        path: &Path,
        source: Source,
        size: vector_preview::Size,
        index: u32,
    ) -> io::Result<Self> {
        let (kind, mime) = format(path).ok_or(io::ErrorKind::InvalidInput)?;
        let Source { file, version } = source;
        let (rendered, page) = if matches!(kind, Kind::Pdf) {
            let (bytes, page) = pdf_preview::render(file, version.bytes, index, size)?;
            (bytes, Some(page))
        } else if is_lumapaint(path) {
            (lumapaint_preview::render(file, version.bytes, size)?, None)
        } else if let Some(format) = vector_preview::Format::for_path(path) {
            (
                vector_preview::render(format, file, version.bytes, size)?,
                None,
            )
        } else {
            return Ok(Self {
                payload: Payload::Original(Mutex::new(file)),
                bytes: version.bytes,
                version,
                mime,
                thumbnail_owner: None,
                page: None,
            });
        };
        let bytes = rendered.len() as u64;
        Ok(Self {
            payload: Payload::Preview(Bytes::from(rendered)),
            bytes,
            version,
            mime,
            thumbnail_owner: None,
            page,
        })
    }

    fn read(&self, offset: u64, count: usize) -> io::Result<Bytes> {
        let Payload::Original(file) = &self.payload else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let mut bytes = vec![0; count];
        let mut file = file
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
    version: FileVersion,
    page: Option<pdf_preview::Page>,
}

impl Lease {
    fn matches(&self, version: FileVersion, page: u32) -> bool {
        self.version == version && self.page.map_or(0, |current| current.index) == page
    }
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
            version: asset.version,
            page: asset.page,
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

async fn acquire_preview_slot(path: &Path) -> Option<tokio::sync::SemaphorePermit<'static>> {
    static SLOTS: Semaphore = Semaphore::const_new(2);
    if matches!(kind(path), Kind::Pdf | Kind::Vector | Kind::Project) {
        SLOTS.acquire().await.ok()
    } else {
        None
    }
}

enum MediaRequest {
    Standard,
    Pdf(Option<u32>),
}

#[derive(Serialize)]
pub struct PdfMedia {
    url: String,
    page: pdf_preview::Page,
}

#[tauri::command]
pub async fn viewer_media(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
) -> Result<String, String> {
    publish_media(app, window, path, MediaRequest::Standard)
        .await
        .map(|(url, _)| url)
}

#[tauri::command]
pub async fn viewer_pdf_page(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
    page: Option<u32>,
) -> Result<PdfMedia, String> {
    if !matches!(kind(Path::new(&path)), Kind::Pdf) {
        return Err("viewerUnavailable".into());
    }
    let (url, page) = publish_media(app, window, path, MediaRequest::Pdf(page)).await?;
    Ok(PdfMedia {
        url,
        page: page.ok_or("viewerUnavailable")?,
    })
}

async fn publish_media(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
    request: MediaRequest,
) -> Result<(String, Option<pdf_preview::Page>), String> {
    let label = window.label().to_owned();
    let (tab, document) = app.state::<Browsers>().tab(&label, None)?;
    let streams = app.state::<Streams>();
    streams
        .0
        .get_or_try_init(Server::start)
        .await
        .map_err(|_| "viewerUnavailable")?;
    let permit = acquire_preview_slot(Path::new(&path)).await;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        {
            let document = document.lock().map_err(|_| "viewerUnavailable")?;
            if !is_selected(&document, &path) {
                return Err("missing".into());
            }
        }
        let source = Source::open(Path::new(&path)).map_err(|_| "viewerUnavailable")?;
        let streams = app.state::<Streams>();
        let server = streams.0.get().ok_or("viewerUnavailable")?;
        let index = {
            let document = document.lock().map_err(|_| "viewerUnavailable")?;
            if !app.state::<Browsers>().is_active(&label, &tab) || !is_selected(&document, &path) {
                return Err("missing".into());
            }
            let lease = document.viewer_lease.as_ref();
            let index = match request {
                MediaRequest::Standard => 0,
                MediaRequest::Pdf(page) => page.unwrap_or_else(|| {
                    lease
                        .filter(|lease| lease.version == source.version)
                        .and_then(|lease| lease.page)
                        .map_or(0, |last| last.index)
                }),
            };
            if let Some(lease) = lease.filter(|lease| lease.matches(source.version, index)) {
                return Ok((server.url(lease.id), lease.page));
            }
            index
        };
        let asset = Asset::prepare_page(
            Path::new(&path),
            source,
            vector_preview::Size::Viewer,
            index,
        )
        .map_err(|_| "viewerUnavailable")?;
        let mut document = document.lock().map_err(|_| "viewerUnavailable")?;
        if !app.state::<Browsers>().is_active(&label, &tab) || !is_selected(&document, &path) {
            return Err("missing".into());
        }
        if let Some(lease) = &document.viewer_lease {
            if lease.matches(asset.version, index) {
                return Ok((server.url(lease.id), lease.page));
            }
        }
        let (lease, url) = server.publish(asset, None)?;
        let page = lease.page;
        document.viewer_lease = Some(lease);
        Ok((url, page))
    })
    .await
    .map_err(|_| "viewerUnavailable".to_owned())?
}

#[derive(Serialize)]
pub struct ThumbnailSource {
    url: String,
    token: String,
}

#[derive(Clone, Copy)]
enum ThumbnailView {
    Gallery,
    Inspector(&'static str),
    Column,
}

fn thumbnail_available(document: &Document, path: &str, view: ThumbnailView) -> bool {
    let selected = document.selection.as_slice() == [path];
    let visible = match view {
        ThumbnailView::Gallery => {
            matches!(document.mode.as_str(), "grid" | "viewer" | "viewerGrid")
        }
        ThumbnailView::Inspector(presentation) => selected && document.inspector == presentation,
        ThumbnailView::Column => selected && document.mode == "columns",
    };
    visible
        && document.entries.iter().any(|entry| {
            entry.path == path
                && entry.kind == "file"
                && (document.hidden || !entry.hidden)
                && (entry.viewer_kind.is_image()
                    || (!matches!(view, ThumbnailView::Inspector(_))
                        && matches!(entry.viewer_kind, Kind::Video)))
        })
}

#[tauri::command]
pub async fn viewer_thumbnail(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
    inspector: Option<bool>,
    column: Option<bool>,
) -> Result<ThumbnailSource, String> {
    let label = window.label().to_owned();
    let owner = windows::owner(&label).to_owned();
    let view = if owner != label {
        ThumbnailView::Inspector("floating")
    } else if column.unwrap_or(false) {
        ThumbnailView::Column
    } else if inspector.unwrap_or(false) {
        ThumbnailView::Inspector("docked")
    } else {
        ThumbnailView::Gallery
    };
    let (tab, document) = app.state::<Browsers>().tab(&owner, None)?;
    let streams = app.state::<Streams>();
    streams
        .0
        .get_or_try_init(Server::start)
        .await
        .map_err(|_| "viewerUnavailable")?;
    let permit = acquire_preview_slot(Path::new(&path)).await;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        let browsers = app.state::<Browsers>();
        let available = |document: &Document| thumbnail_available(document, &path, view);
        {
            let document = document.lock().map_err(|_| "viewerUnavailable")?;
            if !available(&document) {
                return Err("missing".into());
            }
        }
        let source = Source::open(Path::new(&path)).map_err(|_| "viewerUnavailable")?;
        let size = match view {
            ThumbnailView::Column => vector_preview::Size::Column,
            _ => vector_preview::Size::Thumbnail,
        };
        let asset =
            Asset::prepare(Path::new(&path), source, size).map_err(|_| "viewerUnavailable")?;
        let document = document.lock().map_err(|_| "viewerUnavailable")?;
        if !browsers.is_active(&owner, &tab) || !available(&document) {
            return Err("missing".into());
        }
        let streams = app.state::<Streams>();
        let server = streams.0.get().ok_or("viewerUnavailable")?;
        let (lease, url) = server.publish(asset, Some(&label))?;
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
    } else if let Payload::Preview(bytes) = &asset.payload {
        Full::new(bytes.slice(start as usize..end as usize))
            .map_err(|never| match never {})
            .boxed_unsync()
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
            let asset = Asset::prepare(
                &path,
                Source::open(&path).unwrap(),
                vector_preview::Size::Viewer,
            )
            .unwrap();
            let (lease, url) = server.publish(asset, None).unwrap();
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
    #[test]
    fn vector_thumbnail_urls_serve_png_bytes_instead_of_the_original_svg() {
        tauri::async_runtime::block_on(async {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("Curves.SVG");
            let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="16">
                <path d="M0 0 Q16 28 32 0" fill="none" stroke="blue" stroke-width="1"/>
            </svg>"#;
            std::fs::write(&path, svg).unwrap();
            assert!(matches!(kind(&path), Kind::Vector));
            let asset = Asset::prepare(
                &path,
                Source::open(&path).unwrap(),
                vector_preview::Size::Thumbnail,
            )
            .unwrap();
            let server = Server::start().await.unwrap();
            let (lease, url) = server.publish(asset, Some("main")).unwrap();
            let client = reqwest::Client::builder().no_proxy().build().unwrap();
            let response = client
                .get(&url)
                .header(header::RANGE, "bytes=0-7")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
            assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
            assert_eq!(
                response.bytes().await.unwrap().as_ref(),
                b"\x89PNG\r\n\x1a\n"
            );
            drop(lease);
            assert_eq!(
                client.head(&url).send().await.unwrap().status(),
                StatusCode::NOT_FOUND
            );
            assert_eq!(std::fs::read(path).unwrap(), svg);
        });
    }
}
