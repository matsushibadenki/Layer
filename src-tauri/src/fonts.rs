use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::{io::Write, path::Path, time::Duration};
use tauri::{AppHandle, Manager};
use tokio::sync::Mutex;

#[derive(Deserialize)]
struct Font {
    id: String,
    url: String,
    bytes: usize,
    sha256: String,
    #[serde(skip)]
    download: Mutex<()>,
}

pub struct Catalog(Vec<Font>);

impl Default for Catalog {
    fn default() -> Self {
        Self(
            serde_json::from_str(include_str!("../../ui/noto-fonts.json"))
                .expect("Invalid bundled Noto catalog"),
        )
    }
}

impl Font {
    fn matches(&self, data: &[u8]) -> bool {
        data.len() == self.bytes
            && openssl::sha::sha256(data)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
                == self.sha256
    }

    async fn load(&self, folder: &Path) -> Result<Vec<u8>> {
        let _guard = self.download.lock().await;
        let path = folder.join(format!("{}-{}.ttf", self.id, &self.sha256[..16]));
        if tokio::fs::metadata(&path)
            .await
            .is_ok_and(|m| m.len() == self.bytes as u64)
        {
            let cached = tokio::fs::read(&path).await?;
            if self.matches(&cached) {
                return Ok(cached);
            }
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .build()?;
        let mut response = client.get(&self.url).send().await?.error_for_status()?;
        let mut data = Vec::with_capacity(self.bytes);
        while let Some(chunk) = response.chunk().await? {
            ensure!(data.len() + chunk.len() <= self.bytes, "Invalid font size");
            data.extend_from_slice(&chunk);
        }
        ensure!(self.matches(&data), "Font checksum mismatch");
        tokio::fs::create_dir_all(folder).await?;
        let mut pending = tempfile::NamedTempFile::new_in(folder)?;
        pending.write_all(&data)?;
        pending.persist(path)?;
        Ok(data)
    }
}

async fn read(app: AppHandle, id: &str) -> Result<Vec<u8>> {
    let catalog = app.state::<Catalog>();
    let font = catalog
        .0
        .iter()
        .find(|font| font.id == id)
        .context("Unknown font")?;
    font.load(&app.path().app_cache_dir()?.join("fonts")).await
}

pub fn serve(
    ctx: tauri::UriSchemeContext<'_, tauri::Wry>,
    request: tauri::http::Request<Vec<u8>>,
    responder: tauri::UriSchemeResponder,
) {
    let app = ctx.app_handle().clone();
    let id = request.uri().path().trim_start_matches('/').to_owned();
    tauri::async_runtime::spawn(async move {
        let result = read(app, &id).await;
        let response = tauri::http::Response::builder()
            .status(if result.is_ok() { 200 } else { 503 })
            .header("Content-Type", "font/ttf")
            .header("Access-Control-Allow-Origin", "*")
            .header("Cache-Control", "no-store")
            .body(result.unwrap_or_default())
            .unwrap();
        responder.respond(response);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_has_pinned_faces_for_each_supported_language() {
        let catalog = Catalog::default();
        for family in ["sans", "serif"] {
            for locale in ["en", "ja", "zh-CN"] {
                let id = format!("{family}-{locale}");
                let face = catalog.0.iter().find(|face| face.id == id).unwrap();
                assert!(face
                    .url
                    .starts_with("https://raw.githubusercontent.com/google/fonts/"));
                assert_eq!(face.url.split('/').nth(5).unwrap().len(), 40);
                assert_eq!(face.sha256.len(), 64);
                assert!(!face.matches(b"partial download"));
            }
        }
    }
}
