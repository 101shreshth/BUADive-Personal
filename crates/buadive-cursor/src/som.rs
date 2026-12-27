//! Dive 3 Phase 3 Set-of-Mark (SoM) numbered badges (`#1..#48`).
//! Stamps crisp, high-contrast numbered tags onto model-bound screenshots so cheap
//! low-reasoning models (`GPT-6 Luna Low`, `Gemini Helium Low`) pick `#7` instead of
//! guessing pixel coordinates, and exports click-through screen badges for `"Show numbers"`.

use crate::annotate::AnnotationItem;
use crate::screenshot::ScreenshotResult;
use crate::typography::{draw_text, inter, measure_text};
use anyhow::{Context, Result};
use base64::Engine;
use image::{ImageBuffer, Rgb};
use std::io::Cursor;
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

pub const MAX_SOM_BADGES: usize = 48;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SomCandidate {
    pub index: usize,
    pub element_id: String,
    pub name: String,
    pub role: String,
    /// Physical screen coordinates `(left, top, right, bottom)`.
    pub rect: (i32, i32, i32, i32),
}

impl SomCandidate {
    pub fn center(&self) -> (i32, i32) {
        ((self.rect.0 + self.rect.2) / 2, (self.rect.1 + self.rect.3) / 2)
    }
}

/// Stamps crisp numbered `#1..#48` pills onto an RGB JPEG screenshot (model-side only,
/// never cluttering the user's screen). Returns the re-encoded JPEG bytes and the active
/// badge mapping in exact 1..=N order.
pub fn stamp_set_of_mark_jpeg(
    jpeg_bytes: &[u8],
    orig_origin: (i32, i32),
    orig_size: (u32, u32),
    candidates: &[SomCandidate],
    jpeg_quality: u8,
) -> Result<(Vec<u8>, Vec<SomCandidate>)> {
    let img = image::load_from_memory(jpeg_bytes)
        .context("Failed to decode screenshot for Set-of-Mark")?
        .to_rgba8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 || orig_size.0 == 0 || orig_size.1 == 0 {
        return Ok((jpeg_bytes.to_vec(), Vec::new()));
    }

    let mut pixmap = Pixmap::new(w, h).context("Failed to allocate Set-of-Mark pixmap")?;
    for (dst, src) in pixmap.data_mut().chunks_exact_mut(4).zip(img.as_raw().chunks_exact(4)) {
        // tiny-skia expects premultiplied RGBA
        dst[0] = src[0];
        dst[1] = src[1];
        dst[2] = src[2];
        dst[3] = 255;
    }

    let font = inter(true);
    let sx = w as f32 / orig_size.0 as f32;
    let sy = h as f32 / orig_size.1 as f32;
    let font_size = (w as f32 / 58.0).clamp(10.5, 14.0);
    let pad_x = 4.0f32;
    let pad_y = 2.0f32;

    let mut placed_boxes: Vec<(f32, f32, f32, f32)> = Vec::new();
    let mut kept: Vec<SomCandidate> = Vec::new();

    for cand in candidates.iter().take(MAX_SOM_BADGES) {
        let rx = (cand.rect.0 - orig_origin.0) as f32 * sx;
        let ry = (cand.rect.1 - orig_origin.1) as f32 * sy;
        let rw = ((cand.rect.2 - cand.rect.0).max(1)) as f32 * sx;
        let rh = ((cand.rect.3 - cand.rect.1).max(1)) as f32 * sy;
        if rx + rw < 0.0 || ry + rh < 0.0 || rx > w as f32 || ry > h as f32 {
            continue;
        }

        let badge_num = kept.len() + 1;
        let label = format!("{badge_num}");
        let tw = measure_text(&label, font_size, font);
        let th = font_size;
        let bw = (tw + pad_x * 2.0).max(15.0);
        let bh = (th + pad_y * 2.0).max(14.0);

        let bx = rx.clamp(1.0, (w as f32 - bw - 1.0).max(1.0));
        let mut by = ry.clamp(1.0, (h as f32 - bh - 1.0).max(1.0));
        // Nudge slightly if overlapping an earlier badge
        if placed_boxes
            .iter()
            .any(|&(px, py, pw, ph)| bx < px + pw && bx + bw > px && by < py + ph && by + bh > py)
        {
            by = (by + bh + 1.0).min((h as f32 - bh - 1.0).max(1.0));
        }

        // Subtle target outline
        let mut outline_pb = PathBuilder::new();
        outline_pb.push_rect(
            tiny_skia::Rect::from_xywh(
                rx.clamp(0.0, w as f32 - 1.0),
                ry.clamp(0.0, h as f32 - 1.0),
                rw.clamp(2.0, w as f32),
                rh.clamp(2.0, h as f32),
            )
            .unwrap_or_else(|| tiny_skia::Rect::from_xywh(0.0, 0.0, 2.0, 2.0).unwrap()),
        );
        if let Some(path) = outline_pb.finish() {
            let mut p = Paint::default();
            p.set_color(Color::from_rgba8(245, 158, 11, 180));
            let stroke = Stroke { width: 1.25, ..Default::default() };
            pixmap.stroke_path(&path, &p, &stroke, Transform::identity(), None);
        }

        // High-contrast dark pill with bright border + crisp white number
        if let Some(pill) = tiny_skia::Rect::from_xywh(bx, by, bw, bh) {
            let mut pb = PathBuilder::new();
            pb.push_rect(pill);
            if let Some(path) = pb.finish() {
                let mut bg = Paint::default();
                bg.set_color(Color::from_rgba8(15, 23, 42, 235));
                pixmap.fill_path(&path, &bg, FillRule::Winding, Transform::identity(), None);

                let mut border = Paint::default();
                border.set_color(Color::from_rgba8(250, 204, 21, 255));
                let stroke = Stroke { width: 1.0, ..Default::default() };
                pixmap.stroke_path(&path, &border, &stroke, Transform::identity(), None);
            }
        }
        if let Some(f) = font {
            let text_x = (bx + (bw - tw) * 0.5).round() as i32;
            let baseline_y = (by + pad_y + font_size * 0.82).round() as i32;
            draw_text(&mut pixmap, f, &label, font_size, text_x, baseline_y, (255, 255, 255));
        }

        placed_boxes.push((bx, by, bw, bh));
        let mut assigned = cand.clone();
        assigned.index = badge_num;
        kept.push(assigned);
    }

    let mut rgb = ImageBuffer::<Rgb<u8>, Vec<u8>>::new(w, h);
    for (px, chunk) in rgb.pixels_mut().zip(pixmap.data().chunks_exact(4)) {
        *px = Rgb([chunk[0], chunk[1], chunk[2]]);
    }
    let mut out = Cursor::new(Vec::new());
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, jpeg_quality);
    enc.encode_image(&rgb)?;
    Ok((out.into_inner(), kept))
}

/// Converts Set-of-Mark candidates into click-through `AnnotationItem` badges for `"Show numbers"`.
pub fn candidates_to_number_annotations(candidates: &[SomCandidate]) -> Vec<AnnotationItem> {
    candidates
        .iter()
        .take(MAX_SOM_BADGES)
        .enumerate()
        .map(|(i, c)| AnnotationItem::Box {
            x: c.rect.0,
            y: c.rect.1,
            width: (c.rect.2 - c.rect.0).max(16),
            height: (c.rect.3 - c.rect.1).max(16),
            color: Some("#f59e0b".into()),
            label: Some(format!("#{}", i + 1)),
            fill_alpha: Some(24),
        })
        .collect()
}

/// Decodes a `ScreenshotResult`'s base64 JPEG, stamps Set-of-Mark `#1..#48` badges onto it,
/// updates `shot.base64_data` and `shot.size_bytes` in place, and returns the assigned badges.
pub fn apply_set_of_mark(
    shot: &mut ScreenshotResult,
    candidates: &[SomCandidate],
    jpeg_quality: u8,
) -> Result<Vec<SomCandidate>> {
    if candidates.is_empty() || shot.orig_width <= 0 || shot.orig_height <= 0 {
        return Ok(Vec::new());
    }
    let raw = base64::engine::general_purpose::STANDARD
        .decode(&shot.base64_data)
        .context("Failed to decode base64 screenshot for Set-of-Mark")?;
    let (stamped, kept) = stamp_set_of_mark_jpeg(
        &raw,
        (shot.orig_left, shot.orig_top),
        (shot.orig_width as u32, shot.orig_height as u32),
        candidates,
        jpeg_quality,
    )?;
    if !kept.is_empty() {
        shot.size_bytes = stamped.len();
        shot.base64_data = base64::engine::general_purpose::STANDARD.encode(&stamped);
    }
    Ok(kept)
}

/// Formats a compact one-line legend (`#1=e1 "Play", #2=e2 "Share"`) for model prompts.
pub fn format_som_legend(badges: &[SomCandidate]) -> String {
    if badges.is_empty() {
        return String::new();
    }
    let items: Vec<String> = badges
        .iter()
        .map(|b| {
            let clean: String = b.name.chars().take(24).collect();
            if clean.is_empty() {
                format!("#{}={}({})", b.index, b.element_id, b.role)
            } else {
                format!("#{}={} \"{}\"", b.index, b.element_id, clean)
            }
        })
        .collect();
    format!("SET-OF-MARK BADGES: {}", items.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_numbered_badges_onto_jpeg_and_assigns_sequential_ids() {
        let img = ImageBuffer::<Rgb<u8>, Vec<u8>>::from_pixel(320, 180, Rgb([240, 240, 240]));
        let mut buf = Cursor::new(Vec::new());
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 80)
            .encode_image(&img)
            .unwrap();
        let raw_jpeg = buf.into_inner();

        let cands = vec![
            SomCandidate {
                index: 0,
                element_id: "e1".into(),
                name: "Play".into(),
                role: "btn".into(),
                rect: (20, 20, 100, 60),
            },
            SomCandidate {
                index: 0,
                element_id: "e2".into(),
                name: "Share".into(),
                role: "btn".into(),
                rect: (140, 20, 220, 60),
            },
        ];

        let (stamped, kept) = stamp_set_of_mark_jpeg(&raw_jpeg, (0, 0), (320, 180), &cands, 80).unwrap();
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].index, 1);
        assert_eq!(kept[1].index, 2);
        assert_ne!(stamped, raw_jpeg, "badges should modify the screenshot pixels");
        let decoded = image::load_from_memory(&stamped).unwrap();
        assert_eq!(decoded.width(), 320);
        assert_eq!(decoded.height(), 180);

        let anns = candidates_to_number_annotations(&kept);
        assert_eq!(anns.len(), 2);

        let mut shot = ScreenshotResult {
            mime_type: "image/jpeg".into(),
            base64_data: base64::engine::general_purpose::STANDARD.encode(&raw_jpeg),
            resolution: "240p".into(),
            img_width: 320,
            img_height: 180,
            orig_left: 0,
            orig_top: 0,
            orig_width: 320,
            orig_height: 180,
            size_bytes: raw_jpeg.len(),
        };
        let applied = apply_set_of_mark(&mut shot, &cands, 78).unwrap();
        assert_eq!(applied.len(), 2);
        let legend = format_som_legend(&applied);
        assert!(legend.contains("#1=e1 \"Play\""));
        assert!(legend.contains("#2=e2 \"Share\""));
    }
}
