use anyhow::{anyhow, Result};
use buadive_core::SteeringHub;
use fontdue::{Font, FontSettings};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
    PeekMessageW, RegisterClassW, SetWindowPos, ShowWindow, TranslateMessage,
    UpdateLayeredWindow, CS_HREDRAW, CS_VREDRAW, HWND_TOPMOST, MSG, PM_REMOVE, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const CANVAS_W: i32 = 340;
const CANVAS_H: i32 = 120;
const CURSOR_TIP_X: i32 = 40;
const CURSOR_TIP_Y: i32 = 40;

#[derive(Debug, Clone)]
pub struct CursorState {
    pub x: i32,
    pub y: i32,
    pub label: String,
    pub visible: bool,
}

enum CursorCmd {
    GlideTo {
        x: i32,
        y: i32,
        duration_ms: u64,
        label: String,
        ripple: bool,
        done: Option<tokio::sync::oneshot::Sender<bool>>,
    },
    ShowLabel {
        label: String,
    },
    Hide,
    Shutdown,
}

/// Skydive-style animated Win32 layered cursor overlay with glowing cobalt cursor,
/// smooth curved glide, click ripple, floating action pill, and instant human-override stop.
#[derive(Clone)]
pub struct CursorAnimator {
    tx: mpsc::Sender<CursorCmd>,
}

impl CursorAnimator {
    pub fn start(hub: SteeringHub, human_override: bool) -> Result<Self> {
        let (tx, rx) = mpsc::channel::<CursorCmd>();

        std::thread::Builder::new()
            .name("buadive-cursor-overlay".into())
            .spawn(move || {
                if let Err(e) = run_overlay_loop(rx, hub, human_override) {
                    tracing::warn!("Cursor overlay thread ended: {e:#}");
                }
            })?;

        Ok(Self { tx })
    }

    /// Smoothly glides the visual agent cursor along an eased curve to `(x, y)` with a micro pill.
    /// Returns `false` if interrupted by human override or `Esc`.
    pub async fn glide_to(
        &self,
        x: i32,
        y: i32,
        duration_ms: u64,
        label: impl Into<String>,
        ripple: bool,
    ) -> bool {
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        if self
            .tx
            .send(CursorCmd::GlideTo {
                x,
                y,
                duration_ms,
                label: label.into(),
                ripple,
                done: Some(done_tx),
            })
            .is_err()
        {
            return true;
        }
        done_rx.await.unwrap_or(true)
    }

    pub fn set_label(&self, label: impl Into<String>) {
        let _ = self.tx.send(CursorCmd::ShowLabel {
            label: label.into(),
        });
    }

    pub fn hide(&self) {
        let _ = self.tx.send(CursorCmd::Hide);
    }

    pub fn shutdown(&self) {
        let _ = self.tx.send(CursorCmd::Shutdown);
    }
}

unsafe extern "system" fn cursor_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn load_ui_font() -> Option<Font> {
    for path in [
        r"C:\Windows\Fonts\segoeuib.ttf",
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arialbd.ttf",
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            if let Ok(font) = Font::from_bytes(bytes, FontSettings::default()) {
                return Some(font);
            }
        }
    }
    None
}

fn run_overlay_loop(
    rx: mpsc::Receiver<CursorCmd>,
    hub: SteeringHub,
    human_override: bool,
) -> Result<()> {
    let font = load_ui_font();
    let hwnd = create_cursor_window()?;
    let mut current_pos = get_mouse_pos();
    let mut visible = false;

    loop {
        pump_messages();
        let cmd = match rx.recv_timeout(Duration::from_millis(25)) {
            Ok(c) => c,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        match cmd {
            CursorCmd::Shutdown => break,
            CursorCmd::Hide => {
                if visible {
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                    visible = false;
                }
            }
            CursorCmd::ShowLabel { label } => {
                render_cursor_frame(hwnd, current_pos.0, current_pos.1, &label, 0.0, font.as_ref());
                if !visible {
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    }
                    visible = true;
                }
            }
            CursorCmd::GlideTo {
                x,
                y,
                duration_ms,
                label,
                ripple,
                done,
            } => {
                if !visible {
                    current_pos = get_mouse_pos();
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    }
                    visible = true;
                }

                let start_pos = current_pos;
                let dx = (x - start_pos.0) as f32;
                let dy = (y - start_pos.1) as f32;
                let dist = (dx * dx + dy * dy).sqrt();
                let dur = Duration::from_millis(if dist < 8.0 { 40 } else { duration_ms.clamp(60, 450) });

                // Gentle quadratic Bezier arc control point for organic Skydive-style glide
                let mid_x = (start_pos.0 + x) as f32 * 0.5;
                let mid_y = (start_pos.1 + y) as f32 * 0.5;
                let perp_scale = (dist * 0.10).min(42.0);
                let ctrl_x = mid_x - (dy / dist.max(1.0)) * perp_scale;
                let ctrl_y = mid_y + (dx / dist.max(1.0)) * perp_scale;

                let initial_physical_mouse = get_mouse_pos();
                let started = Instant::now();
                let mut aborted = false;

                loop {
                    pump_messages();
                    if hub.is_cancelled() || is_escape_pressed() {
                        hub.request_cancel();
                        aborted = true;
                        break;
                    }
                    if human_override {
                        let now_mouse = get_mouse_pos();
                        let moved = ((now_mouse.0 - initial_physical_mouse.0).pow(2)
                            + (now_mouse.1 - initial_physical_mouse.1).pow(2))
                            as f32;
                        if moved > 130.0 * 130.0 {
                            tracing::info!("Human mouse override detected — pausing/cancelling automation");
                            hub.request_cancel();
                            aborted = true;
                            break;
                        }
                    }

                    let t = (started.elapsed().as_secs_f32() / dur.as_secs_f32()).clamp(0.0, 1.0);
                    // Ease-out cubic
                    let e = 1.0 - (1.0 - t).powi(3);
                    let inv = 1.0 - e;
                    let px = (inv * inv * start_pos.0 as f32
                        + 2.0 * inv * e * ctrl_x
                        + e * e * x as f32)
                        .round() as i32;
                    let py = (inv * inv * start_pos.1 as f32
                        + 2.0 * inv * e * ctrl_y
                        + e * e * y as f32)
                        .round() as i32;

                    current_pos = (px, py);
                    render_cursor_frame(hwnd, px, py, &label, 0.0, font.as_ref());

                    if t >= 1.0 {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(12));
                }

                if !aborted && ripple {
                    let ripple_start = Instant::now();
                    let ripple_dur = Duration::from_millis(150);
                    while ripple_start.elapsed() < ripple_dur {
                        pump_messages();
                        let rt = (ripple_start.elapsed().as_secs_f32()
                            / ripple_dur.as_secs_f32())
                        .clamp(0.0, 1.0);
                        render_cursor_frame(hwnd, x, y, &label, rt, font.as_ref());
                        std::thread::sleep(Duration::from_millis(14));
                    }
                    render_cursor_frame(hwnd, x, y, &label, 0.0, font.as_ref());
                }

                if aborted && visible {
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                    visible = false;
                }

                if let Some(ch) = done {
                    let _ = ch.send(!aborted);
                }
            }
        }
    }

    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    Ok(())
}

fn create_cursor_window() -> Result<HWND> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class_name = w!("BUADiveCursorOverlayClass");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(cursor_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("BUADive Cursor"),
            WS_POPUP,
            0,
            0,
            CANVAS_W,
            CANVAS_H,
            None,
            None,
            hinstance,
            None,
        )?;
        if hwnd.0.is_null() {
            return Err(anyhow!("CreateWindowExW for cursor overlay returned null"));
        }
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        Ok(hwnd)
    }
}

fn render_cursor_frame(
    hwnd: HWND,
    tip_x: i32,
    tip_y: i32,
    label: &str,
    ripple_t: f32,
    font: Option<&Font>,
) {
    let Some(mut pixmap) = Pixmap::new(CANVAS_W as u32, CANVAS_H as u32) else {
        return;
    };

    let tx = CURSOR_TIP_X as f32;
    let ty = CURSOR_TIP_Y as f32;

    // 1. Expanding click ripple ring
    if ripple_t > 0.01 {
        let radius = 8.0 + ripple_t * 28.0;
        let alpha = ((1.0 - ripple_t) * 0.85).clamp(0.0, 1.0);
        if let Some(circle) = PathBuilder::from_circle(tx, ty, radius) {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba(0.18, 0.82, 1.0, alpha).unwrap());
            paint.anti_alias = true;
            let stroke = Stroke {
                width: 2.6 * (1.0 - ripple_t * 0.5),
                ..Stroke::default()
            };
            pixmap.stroke_path(&circle, &paint, &stroke, Transform::identity(), None);
        }
    }

    // 2. Soft cobalt glow aura around cursor tip
    if let Some(glow) = PathBuilder::from_circle(tx + 5.0, ty + 8.0, 16.0) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba(0.10, 0.58, 1.0, 0.24).unwrap());
        paint.anti_alias = true;
        pixmap.fill_path(&glow, &paint, FillRule::Winding, Transform::identity(), None);
    }

    // 3. Sleek glowing cobalt/cyan agent cursor arrow
    let mut pb = PathBuilder::new();
    pb.move_to(tx, ty);
    pb.line_to(tx + 1.0, ty + 23.0);
    pb.line_to(tx + 7.2, ty + 17.8);
    pb.line_to(tx + 12.2, ty + 26.5);
    pb.line_to(tx + 15.6, ty + 24.7);
    pb.line_to(tx + 10.7, ty + 16.0);
    pb.line_to(tx + 18.5, ty + 15.2);
    pb.close();

    if let Some(arrow) = pb.finish() {
        let mut fill = Paint::default();
        fill.set_color(Color::from_rgba8(22, 155, 255, 250));
        fill.anti_alias = true;
        pixmap.fill_path(&arrow, &fill, FillRule::Winding, Transform::identity(), None);

        let mut border = Paint::default();
        border.set_color(Color::from_rgba8(220, 248, 255, 255));
        border.anti_alias = true;
        let stroke = Stroke {
            width: 1.6,
            ..Stroke::default()
        };
        pixmap.stroke_path(&arrow, &border, &stroke, Transform::identity(), None);
    }

    // Tiny agent eyes/sparkle badge inside cursor body
    for (ex, ey) in [(tx + 5.8, ty + 10.6), (tx + 9.4, ty + 11.4)] {
        if let Some(dot) = PathBuilder::from_circle(ex, ey, 1.35) {
            let mut p = Paint::default();
            p.set_color(Color::from_rgba8(255, 255, 255, 255));
            p.anti_alias = true;
            pixmap.fill_path(&dot, &p, FillRule::Winding, Transform::identity(), None);
        }
    }

    // 4. Floating dark-glass micro action pill next to cursor
    let trimmed = label.trim();
    if !trimmed.is_empty() {
        let pill_text: String = if trimmed.chars().count() > 28 {
            format!("{}…", trimmed.chars().take(27).collect::<String>())
        } else {
            trimmed.to_string()
        };
        let font_size = 13.5f32;
        let text_w = measure_text(&pill_text, font_size, font);
        let pill_x = tx + 22.0;
        let pill_y = ty + 16.0;
        let pill_w = (text_w + 22.0).clamp(56.0, (CANVAS_W as f32) - pill_x - 8.0);
        let pill_h = 26.0;

        if let Some(pill_path) = rounded_rect(pill_x, pill_y, pill_w, pill_h, 13.0) {
            let mut bg = Paint::default();
            bg.set_color(Color::from_rgba8(12, 16, 26, 232));
            bg.anti_alias = true;
            pixmap.fill_path(&pill_path, &bg, FillRule::Winding, Transform::identity(), None);

            let mut rim = Paint::default();
            rim.set_color(Color::from_rgba8(56, 189, 248, 210));
            rim.anti_alias = true;
            pixmap.stroke_path(
                &pill_path,
                &rim,
                &Stroke {
                    width: 1.2,
                    ..Stroke::default()
                },
                Transform::identity(),
                None,
            );
        }

        // Cyan live dot inside pill
        if let Some(dot) = PathBuilder::from_circle(pill_x + 10.5, pill_y + pill_h * 0.5, 3.0) {
            let mut p = Paint::default();
            p.set_color(Color::from_rgba8(56, 224, 255, 255));
            p.anti_alias = true;
            pixmap.fill_path(&dot, &p, FillRule::Winding, Transform::identity(), None);
        }

        if let Some(f) = font {
            draw_text_premul(
                &mut pixmap,
                f,
                &pill_text,
                font_size,
                (pill_x + 18.0) as i32,
                (pill_y + 17.5) as i32,
                (238, 246, 255),
            );
        }
    }

    present_layered_pixmap(hwnd, tip_x - CURSOR_TIP_X, tip_y - CURSOR_TIP_Y, &pixmap);
}

fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w * 0.5).min(h * 0.5);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

fn measure_text(text: &str, px: f32, font: Option<&Font>) -> f32 {
    let Some(f) = font else {
        return text.chars().count() as f32 * 7.5;
    };
    text.chars().map(|c| f.metrics(c, px).advance_width).sum()
}

fn draw_text_premul(
    pixmap: &mut Pixmap,
    font: &Font,
    text: &str,
    px: f32,
    start_x: i32,
    baseline_y: i32,
    rgb: (u8, u8, u8),
) {
    let w = pixmap.width() as i32;
    let h = pixmap.height() as i32;
    let data = pixmap.data_mut();
    let mut pen_x = start_x as f32;

    for ch in text.chars() {
        let (metrics, bitmap) = font.rasterize(ch, px);
        let gx0 = pen_x.round() as i32 + metrics.xmin;
        let gy0 = baseline_y - metrics.height as i32 - metrics.ymin;

        for row in 0..metrics.height {
            let dy = gy0 + row as i32;
            if dy < 0 || dy >= h {
                continue;
            }
            for col in 0..metrics.width {
                let dx = gx0 + col as i32;
                if dx < 0 || dx >= w {
                    continue;
                }
                let cov = bitmap[row * metrics.width + col];
                if cov == 0 {
                    continue;
                }
                let idx = ((dy * w + dx) * 4) as usize;
                let sa = cov as f32 / 255.0;
                let inv = 1.0 - sa;
                // tiny-skia stores premultiplied RGBA
                let sr = rgb.0 as f32 * sa;
                let sg = rgb.1 as f32 * sa;
                let sb = rgb.2 as f32 * sa;
                data[idx] = (sr + data[idx] as f32 * inv).min(255.0) as u8;
                data[idx + 1] = (sg + data[idx + 1] as f32 * inv).min(255.0) as u8;
                data[idx + 2] = (sb + data[idx + 2] as f32 * inv).min(255.0) as u8;
                data[idx + 3] = ((sa * 255.0) + data[idx + 3] as f32 * inv).min(255.0) as u8;
            }
        }
        pen_x += metrics.advance_width;
    }
}

fn present_layered_pixmap(hwnd: HWND, screen_x: i32, screen_y: i32, pixmap: &Pixmap) {
    let w = pixmap.width() as i32;
    let h = pixmap.height() as i32;
    unsafe {
        let mem_dc = CreateCompatibleDC(None);
        if mem_dc.is_invalid() {
            return;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        let Ok(hbmp) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
        else {
            let _ = DeleteDC(mem_dc);
            return;
        };
        if bits_ptr.is_null() {
            let _ = DeleteObject(hbmp);
            let _ = DeleteDC(mem_dc);
            return;
        }

        // Convert premultiplied RGBA (tiny-skia) -> premultiplied BGRA (Win32 UpdateLayeredWindow)
        let src = pixmap.data();
        let dst = std::slice::from_raw_parts_mut(bits_ptr as *mut u8, (w * h * 4) as usize);
        for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            d[0] = s[2]; // B
            d[1] = s[1]; // G
            d[2] = s[0]; // R
            d[3] = s[3]; // A
        }

        let old = SelectObject(mem_dc, hbmp);
        let dst_pt = POINT {
            x: screen_x,
            y: screen_y,
        };
        let size = SIZE { cx: w, cy: h };
        let src_pt = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            hwnd,
            None,
            Some(&dst_pt),
            Some(&size),
            mem_dc,
            Some(&src_pt),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );

        let _ = SelectObject(mem_dc, old);
        let _ = DeleteObject(hbmp);
        let _ = DeleteDC(mem_dc);
    }
}

fn get_mouse_pos() -> (i32, i32) {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    (pt.x, pt.y)
}

fn is_escape_pressed() -> bool {
    unsafe { (GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8000) != 0 }
}

fn pump_messages() {
    let mut msg = MSG::default();
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
