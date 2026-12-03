use crate::windows::{self, Browsers};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};
use tokio::sync::Semaphore;

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Media {
    Audio,
    Video,
    Image,
}

pub(crate) fn input_kind(path: &Path) -> Option<Media> {
    use Media::*;
    Some(
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "aac" | "aif" | "aiff" | "amr" | "ape" | "caf" | "flac" | "m4a" | "mp3" | "oga"
            | "ogg" | "opus" | "wav" | "wma" | "wv" => Audio,
            "3gp" | "avi" | "flv" | "m2ts" | "m4v" | "mkv" | "mov" | "mp4" | "mpeg" | "mpg"
            | "ogv" | "ts" | "webm" | "wmv" => Video,
            "apng" | "avif" | "bmp" | "gif" | "heic" | "heif" | "ico" | "jpeg" | "jpg" | "jxl"
            | "png" | "tif" | "tiff" | "webp" => Image,
            _ => return None,
        },
    )
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Format {
    Mp3,
    M4a,
    Wav,
    Flac,
    Opus,
    Mp4,
    Webm,
    Mov,
    Jpeg,
    Png,
    Tiff,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FormatOptions {
    format: Format,
    kind: Media,
    audio_bitrate: bool,
    quality: bool,
    speed: bool,
}

impl Format {
    const ALL: [Self; 11] = [
        Self::Mp3,
        Self::M4a,
        Self::Wav,
        Self::Flac,
        Self::Opus,
        Self::Mp4,
        Self::Webm,
        Self::Mov,
        Self::Jpeg,
        Self::Png,
        Self::Tiff,
    ];

    pub(crate) fn kind(self) -> Media {
        match self {
            Self::Mp3 | Self::M4a | Self::Wav | Self::Flac | Self::Opus => Media::Audio,
            Self::Mp4 | Self::Webm | Self::Mov => Media::Video,
            Self::Jpeg | Self::Png | Self::Tiff => Media::Image,
        }
    }

    fn options(self) -> FormatOptions {
        FormatOptions {
            format: self,
            kind: self.kind(),
            audio_bitrate: self.uses_audio_bitrate(),
            quality: matches!(self, Self::Mp4 | Self::Webm | Self::Jpeg),
            speed: matches!(self, Self::Mp4 | Self::Webm),
        }
    }

    pub(crate) fn extension(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::M4a => "m4a",
            Self::Wav => "wav",
            Self::Flac => "flac",
            Self::Opus => "opus",
            Self::Mp4 => "mp4",
            Self::Webm => "webm",
            Self::Mov => "mov",
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Tiff => "tiff",
        }
    }

    pub(crate) fn uses_audio_bitrate(self) -> bool {
        matches!(
            self,
            Self::Mp3 | Self::M4a | Self::Opus | Self::Mp4 | Self::Webm
        )
    }
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Speed {
    Fast,
    #[default]
    Balanced,
    Slow,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Preset {
    id: String,
    name: String,
    pub(crate) format: Format,
    pub(crate) bitrate: Option<u16>,
    pub(crate) sample_rate: Option<u32>,
    pub(crate) channels: Option<u8>,
    pub(crate) width: Option<u16>,
    pub(crate) height: Option<u16>,
    pub(crate) fps: Option<f32>,
    pub(crate) quality: u8,
    pub(crate) speed: Speed,
    pub(crate) keep_audio: bool,
    pub(crate) keep_metadata: bool,
}

impl Default for Preset {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            format: Format::Mp3,
            bitrate: None,
            sample_rate: None,
            channels: None,
            width: None,
            height: None,
            fps: None,
            quality: 80,
            speed: Speed::Balanced,
            keep_audio: true,
            keep_metadata: true,
        }
    }
}

impl Preset {
    fn validate(&mut self) -> Result<(), String> {
        self.name = self.name.trim().to_owned();
        let valid = !self.name.is_empty()
            && self.name.chars().count() <= 64
            && !self.name.chars().any(char::is_control)
            && self.bitrate.is_none_or(|n| (16..=320).contains(&n))
            && self
                .sample_rate
                .is_none_or(|n| (8_000..=192_000).contains(&n))
            && self.channels.is_none_or(|n| (1..=2).contains(&n))
            && self.width.is_none_or(|n| (16..=8192).contains(&n))
            && self.height.is_none_or(|n| (16..=8192).contains(&n))
            && self.fps.is_none_or(|n| (1.0..=240.0).contains(&n))
            && (1..=100).contains(&self.quality);
        valid
            .then_some(())
            .ok_or_else(|| "conversionInvalidPreset".into())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    auto_download: bool,
    presets: Vec<Preset>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            auto_download: true,
            presets: [
                ("mp3", "MP3 · 192 kbps", Format::Mp3, None, None),
                ("wav", "WAV · PCM 16-bit", Format::Wav, None, None),
                (
                    "mp4",
                    "MP4 · H.264 1080p",
                    Format::Mp4,
                    Some(1920),
                    Some(1080),
                ),
                ("webm", "WebM · VP9", Format::Webm, None, None),
                ("jpeg", "JPEG · 85%", Format::Jpeg, None, None),
                ("png", "PNG", Format::Png, None, None),
            ]
            .into_iter()
            .map(|(id, name, format, width, height)| Preset {
                id: id.into(),
                name: name.into(),
                format,
                width,
                height,
                quality: if id == "jpeg" { 85 } else { 80 },
                ..Preset::default()
            })
            .collect(),
        }
    }
}

const MAX_PRESETS: usize = 64;
const MAX_CONFIG_BYTES: u64 = 256 * 1024;
const CONFIG_ERROR: &str = "conversionSettingsFailed";

/// An engine may prepare a local executable or return an in-process encoder.
#[async_trait]
pub(crate) trait Engine: Send + Sync {
    fn status(&self, app: &AppHandle) -> EngineStatus;

    async fn prepare(
        &self,
        app: &AppHandle,
        allow_download: bool,
    ) -> Result<Box<dyn PreparedEngine>, String>;
}

pub(crate) trait PreparedEngine: Send {
    /// Overwrite the staged file using the format and options in `preset`.
    fn write_output(&self, input: &Path, output: &Path, preset: &Preset) -> Result<(), String>;
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EngineStatus {
    pub(crate) name: &'static str,
    pub(crate) supported: bool,
    pub(crate) installed: bool,
    pub(crate) downloadable: bool,
    pub(crate) version: Option<&'static str>,
}

pub(crate) const ENGINE_DOWNLOAD: &str = "conversion-engine-download";

#[derive(Clone, Serialize)]
pub(crate) struct DownloadProgress {
    pub(crate) received: u64,
    pub(crate) total: u64,
}

pub(crate) struct State {
    engine: Box<dyn Engine>,
    settings: Mutex<()>,
    encoder: Arc<Semaphore>,
}

impl State {
    pub(crate) fn new(engine: impl Engine + 'static) -> Self {
        Self {
            engine: Box::new(engine),
            settings: Mutex::new(()),
            encoder: Arc::new(Semaphore::new(1)),
        }
    }
}

fn config_file(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app
        .path()
        .app_config_dir()
        .map_err(|_| CONFIG_ERROR)?
        .join("conversion.json"))
}

fn load(path: &Path) -> Result<Settings, String> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Settings::default()),
        Err(_) => return Err(CONFIG_ERROR.into()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| CONFIG_ERROR)?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(CONFIG_ERROR.into());
    }
    let mut settings: Settings = serde_json::from_slice(&bytes).map_err(|_| CONFIG_ERROR)?;
    if settings.presets.len() > MAX_PRESETS {
        return Err(CONFIG_ERROR.into());
    }
    for preset in &mut settings.presets {
        preset.validate().map_err(|_| CONFIG_ERROR)?;
    }
    Ok(settings)
}

fn save(path: &Path, settings: &Settings) -> Result<(), String> {
    let parent = path.parent().ok_or(CONFIG_ERROR)?;
    fs::create_dir_all(parent).map_err(|_| CONFIG_ERROR)?;
    let mut pending = tempfile::NamedTempFile::new_in(parent).map_err(|_| CONFIG_ERROR)?;
    serde_json::to_writer_pretty(&mut pending, settings).map_err(|_| CONFIG_ERROR)?;
    pending.flush().map_err(|_| CONFIG_ERROR)?;
    pending.as_file().sync_all().map_err(|_| CONFIG_ERROR)?;
    pending.persist(path).map_err(|_| CONFIG_ERROR)?;
    Ok(())
}

fn change(
    app: &AppHandle,
    update: impl FnOnce(&mut Settings) -> Result<(), String>,
) -> Result<(), String> {
    let state = app.state::<State>();
    let _guard = state.settings.lock().map_err(|_| CONFIG_ERROR)?;
    let path = config_file(app)?;
    let mut settings = load(&path)?;
    update(&mut settings)?;
    save(&path, &settings)?;
    let _ = app.emit("conversion-settings-changed", ());
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    #[serde(flatten)]
    settings: Settings,
    formats: Vec<FormatOptions>,
    engine: EngineStatus,
    platform: &'static str,
    arch: &'static str,
}

#[tauri::command]
pub(crate) fn conversion_settings(app: AppHandle) -> Result<View, String> {
    let settings = load(&config_file(&app)?)?;
    Ok(View {
        settings,
        formats: Format::ALL.into_iter().map(Format::options).collect(),
        engine: app.state::<State>().engine.status(&app),
        platform: std::env::consts::OS,
        arch: std::env::consts::ARCH,
    })
}

#[tauri::command]
pub(crate) fn set_conversion_auto_download(app: AppHandle, enabled: bool) -> Result<(), String> {
    change(&app, |settings| {
        settings.auto_download = enabled;
        Ok(())
    })
}

#[tauri::command]
pub(crate) async fn install_conversion_engine(app: AppHandle) -> Result<(), String> {
    app.state::<State>().engine.prepare(&app, true).await?;
    let _ = app.emit("conversion-settings-changed", ());
    Ok(())
}

#[tauri::command]
pub(crate) fn save_conversion_preset(app: AppHandle, mut preset: Preset) -> Result<String, String> {
    preset.validate()?;
    let id = if preset.id.is_empty() {
        uuid::Uuid::new_v4().to_string()
    } else {
        preset.id.clone()
    };
    change(&app, |settings| {
        if preset.id.is_empty() {
            if settings.presets.len() >= MAX_PRESETS {
                return Err("conversionPresetLimit".into());
            }
            preset.id = id.clone();
            settings.presets.push(preset);
        } else {
            *settings
                .presets
                .iter_mut()
                .find(|prior| prior.id == id)
                .ok_or("missing")? = preset;
        }
        Ok(())
    })?;
    Ok(id)
}

#[tauri::command]
pub(crate) fn delete_conversion_preset(app: AppHandle, id: String) -> Result<(), String> {
    change(&app, |settings| {
        let index = settings
            .presets
            .iter()
            .position(|p| p.id == id)
            .ok_or("missing")?;
        settings.presets.remove(index);
        Ok(())
    })
}

#[tauri::command]
pub(crate) async fn convert_media_file(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
    preset_id: String,
) -> Result<String, String> {
    let label = window.label();
    let owner = windows::owner(label);
    let (_, document) = app.state::<Browsers>().tab(owner, None)?;
    let kind = {
        let document = document.lock().map_err(|_| "missing")?;
        if label != owner
            && (document.inspector != "floating"
                || document.selection.as_slice() != [path.as_str()])
        {
            return Err("missing".into());
        }
        document
            .entries
            .iter()
            .find(|entry| entry.path == path && (document.hidden || !entry.hidden))
            .and_then(|entry| entry.conversion_kind)
            .ok_or("missing")?
    };
    let source = PathBuf::from(path);
    let input = crate::local_path::canonical(&source).map_err(|_| "missing")?;
    let fingerprint = input_version(&source)?;
    let settings = load(&config_file(&app)?)?;
    let preset = settings
        .presets
        .into_iter()
        .find(|p| p.id == preset_id)
        .ok_or("missing")?;
    // Video may also be the source of an audio-only output.
    if preset.format.kind() != kind
        && !(kind == Media::Video && preset.format.kind() == Media::Audio)
    {
        return Err("conversionInvalidPreset".into());
    }
    let state = app.state::<State>();
    let permit = state
        .encoder
        .clone()
        .try_acquire_owned()
        .map_err(|_| "conversionBusy")?;
    let engine = state.engine.prepare(&app, settings.auto_download).await?;
    let _ = app.emit("conversion-settings-changed", ());
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        if input_version(&source)? != fingerprint
            || crate::local_path::canonical(&source).map_err(|_| "missing")? != input
        {
            return Err("missing".into());
        }
        encode(engine.as_ref(), &input, &preset)
    })
    .await
    .map_err(|_| "conversionFailed".to_owned())?
}

fn input_version(
    path: &Path,
) -> Result<
    (
        Option<crate::permissions::Permissions>,
        u64,
        Option<std::time::SystemTime>,
    ),
    String,
> {
    let metadata = fs::symlink_metadata(path).map_err(|_| "missing")?;
    if !metadata.is_file() {
        return Err("missing".into());
    }
    Ok((
        crate::permissions::read(&metadata),
        metadata.len(),
        metadata.modified().ok(),
    ))
}

fn encode(engine: &dyn PreparedEngine, input: &Path, preset: &Preset) -> Result<String, String> {
    let parent = input.parent().ok_or("conversionWriteFailed")?;
    let temporary = tempfile::Builder::new()
        .prefix(".layer-conversion-")
        .suffix(&format!(".{}", preset.format.extension()))
        .tempfile_in(parent)
        .map_err(|_| "conversionWriteFailed")?;
    engine.write_output(input, temporary.path(), preset)?;
    if !std::fs::metadata(temporary.path()).is_ok_and(|metadata| metadata.len() > 0) {
        return Err("conversionFailed".into());
    }
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("conversionWriteFailed")?;
    persist_output(temporary, parent, stem, preset.format.extension())
}

fn persist_output(
    mut pending: tempfile::NamedTempFile,
    directory: &Path,
    stem: &str,
    extension: &str,
) -> Result<String, String> {
    for index in 1..=999 {
        let name = if index == 1 {
            format!("{stem}.{extension}")
        } else {
            format!("{stem} ({index}).{extension}")
        };
        match pending.persist_noclobber(directory.join(&name)) {
            Ok(_) => return Ok(name),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                pending = error.file
            }
            Err(_) => return Err("conversionWriteFailed".into()),
        }
    }
    Err("conversionWriteFailed".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestEncoder {
        fail: bool,
    }

    impl PreparedEngine for TestEncoder {
        fn write_output(&self, input: &Path, output: &Path, preset: &Preset) -> Result<(), String> {
            assert_ne!(input, output);
            assert_eq!(
                output.extension().and_then(|extension| extension.to_str()),
                Some(preset.format.extension()),
            );
            fs::write(output, b"test output").unwrap();
            if self.fail {
                return Err("conversionFailed".into());
            }
            Ok(())
        }
    }

    #[test]
    fn a_replacement_engine_writes_only_to_staging_until_it_succeeds() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source.png");
        fs::write(&path, b"original").unwrap();
        let preset = Preset {
            format: Format::Png,
            ..Preset::default()
        };
        assert!(encode(&TestEncoder { fail: true }, &path, &preset).is_err());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);

        let name = encode(&TestEncoder { fail: false }, &path, &preset).unwrap();
        assert_eq!(name, "source (2).png");
        assert_eq!(
            fs::read(directory.path().join(name)).unwrap(),
            b"test output"
        );
        assert_eq!(fs::read(path).unwrap(), b"original");
    }

    #[test]
    fn saves_empty_presets_and_auto_download_choice() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("conversion.json");
        assert!(!load(&path).unwrap().presets.is_empty());
        save(
            &path,
            &Settings {
                auto_download: false,
                presets: Vec::new(),
            },
        )
        .unwrap();
        let state = load(&path).unwrap();
        assert!(!state.auto_download);
        assert!(state.presets.is_empty());
    }

    #[test]
    fn output_never_replaces_source_or_a_previous_result() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("素材.png"), "original").unwrap();
        fs::write(directory.path().join("素材 (2).png"), "older result").unwrap();
        let mut file = tempfile::NamedTempFile::new_in(directory.path()).unwrap();
        file.write_all(b"converted").unwrap();
        assert_eq!(
            persist_output(file, directory.path(), "素材", "png").unwrap(),
            "素材 (3).png",
        );
        assert_eq!(
            fs::read(directory.path().join("素材.png")).unwrap(),
            b"original"
        );
        assert_eq!(
            fs::read(directory.path().join("素材 (2).png")).unwrap(),
            b"older result"
        );
    }
}
