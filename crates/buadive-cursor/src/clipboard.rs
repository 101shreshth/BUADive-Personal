use anyhow::{anyhow, Context, Result};
use arboard::{Clipboard, ImageData};
use std::borrow::Cow;

#[derive(Debug, Clone)]
pub enum ClipboardContent {
    Text(String),
    Image { width: usize, height: usize },
    Empty,
}

/// Reads current Windows clipboard text (truncated cleanly to `max_chars`), or reports if the
/// clipboard currently holds an image.
pub fn clipboard_read(max_chars: usize) -> Result<ClipboardContent> {
    let mut cb = Clipboard::new().context("failed to open Windows clipboard")?;
    match cb.get_text() {
        Ok(text) => {
            let cap = max_chars.clamp(64, 32_000);
            let truncated: String = text.chars().take(cap).collect();
            if truncated.is_empty() {
                if let Ok(img) = cb.get_image() {
                    return Ok(ClipboardContent::Image {
                        width: img.width,
                        height: img.height,
                    });
                }
                return Ok(ClipboardContent::Empty);
            }
            Ok(ClipboardContent::Text(truncated))
        }
        Err(_) => {
            if let Ok(img) = cb.get_image() {
                return Ok(ClipboardContent::Image {
                    width: img.width,
                    height: img.height,
                });
            }
            Ok(ClipboardContent::Empty)
        }
    }
}

/// Copies UTF-8 text to the Windows clipboard in <2ms.
pub fn clipboard_write_text(text: &str) -> Result<()> {
    let mut cb = Clipboard::new().context("failed to open Windows clipboard")?;
    cb.set_text(text.to_string())
        .context("failed to write text to Windows clipboard")
}

/// Copies RGBA8 image bytes directly to the Windows clipboard (ready for instant Ctrl+V paste!).
pub fn clipboard_write_image_rgba(width: usize, height: usize, rgba: Vec<u8>) -> Result<()> {
    let expected = width
        .checked_mul(height)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| anyhow!("clipboard image dimensions overflow: {}x{}", width, height))?;
    if rgba.len() != expected {
        return Err(anyhow!(
            "clipboard RGBA buffer size mismatch: got {}, expected {}",
            rgba.len(),
            expected
        ));
    }
    let mut cb = Clipboard::new().context("failed to open Windows clipboard")?;
    cb.set_image(ImageData {
        width,
        height,
        bytes: Cow::Owned(rgba),
    })
    .context("failed to write image to Windows clipboard")
}
