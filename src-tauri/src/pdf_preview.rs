//! Read one local PDF page into the same PNG preview transport as vector files.
use crate::vector_preview::Size;
use hayro::{
    hayro_interpret::{util::TransformExt, InterpreterSettings},
    hayro_syntax::Pdf,
    kurbo::Affine,
    vello_cpu::{
        color::palette::css::WHITE, Pixmap, RasterizerSettings, RenderContext, Resources,
        TargetInit,
    },
    RenderCache, RenderSettings,
};
use image::ImageEncoder;
use serde::Serialize;
use std::io::{self, Read};

const MAX_PDF_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Page {
    pub(super) index: u32,
    pub(super) count: u32,
}

pub(super) fn render(
    source: impl Read,
    length: u64,
    index: u32,
    size: Size,
) -> io::Result<(Vec<u8>, Page)> {
    if length > MAX_PDF_BYTES {
        return Err(invalid("PDF exceeds the preview size limit"));
    }
    let mut bytes = Vec::new();
    source.take(MAX_PDF_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != length
        || !bytes[..bytes.len().min(1024)]
            .windows(5)
            .any(|chunk| chunk == b"%PDF-")
    {
        return Err(invalid("Invalid PDF file"));
    }
    let document = Pdf::new(bytes).map_err(|_| invalid("Could not open PDF"))?;
    let pages = document.pages();
    let count = u32::try_from(pages.len()).map_err(|_| invalid("Too many PDF pages"))?;
    let page = pages
        .get(index as usize)
        .ok_or_else(|| invalid("PDF page is out of range"))?;
    let (page_width, page_height) = page.render_dimensions();
    if !page_width.is_finite() || !page_height.is_finite() || page_width <= 0. || page_height <= 0.
    {
        return Err(invalid("Invalid PDF page dimensions"));
    }
    let (width, height, scale) = size.fit(page_width, page_height)?;

    let mut context = RenderContext::new(width as u16, height as u16);
    let transform = Affine::scale(f64::from(scale)) * page.initial_transform(true).to_kurbo();
    hayro::render_into(
        page,
        &RenderCache::new(),
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &mut context,
        transform,
    );
    context.flush();
    let mut pixmap = Pixmap::new(width as u16, height as u16);
    context.render_with(
        &mut pixmap,
        &mut Resources::default(),
        RasterizerSettings {
            target_init: TargetInit::Clear(WHITE),
            ..Default::default()
        },
    );
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            pixmap.data_as_u8_slice(),
            width,
            height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(io::Error::other)?;
    Ok((png, Page { index, count }))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn two_page_pdf() -> Vec<u8> {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 48] /Resources << >> /Contents 5 0 R >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 48] /Rotate 90 /Resources << >> /Contents 6 0 R >>",
            "<< /Length 23 >>\nstream\n1 0 0 rg 0 0 72 48 re f\nendstream",
            "<< /Length 23 >>\nstream\n0 0 1 rg 0 0 72 48 re f\nendstream",
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            write!(pdf, "{} 0 obj\n{}\nendobj\n", index + 1, object).unwrap();
        }
        let xref = pdf.len();
        write!(pdf, "xref\n0 7\n0000000000 65535 f \n").unwrap();
        for offset in offsets {
            writeln!(pdf, "{offset:010} 00000 n ").unwrap();
        }
        write!(
            pdf,
            "trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"
        )
        .unwrap();
        pdf
    }

    #[test]
    fn renders_selected_page_with_rotation_and_reports_page_count() {
        let pdf = two_page_pdf();
        for (index, dimensions, color) in [
            (0, (300, 200), [255, 0, 0, 255]),
            (1, (133, 200), [0, 0, 255, 255]),
        ] {
            let (png, page) =
                render(pdf.as_slice(), pdf.len() as u64, index, Size::Thumbnail).unwrap();
            assert_eq!(page, Page { index, count: 2 });
            let pixels = image::load_from_memory(&png).unwrap().to_rgba8();
            assert_eq!(pixels.dimensions(), dimensions);
            assert_eq!(pixels.get_pixel(30, 30).0, color);
        }
    }

    #[test]
    fn rejects_invalid_pdfs_and_out_of_range_pages() {
        assert!(render(&b"not PDF"[..], 7, 0, Size::Viewer).is_err());
        let pdf = two_page_pdf();
        assert!(render(pdf.as_slice(), pdf.len() as u64, 2, Size::Viewer).is_err());
        assert!(render(pdf.as_slice(), MAX_PDF_BYTES + 1, 0, Size::Viewer).is_err());
    }
}
