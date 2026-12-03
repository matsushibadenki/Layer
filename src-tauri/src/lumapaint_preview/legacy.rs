//! DocumentState projection from lumapaint-formats/src/native.rs and the page
//! compositing order in lumapaint-renderer/src/thumbnails.rs.
use super::{dimensions, encode, invalid, one, opacity, paint};
use crate::vector_preview::{self, Size};
use serde::Deserialize;
use skia_safe::{paint::Style, BlendMode, Canvas, Color, PathBuilder};
use std::io::{self, Read};

const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_STROKE_POINTS: usize = 250_000;
const MAX_SVG_LAYERS: usize = 16;
const MAX_SVG_TOTAL_BYTES: usize = 6 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    format: String,
    version: u32,
    width: u32,
    height: u32,
    #[serde(default)]
    canvas_color: Option<CanvasColor>,
    #[serde(default)]
    color_mode: ColorMode,
    layer_visible: bool,
    layer_opacity: Option<f32>,
    paint_source: Option<String>,
    #[serde(default)]
    strokes: Vec<Stroke>,
    #[serde(default)]
    svg_layers: Vec<Layer>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
enum CanvasColor {
    #[default]
    White,
    Transparent,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
enum ColorMode {
    Grayscale,
    #[default]
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Layer {
    visible: bool,
    source: String,
    #[serde(default = "one")]
    opacity: f32,
    #[serde(default)]
    mask_enabled: bool,
    #[serde(default)]
    mask_inverted: bool,
    #[serde(default = "one")]
    mask_density: f32,
}

impl Layer {
    fn alpha(&self) -> io::Result<f32> {
        let mask = opacity(self.mask_density)?;
        let factor = match (self.mask_enabled, self.mask_inverted) {
            (false, _) => 1.0,
            (true, false) => mask,
            (true, true) => 1.0 - mask,
        };
        Ok(opacity(self.opacity)? * factor)
    }
}

#[derive(Deserialize)]
struct Stroke {
    brush: Brush,
    points: Vec<Point>,
    #[serde(default)]
    eraser: bool,
    #[serde(default)]
    clear: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Brush {
    size: f32,
    color: [u8; 3],
    #[serde(default = "one")]
    opacity: f32,
    #[serde(default = "one")]
    alpha: f32,
}

#[derive(Deserialize)]
struct Point {
    x: f32,
    y: f32,
}

pub(super) fn render(input: impl Read, length: u64, size: Size) -> io::Result<Vec<u8>> {
    if length > MAX_FILE_BYTES {
        return Err(invalid("LumaPaint document exceeds the preview limit"));
    }
    let mut bytes = Vec::new();
    input.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != length {
        return Err(invalid("LumaPaint document length changed"));
    }
    let doc: Document = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    drop(bytes);
    if doc.format != "LumaPaint" || doc.version != 1 {
        return Err(invalid("Unsupported LumaPaint document version"));
    }
    dimensions(doc.width, doc.height)?;
    if doc.svg_layers.len() > MAX_SVG_LAYERS
        || doc
            .svg_layers
            .iter()
            .map(|layer| layer.source.len())
            .sum::<usize>()
            > MAX_SVG_TOTAL_BYTES
    {
        return Err(invalid("LumaPaint project exceeds the SVG layer budget"));
    }
    if doc
        .strokes
        .iter()
        .map(|stroke| stroke.points.len())
        .sum::<usize>()
        > MAX_STROKE_POINTS
    {
        return Err(invalid("LumaPaint brush preview exceeds the point limit"));
    }

    let (width, height, scale) = size.fit(doc.width as f32, doc.height as f32)?;
    let mut surface = vector_preview::surface(width, height)?;
    let canvas = surface.canvas();
    canvas.clear(Color::TRANSPARENT);
    let root_alpha = opacity(doc.layer_opacity.unwrap_or(1.0))?;
    if doc.layer_visible && root_alpha > 0.0 {
        canvas.save_layer_alpha_f(None, root_alpha);
        if matches!(doc.canvas_color.unwrap_or_default(), CanvasColor::White) {
            canvas.draw_color(Color::WHITE, BlendMode::SrcOver);
        }
        // Keep erasing within the paint layer, leaving the paper below intact.
        canvas.save_layer_alpha_f(None, 1.0);
        if let Some(source) = doc.paint_source {
            vector_preview::paint_layer(&source, canvas, width, height, 1.0)?;
        }
        canvas.save();
        canvas.scale((scale, scale));
        for stroke in doc.strokes {
            draw_stroke(canvas, stroke)?;
        }
        canvas.restore();
        canvas.restore();
        canvas.restore();
    }
    for layer in doc.svg_layers.into_iter().filter(|layer| layer.visible) {
        let alpha = layer.alpha()?;
        if alpha > 0.0 {
            vector_preview::paint_layer(&layer.source, canvas, width, height, alpha)?;
        }
    }
    encode(
        &surface.image_snapshot(),
        matches!(doc.color_mode, ColorMode::Grayscale),
    )
}

// The low-cost poster preview approximates the editable brush stream with its
// stored outline width and color. Saved SVG paint layers keep their appearance.
fn draw_stroke(canvas: &Canvas, stroke: Stroke) -> io::Result<()> {
    if stroke.clear || stroke.points.is_empty() {
        return Ok(());
    }
    let brush = stroke.brush;
    if !(1.0..=512.0).contains(&brush.size)
        || stroke.points.iter().any(|p| {
            p.x.abs() >= 100_000.0 || p.y.abs() >= 100_000.0 || !p.x.is_finite() || !p.y.is_finite()
        })
    {
        return Err(invalid("Invalid LumaPaint brush geometry"));
    }
    let mut paint = paint(1.0);
    paint.set_color(Color::from_rgb(
        brush.color[0],
        brush.color[1],
        brush.color[2],
    ));
    paint.set_alpha_f(opacity(brush.alpha)? * opacity(brush.opacity)?);
    if stroke.eraser {
        paint.set_blend_mode(BlendMode::DstOut);
    }
    let first = &stroke.points[0];
    if stroke.points.len() == 1 {
        canvas.draw_circle((first.x, first.y), brush.size * 0.5, &paint);
    } else {
        let mut path = PathBuilder::new();
        path.move_to((first.x, first.y));
        for point in &stroke.points[1..] {
            path.line_to((point.x, point.y));
        }
        paint
            .set_style(Style::Stroke)
            .set_stroke_width(brush.size)
            .set_stroke_cap(skia_safe::paint::Cap::Round)
            .set_stroke_join(skia_safe::paint::Join::Round);
        canvas.draw_path(&path.detach(), &paint);
    }
    Ok(())
}
