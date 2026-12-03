//! Read-only adapters for LumaPaint's native formats. Only saved artwork is
//! mapped into the preview: editor state and attached services stay outside.
mod legacy;
mod tiled;

use crate::vector_preview::{self, Size};
use skia_safe::{Color, Image, Paint};
use std::io::{self, Read, Seek, SeekFrom};

const TILE_MAGIC: &[u8; 8] = b"LPTILE2\0";
const MAX_DIMENSION: u32 = 8192;

pub(super) fn render(mut file: impl Read + Seek, length: u64, size: Size) -> io::Result<Vec<u8>> {
    let mut signature = [0; 8];
    file.read_exact(&mut signature)?;
    file.seek(SeekFrom::Start(0))?;
    if &signature == TILE_MAGIC {
        tiled::render(file, length, size)
    } else {
        legacy::render(file, length, size)
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn dimensions(width: u32, height: u32) -> io::Result<()> {
    if (1..=MAX_DIMENSION).contains(&width) && (1..=MAX_DIMENSION).contains(&height) {
        Ok(())
    } else {
        Err(invalid("Invalid LumaPaint canvas dimensions"))
    }
}

fn one() -> f32 {
    1.0
}

fn opacity(value: f32) -> io::Result<f32> {
    if (0.0..=1.0).contains(&value) {
        Ok(value)
    } else {
        Err(invalid("Invalid LumaPaint opacity"))
    }
}

fn paint(alpha: f32) -> Paint {
    let mut paint = Paint::default();
    paint.set_anti_alias(true).set_alpha_f(alpha);
    paint
}

fn encode(image: &Image, grayscale: bool) -> io::Result<Vec<u8>> {
    if !grayscale {
        return vector_preview::encode_png(image);
    }
    let mut surface = vector_preview::surface(image.width() as u32, image.height() as u32)?;
    surface.canvas().clear(Color::TRANSPARENT);
    let mut paint = Paint::default();
    // Preserve the coverage channel while converting the stored grayscale document.
    paint.set_color_filter(skia_safe::color_filters::matrix_row_major(
        &[
            0.2126, 0.7152, 0.0722, 0., 0., 0.2126, 0.7152, 0.0722, 0., 0., 0.2126, 0.7152, 0.0722,
            0., 0., 0., 0., 0., 1., 0.,
        ],
        None,
    ));
    surface.canvas().draw_image(image, (0., 0.), Some(&paint));
    vector_preview::encode_png(&surface.image_snapshot())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Cursor;

    fn image(data: Vec<u8>) -> image::RgbaImage {
        image::load_from_memory(&data).unwrap().into_rgba8()
    }

    #[test]
    fn json_project_renders_its_saved_artwork_in_layer_order() {
        let red = r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="32">
            <path d="M0 0 H64 V32 H0 Z" fill="red"/>
        </svg>"#;
        let blue = r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="32">
            <path d="M0 0 H64 C64 32 0 32 0 0 Z" fill="blue"/>
        </svg>"#;
        let data = serde_json::to_vec(&json!({
            "format":"LumaPaint", "version":1, "width":64, "height":32,
            "canvasColor":"transparent", "layerVisible":false, "strokes":[],
            "pages":{"active":1,"pages":[{"id":"other","content":{"svgLayers":[]}},{"id":"active","content":null}]},
            "svgLayers":[{"visible":true,"source":red},{"visible":false,"source":red},
                         {"visible":true,"opacity":0.5,"source":blue}]
        })).unwrap();
        let pixels = image(render(Cursor::new(&data), data.len() as u64, Size::Thumbnail).unwrap());
        assert_eq!(pixels.dimensions(), (320, 160));
        let composite = pixels.get_pixel(160, 45).0;
        assert!((125..=130).contains(&composite[0]) && (125..=130).contains(&composite[2]));
        assert_eq!(pixels.get_pixel(160, 145).0, [255, 0, 0, 255]);
    }

    #[test]
    fn tile_container_preserves_sparse_transparency_and_masks() {
        let mut pixels = vec![0_u8; 256 * 256 * 4];
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.copy_from_slice(&[50, 150, 200, 255]);
        }
        let mask = vec![128_u8; 256 * 256];
        let reference = |offset: usize, bytes: &[u8]| {
            json!({
                "coord":{"x":0,"y":0}, "offset":offset,"length":bytes.len(),"checksum":crc32fast::hash(bytes)
            })
        };
        let manifest = serde_json::to_vec(&json!({
            "width":512,"height":256,"layers":[{
                "id":"raster","name":"Raster","visible":true,"opacity":0.5,
                "maskEnabled":true,"maskDensity":1.0,
                "tiles":[reference(0,&pixels)],"maskTiles":[reference(pixels.len(),&mask)]
            }]
        }))
        .unwrap();
        let mut doc = TILE_MAGIC.to_vec();
        doc.extend_from_slice(&1_u32.to_le_bytes());
        doc.extend_from_slice(&(manifest.len() as u32).to_le_bytes());
        doc.extend_from_slice(&((pixels.len() + mask.len()) as u64).to_le_bytes());
        doc.extend_from_slice(&crc32fast::hash(&manifest).to_le_bytes());
        doc.extend_from_slice(&manifest);
        doc.extend_from_slice(&pixels);
        doc.extend_from_slice(&mask);
        let result = image(render(Cursor::new(&doc), doc.len() as u64, Size::Thumbnail).unwrap());
        assert_eq!(result.dimensions(), (320, 160));
        assert_eq!(result.get_pixel(100, 100).0[3], 64);
        assert_eq!(result.get_pixel(220, 100).0[3], 0);
        let index = doc.len() - 1;
        doc[index] ^= 1;
        assert!(render(Cursor::new(&doc), doc.len() as u64, Size::Thumbnail).is_err());
    }
}
