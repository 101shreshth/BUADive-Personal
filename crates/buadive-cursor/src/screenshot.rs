use anyhow::{anyhow, Result};
use base64::Engine;
use image::imageops::FilterType;
use image::{ImageBuffer, Rgba};
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    GetMonitorInfoW, MonitorFromWindow, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HDC, MONITORINFO, MONITOR_DEFAULTTONEAREST, SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetSystemMetrics, GetWindowRect, SM_CXSCREEN, SM_CYSCREEN,
};

/// PW_RENDERFULLCONTENT (Windows 8.1+): asks DWM for the full composited window frame
/// (adopted from trycua/cua & vercel-labs/agent-desktop).
const PW_RENDERFULLCONTENT: u32 = 0x0000_0002;

#[link(name = "user32")]
unsafe extern "system" {
    fn PrintWindow(hwnd: HWND, hdc_blt: HDC, n_flags: u32) -> i32;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScreenResolution {
    /// 854x480 max — fast, low-token visual fallback (~25-45 KB JPEG)
    P480,
    /// 1280x720 max — sharp text & dense icon visual fallback (~70-120 KB JPEG)
    P720,
}

impl ScreenResolution {
    pub fn from_str_loose(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "720" | "720p" | "hd" | "high" => ScreenResolution::P720,
            _ => ScreenResolution::P480,
        }
    }

    pub fn max_dims(&self) -> (u32, u32) {
        match self {
            ScreenResolution::P480 => (854, 480),
            ScreenResolution::P720 => (1280, 720),
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            ScreenResolution::P480 => "480p",
            ScreenResolution::P720 => "720p",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScreenshotScope {
    Screen,
    Window,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreenshotResult {
    pub mime_type: String,
    pub base64_data: String,
    pub resolution: String,
    pub img_width: u32,
    pub img_height: u32,
    pub orig_left: i32,
    pub orig_top: i32,
    pub orig_width: i32,
    pub orig_height: i32,
    pub size_bytes: usize,
}

/// Captures a fast GDI screenshot (foreground window or primary screen) scaled to 480p or 720p JPEG.
pub fn capture_screenshot(
    resolution: ScreenResolution,
    scope: ScreenshotScope,
    annotate_rects: &[(i32, i32, i32, i32)],
) -> Result<ScreenshotResult> {
    let (target_hwnd, left, top, width, height) = unsafe {
        match scope {
            ScreenshotScope::Window => {
                let fg = GetForegroundWindow();
                let mut r = RECT::default();
                if !fg.0.is_null() && GetWindowRect(fg, &mut r).is_ok() && (r.right - r.left) > 40 && (r.bottom - r.top) > 40 {
                    (Some(fg), r.left, r.top, r.right - r.left, r.bottom - r.top)
                } else {
                    (None, 0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN))
                }
            }
            ScreenshotScope::Screen => {
                let fg = GetForegroundWindow();
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if !fg.0.is_null()
                    && GetMonitorInfoW(MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool()
                {
                    let r = mi.rcMonitor;
                    (None, r.left, r.top, r.right - r.left, r.bottom - r.top)
                } else {
                    (None, 0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN))
                }
            }
        }
    };

    if width <= 0 || height <= 0 {
        return Err(anyhow!("invalid capture dimensions {}x{}", width, height));
    }

    let bgra = capture_region_bgra(target_hwnd, left, top, width, height)?;

    // Convert BGRA -> RGBA ImageBuffer
    let mut rgba_bytes = vec![0u8; (width * height * 4) as usize];
    for (src, dst) in bgra.chunks_exact(4).zip(rgba_bytes.chunks_exact_mut(4)) {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = 255;
    }

    let mut img: ImageBuffer<Rgba<u8>, Vec<u8>> =
        ImageBuffer::from_raw(width as u32, height as u32, rgba_bytes)
            .ok_or_else(|| anyhow!("failed to build RGBA image buffer"))?;

    // Optional lightweight Set-of-Mark cyan outlines on interactive boxes
    for &(rl, rt, rr, rb) in annotate_rects.iter().take(40) {
        let x0 = (rl - left).clamp(0, width - 1) as u32;
        let y0 = (rt - top).clamp(0, height - 1) as u32;
        let x1 = (rr - left).clamp(0, width - 1) as u32;
        let y1 = (rb - top).clamp(0, height - 1) as u32;
        if x1 > x0 + 2 && y1 > y0 + 2 {
            let cyan = Rgba([0, 210, 255, 255]);
            for x in x0..=x1 {
                img.put_pixel(x, y0, cyan);
                img.put_pixel(x, y1, cyan);
            }
            for y in y0..=y1 {
                img.put_pixel(x0, y, cyan);
                img.put_pixel(x1, y, cyan);
            }
        }
    }

    let (max_w, max_h) = resolution.max_dims();
    let dynamic = image::DynamicImage::ImageRgba8(img);
    let resized = if dynamic.width() > max_w || dynamic.height() > max_h {
        dynamic.resize(max_w, max_h, FilterType::Triangle)
    } else {
        dynamic
    };

    let img_width = resized.width();
    let img_height = resized.height();
    let rgb = resized.to_rgb8();

    let mut buf = Cursor::new(Vec::new());
    let quality = match resolution {
        ScreenResolution::P480 => 76,
        ScreenResolution::P720 => 84,
    };
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality);
    enc.encode_image(&rgb)?;

    let bytes = buf.into_inner();
    let size_bytes = bytes.len();
    let base64_data = base64::engine::general_purpose::STANDARD.encode(&bytes);

    Ok(ScreenshotResult {
        mime_type: "image/jpeg".to_string(),
        base64_data,
        resolution: resolution.label().to_string(),
        img_width,
        img_height,
        orig_left: left,
        orig_top: top,
        orig_width: width,
        orig_height: height,
        size_bytes,
    })
}

fn capture_region_bgra(
    target_hwnd: Option<HWND>,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> Result<Vec<u8>> {
    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return Err(anyhow!("GetDC(None) failed"));
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        let bmp = CreateCompatibleBitmap(screen_dc, width, height);
        if mem_dc.is_invalid() || bmp.is_invalid() {
            if !bmp.is_invalid() {
                let _ = DeleteObject(bmp);
            }
            if !mem_dc.is_invalid() {
                let _ = DeleteDC(mem_dc);
            }
            ReleaseDC(None, screen_dc);
            return Err(anyhow!("failed to allocate compatible GDI bitmap"));
        }

        let old = SelectObject(mem_dc, bmp);
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut pixels = vec![0u8; (width * height * 4) as usize];
        let mut used_print_window = false;
        let mut captured = false;
        if let Some(hwnd) = target_hwnd {
            if PrintWindow(hwnd, mem_dc, PW_RENDERFULLCONTENT) != 0 {
                captured = true;
                used_print_window = true;
            }
        }
        if !captured {
            captured = BitBlt(mem_dc, 0, 0, width, height, screen_dc, left, top, SRCCOPY).is_ok();
        }

        let mut lines = if captured {
            GetDIBits(
                mem_dc,
                bmp,
                0,
                height as u32,
                Some(pixels.as_mut_ptr() as *mut core::ffi::c_void),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };

        // Some OpenGL/Vulkan/DirectX apps (e.g. 3D viewports) return an all-black frame via PrintWindow;
        // detect that quickly by sampling pixels and fall back to DWM desktop BitBlt!
        if used_print_window && lines > 0 && is_nearly_all_black(&pixels) {
            if BitBlt(mem_dc, 0, 0, width, height, screen_dc, left, top, SRCCOPY).is_ok() {
                lines = GetDIBits(
                    mem_dc,
                    bmp,
                    0,
                    height as u32,
                    Some(pixels.as_mut_ptr() as *mut core::ffi::c_void),
                    &mut bmi,
                    DIB_RGB_COLORS,
                );
            }
        }

        let _ = SelectObject(mem_dc, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);

        if !captured || lines == 0 {
            return Err(anyhow!("PrintWindow / BitBlt / GetDIBits capture failed"));
        }
        Ok(pixels)
    }
}

fn is_nearly_all_black(bgra: &[u8]) -> bool {
    if bgra.len() < 4096 {
        return false;
    }
    let step = (bgra.len() / 4 / 256).max(1) * 4;
    let mut non_black = 0usize;
    let mut sampled = 0usize;
    let mut i = 0usize;
    while i + 3 < bgra.len() {
        if bgra[i] > 8 || bgra[i + 1] > 8 || bgra[i + 2] > 8 {
            non_black += 1;
        }
        sampled += 1;
        i += step;
    }
    sampled > 0 && non_black * 40 < sampled
}
