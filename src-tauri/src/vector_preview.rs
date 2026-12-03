//! Read-only vector previews. File adapters decode into a normalized SVG tree;
//! the view and the thumbnail share the same renderer and resource policy.
use flate2::read::MultiGzDecoder;
use image::{ImageFormat, ImageReader};
use resvg::{tiny_skia, usvg};
use std::{
    io::{self, Cursor, Read},
    path::Path,
    sync::{Arc, Mutex, OnceLock},
};

const MAX_SOURCE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_EMBEDDED_PIXELS: u64 = 8 * 1024 * 1024;
const MAX_XML_NODES: u32 = 50_000;
const MAX_XML_DEPTH: usize = 128;
pub(crate) const MIME: &str = "image/png";

#[derive(Clone, Copy)]
pub(crate) enum Format {
    Svg,
    Svgz,
}

impl Format {
    pub(crate) fn for_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "svg" => Some(Self::Svg),
            "svgz" => Some(Self::Svgz),
            _ => None,
        }
    }

    fn decode(self, input: impl Read) -> io::Result<String> {
        let mut bounded = input.take(MAX_SOURCE_BYTES + 1);
        let mut bytes = Vec::new();
        match self {
            Self::Svg => bounded.read_to_end(&mut bytes),
            Self::Svgz => MultiGzDecoder::new(bounded)
                .take(MAX_SOURCE_BYTES + 1)
                .read_to_end(&mut bytes),
        }?;
        if bytes.len() as u64 > MAX_SOURCE_BYTES {
            return Err(invalid("SVG exceeds the preview source limit"));
        }
        String::from_utf8(bytes).map_err(|error| invalid(error.to_string()))
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Size {
    Viewer,
    Column,
    Thumbnail,
}

impl Size {
    fn bounds(self) -> (u32, u32) {
        match self {
            Self::Viewer => (2048, 2048),
            Self::Column => (1280, 1024),
            Self::Thumbnail => (320, 200),
        }
    }

    pub(super) fn fit(self, width: f32, height: f32) -> io::Result<(u32, u32, f32)> {
        let (max_width, max_height) = self.bounds();
        let scale = (max_width as f32 / width).min(max_height as f32 / height);
        if !scale.is_finite() || scale <= 0.0 {
            return Err(invalid("Preview viewport is out of range"));
        }
        Ok((
            ((width * scale).round() as u32).clamp(1, max_width),
            ((height * scale).round() as u32).clamp(1, max_height),
            scale,
        ))
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub(crate) fn render(
    format: Format,
    input: impl Read,
    file_bytes: u64,
    size: Size,
) -> io::Result<Vec<u8>> {
    if file_bytes > MAX_SOURCE_BYTES {
        return Err(invalid("SVG exceeds the preview source limit"));
    }
    let source = format.decode(input)?;
    let tree = parse(&source)?;
    let original = tree.size();
    let (width, height, scale) = size.fit(original.width(), original.height())?;
    draw(&tree, scale, width, height)
}

fn parse(source: &str) -> io::Result<usvg::Tree> {
    let xml = roxmltree::Document::parse_with_options(
        source,
        roxmltree::ParsingOptions {
            nodes_limit: MAX_XML_NODES,
            ..Default::default()
        },
    )
    .map_err(|err| invalid(err.to_string()))?;
    let root = xml.root_element();
    if root.tag_name().name() != "svg" {
        return Err(invalid("Preview input has no SVG root"));
    }
    if xml
        .descendants()
        .any(|node| node.ancestors().take(MAX_XML_DEPTH + 1).count() > MAX_XML_DEPTH)
    {
        return Err(invalid("SVG nesting exceeds the preview limit"));
    }

    // As in LumaPaint's parsed_text.rs, never resolve a file path or a URL.
    let remaining = Mutex::new(MAX_EMBEDDED_PIXELS);
    let default_data_resolver = usvg::ImageHrefResolver::default_data_resolver();
    let mut options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            resolve_data: Box::new(move |mime, bytes, options| {
                let format = match mime {
                    "image/png" => ImageFormat::Png,
                    "image/jpeg" => ImageFormat::Jpeg,
                    "image/gif" => ImageFormat::Gif,
                    "image/webp" => ImageFormat::WebP,
                    _ => return None,
                };
                let (width, height) =
                    ImageReader::with_format(Cursor::new(bytes.as_slice()), format)
                        .into_dimensions()
                        .ok()?;
                let pixels = u64::from(width) * u64::from(height);
                let mut budget = remaining.lock().ok()?;
                *budget = budget.checked_sub(pixels)?;
                default_data_resolver(mime, bytes, options)
            }),
        },
        ..Default::default()
    };
    if xml.descendants().any(|node| node.has_tag_name("text")) {
        static SYSTEM_FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
        options.fontdb = SYSTEM_FONTS
            .get_or_init(|| {
                let mut fonts = usvg::fontdb::Database::new();
                fonts.load_system_fonts();
                Arc::new(fonts)
            })
            .clone();
    }
    usvg::Tree::from_xmltree(&xml, &options).map_err(|error| invalid(error.to_string()))
}

// Adapted from LumaPaint's lumapaint-renderer/src/vector.rs. The normalized
// scene preserves SVG viewport semantics and supplies text as paths. Skia runs
// on a bounded raster surface so previews need no window or GPU context.
fn draw(tree: &usvg::Tree, scale: f32, width: u32, height: u32) -> io::Result<Vec<u8>> {
    if supports_skia(tree.root()) {
        if let Some(png) = draw_skia(tree, scale, width, height) {
            return Ok(png);
        }
    }
    let mut pixmap = tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| invalid("Could not allocate the SVG preview surface"))?;
    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap
        .encode_png()
        .map_err(|error| invalid(error.to_string()))
}

fn draw_skia(tree: &usvg::Tree, scale: f32, width: u32, height: u32) -> Option<Vec<u8>> {
    let mut surface = surface(width, height).ok()?;
    let canvas = surface.canvas();
    canvas.clear(skia_safe::Color::TRANSPARENT);
    canvas.scale((scale, scale));
    draw_normalized_svg(tree, canvas)?;
    encode_png(&surface.image_snapshot()).ok()
}

fn draw_normalized_svg(tree: &usvg::Tree, canvas: &skia_safe::Canvas) -> Option<()> {
    let normalized = tree.to_string(&usvg::WriteOptions::default());
    let dom = skia_safe::svg::Dom::from_str(&normalized, skia_safe::FontMgr::empty()).ok()?;
    dom.render(canvas);
    Some(())
}

pub(super) fn surface(width: u32, height: u32) -> io::Result<skia_safe::Surface> {
    skia_safe::surfaces::raster_n32_premul((width as i32, height as i32))
        .ok_or_else(|| invalid("Could not allocate a preview surface"))
}

pub(super) fn encode_png(image: &skia_safe::Image) -> io::Result<Vec<u8>> {
    skia_safe::png_encoder::encode_image(None, image, &Default::default())
        .map(|data| data.as_bytes().to_vec())
        .ok_or_else(|| invalid("Could not encode preview PNG"))
}

// Compose a saved SVG layer at the same fit and center used by LumaPaint. Keep
// compatibility pixels in Rust too, so there is no per-layer PNG round trip.
pub(super) fn paint_layer(
    source: &str,
    canvas: &skia_safe::Canvas,
    width: u32,
    height: u32,
    opacity: f32,
) -> io::Result<()> {
    if source.len() as u64 > MAX_SOURCE_BYTES {
        return Err(invalid("SVG layer exceeds the preview source limit"));
    }
    let tree = parse(source)?;
    let art = tree.size();
    let scale = (width as f32 / art.width()).min(height as f32 / art.height());
    if !scale.is_finite() || scale <= 0.0 {
        return Err(invalid("SVG layer viewport is out of range"));
    }
    let x = (width as f32 - art.width() * scale) * 0.5;
    let y = (height as f32 - art.height() * scale) * 0.5;
    if supports_skia(tree.root()) {
        canvas.save_layer_alpha_f(None, opacity);
        canvas.translate((x, y)).scale((scale, scale));
        let rendered = draw_normalized_svg(&tree, canvas).is_some();
        canvas.restore();
        if rendered {
            return Ok(());
        }
    }
    let mut pixmap = tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| invalid("Could not allocate an SVG layer"))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_row(scale, 0., 0., scale, x, y),
        &mut pixmap.as_mut(),
    );
    let info = skia_safe::ImageInfo::new(
        (width as i32, height as i32),
        skia_safe::ColorType::RGBA8888,
        skia_safe::AlphaType::Premul,
        None,
    );
    let image = skia_safe::images::raster_from_data(
        &info,
        skia_safe::Data::new_copy(pixmap.data()),
        width as usize * 4,
    )
    .ok_or_else(|| invalid("Could not composite an SVG layer"))?;
    let mut paint = skia_safe::Paint::default();
    paint.set_alpha_f(opacity);
    canvas.draw_image(&image, (0., 0.), Some(&paint));
    Ok(())
}

fn supports_skia(group: &usvg::Group) -> bool {
    if group.clip_path().is_some()
        || group.mask().is_some()
        || !group.filters().is_empty()
        || group.blend_mode() != usvg::BlendMode::Normal
        || group.isolate()
        || group.opacity().get() != 1.0
    {
        return false;
    }
    group.children().iter().all(|node| match node {
        usvg::Node::Group(group) => supports_skia(group),
        usvg::Node::Path(path) => {
            path.paint_order() == usvg::PaintOrder::FillAndStroke
                && path.rendering_mode() == usvg::ShapeRendering::GeometricPrecision
                && path
                    .fill()
                    .is_none_or(|fill| !matches!(fill.paint(), usvg::Paint::Pattern(_)))
                && path
                    .stroke()
                    .is_none_or(|stroke| !matches!(stroke.paint(), usvg::Paint::Pattern(_)))
        }
        usvg::Node::Text(text) => supports_skia(text.flattened()),
        usvg::Node::Image(_) => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{write::GzEncoder, Compression};
    use std::io::Write;

    const CURVES: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 16">
      <path d="M2 14 C2 2 22 2 22 14 Z" fill="#008055"/>
      <path d="M6 15 Q12 7 18 15" fill="none" stroke="#d85324" stroke-width=".5"/>
    </svg>"##;

    #[test]
    fn skia_renders_curves_with_transparency_and_preserves_the_aspect_ratio() {
        let tree = parse(CURVES).unwrap();
        assert!(supports_skia(tree.root()));
        let expected = draw_skia(&tree, 12.5, 300, 200).expect("Skia must render this SVG");
        let actual = render(
            Format::Svg,
            CURVES.as_bytes(),
            CURVES.len() as u64,
            Size::Thumbnail,
        )
        .unwrap();
        assert_eq!(actual, expected);
        let rgba = image::load_from_memory(&actual).unwrap().into_rgba8();
        assert_eq!(rgba.dimensions(), (300, 200));
        assert_eq!(rgba.get_pixel(0, 0).0[3], 0);
        assert_eq!(rgba.get_pixel(150, 100).0, [0, 128, 85, 255]);
        assert!(rgba.pixels().any(|pixel| (1..255).contains(&pixel.0[3])));
    }

    #[test]
    fn compressed_svg_matches_the_plain_file_and_rejects_over_limit_expansion() {
        let gzip = |bytes: &[u8]| {
            let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
            encoder.write_all(bytes).unwrap();
            encoder.finish().unwrap()
        };
        let compressed = gzip(CURVES.as_bytes());
        let png = render(
            Format::Svgz,
            &compressed[..],
            compressed.len() as u64,
            Size::Viewer,
        )
        .unwrap();
        let plain = render(
            Format::Svg,
            CURVES.as_bytes(),
            CURVES.len() as u64,
            Size::Viewer,
        )
        .unwrap();
        assert_eq!(png, plain);
        let too_large = gzip(&vec![b' '; MAX_SOURCE_BYTES as usize + 1]);
        assert!(render(
            Format::Svgz,
            &too_large[..],
            too_large.len() as u64,
            Size::Thumbnail
        )
        .is_err());
        assert!(render(Format::Svgz, b"broken".as_slice(), 6, Size::Viewer).is_err());
    }

    #[test]
    fn masks_use_the_compatibility_renderer_and_linked_resources_are_skipped() {
        let source = r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20">
          <defs><mask id="fade"><path d="M0 0 H10 V20 H0 Z" fill="white"/></mask></defs>
          <rect width="20" height="20" fill="red" mask="url(#fade)"/>
          <image href="file:///linked-image.png" width="20" height="20"/>
          <image href="https://example.invalid/image.svg" width="20" height="20"/>
        </svg>"##;
        let tree = parse(source).unwrap();
        assert!(!supports_skia(tree.root()));
        assert!(!tree.to_string(&Default::default()).contains("linked-image"));
        let png = draw(&tree, 10.0, 200, 200).unwrap();
        let rgba = image::load_from_memory(&png).unwrap().into_rgba8();
        assert_eq!(rgba.get_pixel(30, 100).0, [255, 0, 0, 255]);
        assert_eq!(rgba.get_pixel(170, 100).0[3], 0);
        assert!(parse(
            "<!DOCTYPE svg [<!ENTITY name SYSTEM 'file:///local.txt'>]><svg>&name;</svg>"
        )
        .is_err());
    }
}
