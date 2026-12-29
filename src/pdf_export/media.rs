use super::{diagnostic, BoxRect};
use crate::{
    layout::{LayoutBlock, LayoutDiagnostic, LayoutPage},
    Res,
};
use image::{DynamicImage, ImageReader};
use krilla::{
    geom::{Size, Transform},
    image::Image,
    surface::Surface,
};
use std::{io::Cursor, path::Path};

pub(super) fn is_equation(kind: &str) -> bool {
    matches!(
        kind,
        "equation"
            | "formula"
            | "math"
            | "display_formula"
            | "isolated_formula"
            | "interline_equation"
            | "equation_block"
    )
}

pub(super) fn is_image(kind: &str) -> bool {
    matches!(
        kind,
        "image" | "img" | "figure" | "picture" | "illustration" | "chart" | "seal"
    )
}

fn load(path: &Path) -> Res<DynamicImage> {
    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(32_768);
    limits.max_image_height = Some(32_768);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader
        .decode()
        .map_err(|e| format!("Cannot decode image {}: {e}", path.display()))?)
}

fn encode(image: &DynamicImage) -> Res<Image> {
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png)?;
    Image::from_png(bytes.into_inner().into(), true).map_err(Into::into)
}

fn standalone_math(source: &str) -> Res<Image> {
    let source = source.trim();
    let source = [("$$", "$$"), ("\\[", "\\]"), ("\\(", "\\)"), ("$", "$")]
        .iter()
        .find_map(|(start, end)| source.strip_prefix(start).and_then(|s| s.strip_suffix(end)))
        .unwrap_or(source)
        .trim();
    if source.is_empty() || source.len() > 16_384 {
        return Err("Standalone equation must contain 1..=16384 bytes".into());
    }
    // Bound nesting before handing untrusted markup to a recursive math parser.
    let mut depth = 0usize;
    for c in source.chars() {
        if c == '{' {
            depth += 1;
        } else if c == '}' {
            depth = depth.saturating_sub(1);
        }
        if depth > 64 {
            return Err("Standalone equation nesting exceeds 64".into());
        }
    }
    let font = latex_rust::MathFont::stix_two_math()?;
    let ast = latex_rust::parse(source).map_err(|e| format!("Invalid math: {e:?}"))?;
    let tree = latex_rust::layout(&ast, &font, latex_rust::MathStyle::Display)?;
    // 12 pt at 288 dpi = 48 pixels/em. Check canvas size BEFORE allocation.
    let pixels_per_em = latex_rust::Dim::from_i64(48);
    let w = (&tree.width * &pixels_per_em).ceil_to_u32()?;
    let h = ((&tree.height + &tree.depth) * &pixels_per_em).ceil_to_u32()?;
    if w == 0 || h == 0 || w > 16_384 || h > 16_384 || u64::from(w) * u64::from(h) > 16_000_000 {
        return Err("Standalone equation raster exceeds supported dimensions".into());
    }
    let options = latex_rust::PngOptions {
        dpi: latex_rust::Dim::from_i64(288),
        display: true,
        ..Default::default()
    };
    let bytes = latex_rust::render_png(&tree, &font, &options)?;
    Image::from_png(bytes.into(), true).map_err(Into::into)
}

pub(super) fn render(
    surface: &mut Surface<'_>,
    page: &LayoutPage,
    block: &LayoutBlock,
    rect: BoxRect,
    source_image: &mut Option<DynamicImage>,
    diagnostics: &mut Vec<LayoutDiagnostic>,
) -> Res<()> {
    let image = if let Some(resource) = &block.resource {
        encode(&load(resource)?)?
    } else if let (Some(path), Some(bbox)) = (&page.source_image, block.bbox) {
        if source_image.is_none() {
            *source_image = Some(load(path)?);
        }
        let source = source_image.as_ref().ok_or("Source image was not loaded")?;
        let sw = source.width();
        let sh = source.height();
        let x1 = ((bbox.x1 / 1000.0 * sw as f32).floor() as u32).min(sw - 1);
        let y1 = ((bbox.y1 / 1000.0 * sh as f32).floor() as u32).min(sh - 1);
        let x2 = ((bbox.x2 / 1000.0 * sw as f32).ceil() as u32)
            .min(sw)
            .max(x1 + 1);
        let y2 = ((bbox.y2 / 1000.0 * sh as f32).ceil() as u32)
            .min(sh)
            .max(y1 + 1);
        encode(&source.crop_imm(x1, y1, x2 - x1, y2 - y1))?
    } else if is_equation(&block.kind.to_ascii_lowercase()) {
        let rendered = standalone_math(&block.content).map_err(|e| {
            format!(
                "Page {} block {}: cannot render standalone equation: {e}",
                page.number, block.id
            )
        })?;
        diagnostic(diagnostics, page, block, "equation_rasterized", "Standalone formula typeset with latex-rust/STIX Two Math and embedded as a raster image (not searchable math). No LaTeX source substituted.");
        rendered
    } else {
        return Err(format!(
            "Page {} block {} needs an image resource or a source page image with bounding box",
            page.number, block.id
        )
        .into());
    };
    let (w, h) = image.size();
    let scale = (rect.w / w as f32).min(rect.h / h as f32);
    let width = w as f32 * scale;
    let height = h as f32 * scale;
    surface.push_transform(&Transform::from_translate(
        rect.x + (rect.w - width) * 0.5,
        rect.y + (rect.h - height) * 0.5,
    ));
    surface.draw_image(
        image,
        Size::from_wh(width, height).ok_or("Invalid image placement dimensions")?,
    );
    surface.pop();
    Ok(())
}
