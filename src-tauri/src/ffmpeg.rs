use crate::conversion::{
    DownloadProgress, Engine, EngineStatus, Format, Media, PreparedEngine, Preset, Speed,
    ENGINE_DOWNLOAD,
};
use async_trait::async_trait;
use openssl::sha::Sha256;
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::{io::AsyncWriteExt, sync::Mutex};

const RELEASES: &str = "https://github.com/binmgr/ffmpeg/releases/download";

#[derive(Deserialize)]
struct Catalog {
    version: String,
    assets: HashMap<String, Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    sha256: String,
}

#[derive(Default)]
pub(crate) struct Ffmpeg(Mutex<()>);

struct Encoder(PathBuf);

fn build() -> Option<(&'static str, &'static Asset)> {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    let catalog = CATALOG.get_or_init(|| {
        serde_json::from_str(include_str!("ffmpeg-builds.json")).expect("Invalid FFmpeg catalog")
    });
    let platform = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    Some((&catalog.version, catalog.assets.get(&platform)?))
}

fn destination(app: &AppHandle, version: &str, asset: &Asset) -> Result<PathBuf, String> {
    let executable = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    Ok(app
        .path()
        .app_data_dir()
        .map_err(|_| "ffmpegDownloadFailed")?
        .join("ffmpeg")
        .join(format!("{version}-{}", &asset.sha256[..16]))
        .join(executable))
}

fn digest_matches(digest: [u8; 32], asset: &Asset) -> bool {
    digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()
        == asset.sha256
}

fn verified(path: &Path, asset: &Asset) -> io::Result<bool> {
    let info = fs::symlink_metadata(path)?;
    if !info.is_file() || info.len() != asset.size {
        return Ok(false);
    }
    let mut hasher = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    let mut input = File::open(path)?.take(asset.size + 1);
    let mut received = 0;
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
        received += count as u64;
    }
    Ok(received == asset.size && digest_matches(hasher.finish(), asset))
}

fn command(program: &Path) -> Command {
    let mut child = Command::new(program);
    child.stdin(Stdio::null()).stdout(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        child.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    child
}

#[async_trait]
impl Engine for Ffmpeg {
    fn status(&self, app: &AppHandle) -> EngineStatus {
        let build = build();
        let installed = build.is_some_and(|(version, asset)| {
            destination(app, version, asset)
                .ok()
                .and_then(|path| fs::symlink_metadata(path).ok())
                .is_some_and(|metadata| metadata.is_file() && metadata.len() == asset.size)
        });
        EngineStatus {
            name: "FFmpeg",
            supported: build.is_some(),
            installed,
            downloadable: true,
            version: build.map(|(version, _)| version),
        }
    }

    async fn prepare(
        &self,
        app: &AppHandle,
        allow_download: bool,
    ) -> Result<Box<dyn PreparedEngine>, String> {
        let (version, asset) = build().ok_or("ffmpegUnsupported")?;
        let _guard = self.0.lock().await;
        let path = destination(app, version, asset)?;
        let cached = path.clone();
        if tauri::async_runtime::spawn_blocking(move || verified(&cached, asset).unwrap_or(false))
            .await
            .map_err(|_| "ffmpegDownloadFailed")?
        {
            return Ok(Box::new(Encoder(path)));
        }
        if !allow_download {
            return Err("ffmpegRequired".into());
        }
        let result = download(app, version, asset, &path).await;
        let _ = app.emit(ENGINE_DOWNLOAD, None::<DownloadProgress>);
        result?;
        Ok(Box::new(Encoder(path)))
    }
}

async fn download(
    app: &AppHandle,
    version: &str,
    asset: &Asset,
    path: &Path,
) -> Result<(), String> {
    let error = |_| "ffmpegDownloadFailed".to_owned();
    let folder = path.parent().ok_or("ffmpegDownloadFailed")?;
    tokio::fs::create_dir_all(folder).await.map_err(error)?;
    let client = reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .timeout(Duration::from_secs(900))
        .build()
        .map_err(|_| "ffmpegDownloadFailed")?;
    let total = asset.size;
    let _ = app.emit(ENGINE_DOWNLOAD, DownloadProgress { received: 0, total });
    let mut response = client
        .get(format!("{RELEASES}/v{version}/{}", asset.name))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| "ffmpegDownloadFailed")?;
    let pending = tempfile::NamedTempFile::new_in(folder).map_err(error)?;
    let mut output = tokio::fs::File::from_std(pending.reopen().map_err(error)?);
    let mut received = 0;
    let mut reported = 0;
    let mut hash = Sha256::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "ffmpegDownloadFailed")? {
        received += chunk.len() as u64;
        if received > total {
            return Err("ffmpegChecksumFailed".into());
        }
        output.write_all(&chunk).await.map_err(error)?;
        hash.update(&chunk);
        if received == total || received - reported >= 1024 * 1024 {
            let _ = app.emit(ENGINE_DOWNLOAD, DownloadProgress { received, total });
            reported = received;
        }
    }
    if received != total || !digest_matches(hash.finish(), asset) {
        return Err("ffmpegChecksumFailed".into());
    }
    output.flush().await.map_err(error)?;
    output.sync_all().await.map_err(error)?;
    drop(output);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        pending
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o700))
            .map_err(error)?;
    }
    pending.persist(path).map_err(|_| "ffmpegDownloadFailed")?;
    Ok(())
}

const INPUT_FORMATS: &str = concat!(
    "aac,ac3,aiff,amr,ape,apng,asf,avi,bmp_pipe,caf,flac,flv,gif,ico,jpeg_pipe,jpegxl_pipe,",
    "matroska,webm,mov,mp4,m4a,3gp,3g2,mj2,mp3,mpeg,mpegts,ogg,png_pipe,tiff_pipe,wav,webp_pipe,wv"
);

fn muxer(format: Format) -> &'static str {
    match format {
        Format::M4a => "ipod",
        Format::Jpeg | Format::Png | Format::Tiff => "image2pipe",
        _ => format.extension(),
    }
}

fn audio_encoder(format: Format) -> &'static str {
    match format {
        Format::Mp3 => "libmp3lame",
        Format::M4a | Format::Mp4 => "aac",
        Format::Wav | Format::Mov => "pcm_s16le",
        Format::Flac => "flac",
        Format::Opus | Format::Webm => "libopus",
        _ => unreachable!("image output has no audio"),
    }
}

fn audio_args(preset: &Preset, command: &mut Command) {
    command.args(["-c:a", audio_encoder(preset.format)]);
    if preset.format.uses_audio_bitrate() {
        command.args(["-b:a", &format!("{}k", preset.bitrate.unwrap_or(192))]);
    }
    if let Some(rate) = preset.sample_rate {
        command.args(["-ar", &rate.to_string()]);
    } else if matches!(preset.format, Format::Opus | Format::Webm) {
        command.args(["-ar", "48000"]);
    }
    if let Some(channels) = preset.channels {
        command.args(["-ac", &channels.to_string()]);
    }
}

fn picture_args(preset: &Preset, command: &mut Command) {
    let video = preset.format.kind() == Media::Video;
    if video || preset.width.is_some() || preset.height.is_some() {
        let bound = |axis, limit: Option<u16>| {
            limit.map_or_else(|| format!("i{axis}"), |n| format!("min(i{axis},{n})"))
        };
        let w = bound("w", preset.width);
        let h = bound("h", preset.height);
        let divisible = if video { ":force_divisible_by=2" } else { "" };
        command.args(["-vf", &format!("scale=w='{w}':h='{h}':force_original_aspect_ratio=decrease{divisible}:flags=lanczos")]);
    }
    if video {
        if let Some(fps) = preset.fps {
            command.args(["-r", &fps.to_string()]);
        }
    } else {
        command.args(["-frames:v", "1"]);
    }

    let quality = f32::from(preset.quality - 1) / 99.0;
    let crf =
        |highest: f32, lowest: f32| (highest - quality * (highest - lowest)).round().to_string();
    use Format::*;
    match preset.format {
        Mp4 => {
            let speed = match preset.speed {
                Speed::Fast => "veryfast",
                Speed::Balanced => "medium",
                Speed::Slow => "slow",
            };
            command.args([
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-preset",
                speed,
                "-crf",
                &crf(38.0, 12.0),
                "-movflags",
                "+faststart",
            ]);
        }
        Webm => {
            let speed = match preset.speed {
                Speed::Fast => "6",
                Speed::Balanced => "3",
                Speed::Slow => "1",
            };
            command.args([
                "-c:v",
                "libvpx-vp9",
                "-pix_fmt",
                "yuv420p",
                "-deadline",
                "good",
                "-cpu-used",
                speed,
                "-b:v",
                "0",
                "-crf",
                &crf(50.0, 14.0),
            ]);
        }
        Mov => {
            command.args([
                "-c:v",
                "prores_ks",
                "-pix_fmt",
                "yuv422p10le",
                "-profile:v",
                "2",
            ]);
        }
        Jpeg => {
            command.args(["-c:v", "mjpeg", "-q:v", &crf(31.0, 2.0)]);
        }
        Png => {
            command.args(["-c:v", "png"]);
        }
        Tiff => {
            command.args(["-c:v", "tiff", "-compression_algo", "deflate"]);
        }
        _ => unreachable!("audio output has no picture"),
    }
}

fn output_args(preset: &Preset, command: &mut Command) {
    let kind = preset.format.kind();
    let audio = kind == Media::Audio || (kind == Media::Video && preset.keep_audio);
    if audio {
        command.args([
            "-map",
            if kind == Media::Audio {
                "0:a:0"
            } else {
                "0:a:0?"
            },
        ]);
        audio_args(preset, command);
    } else {
        command.arg("-an");
    }
    if kind == Media::Audio {
        command.arg("-vn");
    } else {
        command.args([
            "-map",
            if kind == Media::Video {
                "0:V:0"
            } else {
                "0:v:0"
            },
        ]);
        picture_args(preset, command);
    }
    if !preset.keep_metadata {
        command.args(["-map_metadata", "-1", "-map_chapters", "-1"]);
    }
    command.args(["-f", muxer(preset.format)]);
}

impl PreparedEngine for Encoder {
    fn write_output(&self, input: &Path, output: &Path, preset: &Preset) -> Result<(), String> {
        let mut command = command(&self.0);
        command
            .args([
                "-hide_banner",
                "-nostdin",
                "-nostats",
                "-v",
                "error",
                "-y",
                "-protocol_whitelist",
                "file",
                "-format_whitelist",
                INPUT_FORMATS,
                "-i",
            ])
            .arg(input);
        output_args(preset, &mut command);
        let mut child = command
            .arg(output)
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| "conversionFailed")?;
        let mut diagnostics = Vec::new();
        if let Some(stderr) = child.stderr.take() {
            let mut reader = io::BufReader::new(stderr);
            let mut chunk = [0; 1024];
            while let Ok(count) = reader.read(&mut chunk) {
                if count == 0 {
                    break;
                }
                diagnostics.extend_from_slice(&chunk[..count]);
                if diagnostics.len() > 4096 {
                    diagnostics.drain(..diagnostics.len() - 4096);
                }
            }
        }
        if !child.wait().map_err(|_| "conversionFailed")?.success() {
            let detail = String::from_utf8_lossy(&diagnostics);
            let last = detail.lines().rev().find(|line| !line.trim().is_empty());
            return Err(match last {
                Some(line) => format!(
                    "conversionFailed\n{}",
                    line.chars().take(220).collect::<String>()
                ),
                None => "conversionFailed".into(),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_a_cached_binary_that_differs_from_the_release_digest() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("ffmpeg");
        let asset = Asset {
            name: "test".into(),
            size: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        };
        fs::write(&path, b"abc").unwrap();
        assert!(verified(&path, &asset).unwrap());
        fs::write(&path, b"abd").unwrap();
        assert!(!verified(&path, &asset).unwrap());
    }
}
