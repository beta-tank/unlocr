use super::{cancelled, diagnostic, BoxRect};
use crate::{
    layout::{LayoutBlock, LayoutDiagnostic, LayoutPage},
    Res,
};
use krilla::{
    geom::Point,
    surface::Surface,
    text::{Font, TextDirection},
};
use unicode_segmentation::UnicodeSegmentation;

const DATA: [&[u8]; 4] = [
    include_bytes!("../../assets/fonts/NotoSans-Regular.ttf"),
    include_bytes!("../../assets/fonts/NotoSansArabic-Regular.ttf"),
    include_bytes!("../../assets/fonts/NotoSansSymbols2-Regular.ttf"),
    include_bytes!("../../assets/fonts/NotoSansCJKjp-Regular.otf"),
];

pub(super) struct Fonts {
    fonts: Vec<Font>,
    faces: Vec<rustybuzz::Face<'static>>,
    ascent: f32,
    line_height: f32,
}

impl Fonts {
    pub fn load() -> Res<Self> {
        let fonts: Vec<_> = DATA
            .iter()
            .map(|bytes| Font::new((*bytes).into(), 0).ok_or("Invalid bundled PDF font"))
            .collect::<Result<_, _>>()?;
        let faces: Vec<_> = DATA
            .iter()
            .map(|bytes| {
                rustybuzz::Face::from_slice(bytes, 0).ok_or("Invalid bundled shaping font")
            })
            .collect::<Result<_, _>>()?;
        let ascent = faces
            .iter()
            .map(|f| f.ascender() as f32 / f.units_per_em() as f32)
            .fold(0.0, f32::max);
        let descent = faces
            .iter()
            .map(|f| -(f.descender() as f32) / f.units_per_em() as f32)
            .fold(0.0, f32::max);
        Ok(Self {
            fonts,
            faces,
            ascent,
            line_height: ascent + descent + 0.08,
        })
    }

    fn font_for(&self, grapheme: &str) -> Option<usize> {
        self.faces.iter().position(|face| {
            grapheme.chars().all(|c| {
                c.is_whitespace()
                    || c == '\u{200d}'
                    || ('\u{fe00}'..='\u{fe0f}').contains(&c)
                    || face.glyph_index(c).is_some()
            })
        })
    }

    fn runs<'a>(&self, text: &'a str) -> Vec<(usize, &'a str)> {
        let mut runs = Vec::new();
        let mut start = 0;
        let mut current = 0;
        for (i, g) in text.grapheme_indices(true) {
            let font = if g.chars().all(char::is_whitespace) {
                current
            } else {
                self.font_for(g).unwrap_or(0)
            };
            if font != current {
                if start < i {
                    runs.push((current, &text[start..i]));
                }
                current = font;
                start = i;
            }
        }
        if start < text.len() {
            runs.push((current, &text[start..]));
        }
        runs
    }

    fn run_width(&self, font: usize, text: &str) -> f32 {
        let mut buffer = rustybuzz::UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        rustybuzz::shape(&self.faces[font], &[], buffer)
            .glyph_positions()
            .iter()
            .map(|p| p.x_advance as f32)
            .sum::<f32>()
            / self.faces[font].units_per_em() as f32
    }

    fn width(&self, text: &str) -> f32 {
        self.runs(text)
            .iter()
            .map(|(font, run)| self.run_width(*font, run))
            .sum()
    }

    fn prepare(&self, input: &str) -> (String, Vec<char>) {
        let mut missing = Vec::new();
        let mut out = String::new();
        for g in input.graphemes(true) {
            if g == "\r\n" || g == "\r" {
                out.push('\n');
            } else if g == "\t" {
                out.push_str("    ");
            } else if g.chars().all(|c| c.is_control() && c != '\n') {
                continue;
            } else if self.font_for(g).is_some() {
                out.push_str(g);
            } else {
                for c in g.chars() {
                    if !missing.contains(&c) {
                        missing.push(c);
                    }
                }
                out.push('\u{fffd}');
            }
        }
        (out, missing)
    }
}

fn wrap(
    text: &str,
    fonts: &Fonts,
    max_em: f32,
    should_cancel: &dyn Fn() -> bool,
) -> Res<Vec<String>> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        let mut width = 0.0;
        for word in paragraph.split_word_bounds() {
            cancelled(should_cancel)?;
            let word_width = fonts.width(word);
            if width + word_width <= max_em {
                line.push_str(word);
                width += word_width;
            } else {
                if !line.is_empty() {
                    lines.push(line.trim_end().to_owned());
                    line.clear();
                    width = 0.0;
                }
                if word.trim().is_empty() {
                    continue;
                }
                // Break oversized words only at grapheme boundaries.
                for g in word.graphemes(true) {
                    cancelled(should_cancel)?;
                    let gw = fonts.width(g);
                    if width + gw > max_em && !line.is_empty() {
                        lines.push(std::mem::take(&mut line));
                        width = 0.0;
                    }
                    line.push_str(g);
                    width += gw;
                }
            }
        }
        lines.push(line.trim_end().to_owned());
    }
    Ok(lines)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render(
    surface: &mut Surface<'_>,
    fonts: &Fonts,
    page: &LayoutPage,
    block: &LayoutBlock,
    rect: BoxRect,
    content: &str,
    diagnostics: &mut Vec<LayoutDiagnostic>,
    should_cancel: &dyn Fn() -> bool,
) -> Res<()> {
    if content.trim().is_empty() {
        return Ok(());
    }
    let (text, missing) = fonts.prepare(content);
    if !missing.is_empty() {
        diagnostic(
            diagnostics,
            page,
            block,
            "missing_glyph",
            format!(
                "Bundled fonts lack {}; visible replacement characters inserted.",
                missing
                    .iter()
                    .take(32)
                    .map(|c| format!("U+{:04X}", *c as u32))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    let has_rtl = text.chars().any(|c| ('\u{0590}'..='\u{08ff}').contains(&c));
    if has_rtl {
        diagnostic(
            diagnostics,
            page,
            block,
            "bidi_approximation",
            "RTL runs are shaped, but mixed-direction paragraph ordering is approximate.",
        );
    }
    let max_size = if block.kind.contains("title") || block.kind.contains("heading") {
        (22.0 - block.level.unwrap_or(1).min(6) as f32 * 2.0).max(12.0)
    } else {
        12.0
    };
    // Conservative line metrics include ascent/descent of every bundled fallback.
    // Search below the readability floor as well: preserve all text inside the
    // box and report the loss instead of clipping or leaking into other blocks.
    let mut lo = 0.0;
    let mut hi = max_size;
    let mut fitted = None;
    for _ in 0..18 {
        cancelled(should_cancel)?;
        let size = (lo + hi) * 0.5;
        let lines = wrap(&text, fonts, rect.w / size, should_cancel)?;
        let fits = lines.len() as f32 * fonts.line_height * size <= rect.h
            && lines.iter().all(|line| fonts.width(line) * size <= rect.w);
        if fits {
            lo = size;
            fitted = Some(lines);
        } else {
            hi = size;
        }
    }
    let lines =
        fitted.ok_or_else(|| format!("Block {} cannot fit in its bounding box", block.id))?;
    if lo < 4.0 {
        diagnostic(diagnostics, page, block, "text_overflow", format!("Content does not fit at the 4 pt readability floor; fitted at {lo:.3} pt to preserve all text without clipping."));
    }
    for (i, line) in lines.iter().enumerate() {
        cancelled(should_cancel)?;
        let mut x = rect.x;
        let y = rect.y + (fonts.ascent + i as f32 * fonts.line_height) * lo;
        for (font, run) in fonts.runs(line) {
            surface.draw_text(
                Point::from_xy(x, y),
                fonts.fonts[font].clone(),
                lo,
                run,
                false,
                TextDirection::Auto,
            );
            x += fonts.run_width(font, run) * lo;
        }
    }
    Ok(())
}
