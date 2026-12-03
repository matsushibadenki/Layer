//! Read-only LPTILE2 layout from lumapaint-formats/src/tile_container.rs.
//! Read visible tiles on demand so large projects do not require a full decode.
use super::{dimensions, invalid, one, opacity, paint, TILE_MAGIC};
use crate::vector_preview::{self, Size};
use serde::Deserialize;
use skia_safe::{
    images, AlphaType, BlendMode, Color, ColorType, Data, FilterMode, ImageInfo, Rect,
};
use std::{
    collections::{HashMap, HashSet},
    io::{self, Read, Seek, SeekFrom},
};

const HEADER: usize = 28;
const TILE: u32 = 256;
const MASK_BYTES: u32 = TILE * TILE;
const RGBA_BYTES: u32 = MASK_BYTES * 4;
const MAX_MANIFEST: u32 = 1024 * 1024;
const MAX_FILE: u64 = 512 * 1024 * 1024;

#[derive(Deserialize)]
struct Manifest {
    width: u32,
    height: u32,
    layers: Vec<Layer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Layer {
    visible: bool,
    opacity: f32,
    #[serde(default)]
    blend_mode: Blend,
    tiles: Vec<Tile>,
    #[serde(default)]
    off_canvas_tiles: Vec<Blob>,
    #[serde(default)]
    mask_tiles: Vec<Tile>,
    #[serde(default)]
    mask_enabled: bool,
    #[serde(default)]
    mask_inverted: bool,
    #[serde(default = "one")]
    mask_density: f32,
    edfx: Option<Blob>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
enum Blend {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    HardLight,
    Darken,
    Lighten,
    Difference,
    Exclusion,
}

impl Blend {
    fn skia(&self) -> BlendMode {
        match self {
            Self::Normal => BlendMode::SrcOver,
            Self::Multiply => BlendMode::Multiply,
            Self::Screen => BlendMode::Screen,
            Self::Overlay => BlendMode::Overlay,
            Self::HardLight => BlendMode::HardLight,
            Self::Darken => BlendMode::Darken,
            Self::Lighten => BlendMode::Lighten,
            Self::Difference => BlendMode::Difference,
            Self::Exclusion => BlendMode::Exclusion,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
struct Coord {
    x: u32,
    y: u32,
}

#[derive(Deserialize)]
struct Tile {
    coord: Coord,
    #[serde(flatten)]
    data: Blob,
}

#[derive(Deserialize)]
struct Blob {
    offset: u64,
    length: u32,
    checksum: u32,
}

impl Blob {
    fn validate(&self, cursor: &mut u64, length: u32, limit: u64) -> io::Result<()> {
        if self.offset != *cursor || self.length != length || length == 0 {
            return Err(invalid("Invalid LumaPaint tile reference"));
        }
        *cursor = cursor
            .checked_add(u64::from(length))
            .filter(|end| *end <= limit)
            .ok_or_else(|| invalid("LumaPaint tile reference exceeds payload"))?;
        Ok(())
    }

    fn read(
        &self,
        source: &mut (impl Read + Seek),
        base: u64,
        buffer: &mut [u8],
    ) -> io::Result<()> {
        source.seek(SeekFrom::Start(base + self.offset))?;
        source.read_exact(buffer)?;
        if crc32fast::hash(buffer) != self.checksum {
            return Err(invalid("Invalid LumaPaint tile checksum"));
        }
        Ok(())
    }
}

fn read_manifest(input: &mut impl Read, length: u64) -> io::Result<(Manifest, u64)> {
    if !(HEADER as u64..=MAX_FILE).contains(&length) {
        return Err(invalid("Invalid LumaPaint tile-container size"));
    }
    let mut header = [0; HEADER];
    input.read_exact(&mut header)?;
    let version = u32::from_le_bytes(header[8..12].try_into().unwrap());
    let manifest_bytes = u32::from_le_bytes(header[12..16].try_into().unwrap());
    let payload_len = u64::from_le_bytes(header[16..24].try_into().unwrap());
    let checksum = u32::from_le_bytes(header[24..28].try_into().unwrap());
    let base = HEADER as u64 + u64::from(manifest_bytes);
    if &header[..8] != TILE_MAGIC
        || !matches!(version, 1 | 2)
        || manifest_bytes > MAX_MANIFEST
        || base.checked_add(payload_len) != Some(length)
    {
        return Err(invalid("Invalid LumaPaint tile-container header"));
    }
    let mut manifest = vec![0; manifest_bytes as usize];
    input.read_exact(&mut manifest)?;
    if crc32fast::hash(&manifest) != checksum {
        return Err(invalid("Invalid LumaPaint manifest checksum"));
    }
    let manifest: Manifest = serde_json::from_slice(&manifest).map_err(io::Error::other)?;
    dimensions(manifest.width, manifest.height)?;
    let mut cursor = 0;
    for layer in &manifest.layers {
        opacity(layer.opacity)?;
        opacity(layer.mask_density)?;
        let check_tiles = |tiles: &[Tile], size: u32, cursor: &mut u64| -> io::Result<()> {
            let mut coords = HashSet::new();
            for tile in tiles {
                if tile.coord.x >= manifest.width.div_ceil(TILE)
                    || tile.coord.y >= manifest.height.div_ceil(TILE)
                    || !coords.insert(tile.coord)
                {
                    return Err(invalid("Invalid or duplicate LumaPaint tile coordinates"));
                }
                tile.data.validate(cursor, size, payload_len)?;
            }
            Ok(())
        };
        check_tiles(&layer.tiles, RGBA_BYTES, &mut cursor)?;
        for tile in &layer.off_canvas_tiles {
            tile.validate(&mut cursor, RGBA_BYTES, payload_len)?;
        }
        check_tiles(&layer.mask_tiles, MASK_BYTES, &mut cursor)?;
        if let Some(edfx) = &layer.edfx {
            if version != 2 || edfx.length > 256 * 1024 * 1024 {
                return Err(invalid("Invalid LumaPaint placed document reference"));
            }
            edfx.validate(&mut cursor, edfx.length, payload_len)?;
        }
    }
    if cursor != payload_len {
        return Err(invalid("Invalid LumaPaint tile payload length"));
    }
    Ok((manifest, base))
}

pub(super) fn render(mut input: impl Read + Seek, length: u64, size: Size) -> io::Result<Vec<u8>> {
    let (doc, base) = read_manifest(&mut input, length)?;
    let (width, height, scale) = size.fit(doc.width as f32, doc.height as f32)?;
    let mut surface = vector_preview::surface(width, height)?;
    let canvas = surface.canvas();
    canvas.clear(Color::TRANSPARENT);
    canvas.scale((scale, scale));
    let info = ImageInfo::new(
        (TILE as i32, TILE as i32),
        ColorType::RGBA8888,
        AlphaType::Unpremul,
        None,
    );
    let mut pixels = vec![0; RGBA_BYTES as usize];
    let mut mask = vec![255; MASK_BYTES as usize];
    let sampling = skia_safe::SamplingOptions::from(FilterMode::Linear);
    for layer in doc
        .layers
        .into_iter()
        .filter(|layer| layer.visible && layer.opacity > 0.0)
    {
        let masks: HashMap<_, _> = layer
            .mask_tiles
            .iter()
            .map(|tile| (tile.coord, &tile.data))
            .collect();
        let mut paint = paint(layer.opacity);
        paint
            .set_anti_alias(false)
            .set_blend_mode(layer.blend_mode.skia());
        for tile in layer.tiles {
            tile.data.read(&mut input, base, &mut pixels)?;
            if layer.mask_enabled {
                if let Some(data) = masks.get(&tile.coord) {
                    data.read(&mut input, base, &mut mask)?;
                } else {
                    mask.fill(255);
                }
                for (rgba, sample) in pixels.chunks_exact_mut(4).zip(&mask) {
                    let coverage = f32::from(*sample) / 255. * layer.mask_density;
                    let coverage = if layer.mask_inverted {
                        1. - coverage
                    } else {
                        coverage
                    };
                    rgba[3] = (f32::from(rgba[3]) * coverage).round() as u8;
                }
            }
            let image = images::raster_from_data(&info, Data::new_copy(&pixels), TILE as usize * 4)
                .ok_or_else(|| invalid("Could not decode LumaPaint raster tile"))?;
            let x = tile.coord.x * TILE;
            let y = tile.coord.y * TILE;
            let w = (doc.width - x).min(TILE) as f32;
            let h = (doc.height - y).min(TILE) as f32;
            let src = Rect::from_wh(w, h);
            let dst = Rect::from_xywh(x as f32, y as f32, w, h);
            canvas.draw_image_rect_with_sampling_options(
                &image,
                Some((&src, skia_safe::canvas::SrcRectConstraint::Strict)),
                dst,
                sampling,
                &paint,
            );
        }
    }
    vector_preview::encode_png(&surface.image_snapshot())
}
