use anyhow::{anyhow, Result};
use fontdue::{Font, FontSettings};
use serde::{Deserialize, Serialize};
use std::sync::{mpsc, OnceLock};
use std::time::{Duration, Instant};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform,
};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW,
    RegisterClassW, SetWindowPos, ShowWindow, TranslateMessage, UpdateLayeredWindow, CS_HREDRAW,
    CS_VREDRAW, HWND_TOPMOST, MSG, PM_REMOVE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE,
    SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum AnnotationItem {
    #[serde(alias = "rect", alias = "highlight")]
    Box {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        fill_alpha: Option<u8>,
    },
    #[serde(alias = "oval", alias = "ellipse")]
    Circle {
        cx: i32,
        cy: i32,
        rx: i32,
        #[serde(default)]
        ry: Option<i32>,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        label: Option<String>,
    },
    Arrow {
        from_x: i32,
        from_y: i32,
        to_x: i32,
        to_y: i32,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        label: Option<String>,
    },
    #[serde(alias = "polyline", alias = "stroke", alias = "freehand")]
    Line {
        points: Vec<(i32, i32)>,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        width: Option<f32>,
    },
    #[serde(alias = "text", alias = "callout")]
    Label {
        x: i32,
        y: i32,
        text: String,
        #[serde(default)]
        color: Option<String>,
    },
}

enum AnnotateCmd {
    Show {
        items: Vec<AnnotationItem>,
        duration_ms: u64,
        append: bool,
    },
    Clear,
}

static OVERLAY: OnceLock<mpsc::Sender<AnnotateCmd>> = OnceLock::new();

fn overlay_tx() -> Result<&'static mpsc::Sender<AnnotateCmd>> {
    if let Some(tx) = OVERLAY.get() {
        return Ok(tx);
    }
    let (tx, rx) = mpsc::channel::<AnnotateCmd>();
    std::thread::Builder::new()
        .name("buadive-screen-annotate".into())
        .spawn(move || {
            if let Err(e) = run_annotate_loop(rx) {
                tracing::warn!("Screen annotation overlay loop ended: {e:#}");
            }
        })?;
    let _ = OVERLAY.set(tx);
    OVERLAY
        .get()
        .ok_or_else(|| anyhow!("failed to initialize screen annotation overlay"))
}

/// Draws one or more click-through highlights, boxes, circles, arrows, freehand lines, and
/// callout labels directly over the user's Windows desktop without stealing focus or blocking input.
///
/// `duration_ms == 0` persists until `clear_screen_annotations()` is called; default is 9000 ms.
pub fn show_screen_annotations(
    items: Vec<AnnotationItem>,
    duration_ms: u64,
    append: bool,
) -> Result<usize> {
    if items.is_empty() {
        return Err(anyhow!("annotate_screen requires at least one annotation item"));
    }
    let count = items.len();
    overlay_tx()?
        .send(AnnotateCmd::Show {
            items,
            duration_ms,
            append,
        })
        .map_err(|_| anyhow!("screen annotation overlay channel closed"))?;
    Ok(count)
}

/// Immediately hides and clears all active on-screen annotations.
pub fn clear_screen_annotations() -> Result<()> {
    if let Some(tx) = OVERLAY.get() {
        let _ = tx.send(AnnotateCmd::Clear);
    }
    Ok(())
}

unsafe extern "system" fn annotate_wnd_proc(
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

fn create_annotate_window() -> Result<HWND> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class_name = w!("BUADiveScreenAnnotateClass");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(annotate_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("BUADive Screen Annotations"),
            WS_POPUP,
            0,
            0,
            16,
            16,
            None,
            None,
            hinstance,
            None,
        )?;
        if hwnd.0.is_null() {
            return Err(anyhow!("CreateWindowExW for screen annotations returned null"));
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

fn run_annotate_loop(rx: mpsc::Receiver<AnnotateCmd>) -> Result<()> {
    let font = load_ui_font();
    let hwnd = create_annotate_window()?;
    let mut active_items: Vec<AnnotationItem> = Vec::new();
    let mut expires_at: Option<Instant> = None;
    let mut visible = false;

    loop {
        pump_messages();
        let wait = if visible {
            Duration::from_millis(45)
        } else {
            Duration::from_millis(120)
        };

        let mut dirty = false;
        match rx.recv_timeout(wait) {
            Ok(AnnotateCmd::Show {
                items,
                duration_ms,
                append,
            }) => {
                if append {
                    active_items.extend(items);
                } else {
                    active_items = items;
                }
                expires_at = if duration_ms == 0 {
                    None
                } else {
                    Some(Instant::now() + Duration::from_millis(duration_ms.clamp(500, 120_000)))
                };
                dirty = true;
            }
            Ok(AnnotateCmd::Clear) => {
                active_items.clear();
                expires_at = None;
                if visible {
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                    visible = false;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if visible {
            if let Some(exp) = expires_at {
                if Instant::now() >= exp {
                    active_items.clear();
                    expires_at = None;
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                    visible = false;
                    dirty = false;
                }
            }
        }

        if dirty && !active_items.is_empty() {
            if let Some((ox, oy, pixmap)) = render_annotations(&active_items, font.as_ref()) {
                present_layered_pixmap(hwnd, ox, oy, &pixmap);
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                    if !visible {
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        visible = true;
                    }
                }
            }
        }
    }

    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    Ok(())
}

/// Computes the tight virtual-desktop bounding box covering every annotation item + label margins.
pub fn compute_bounds(items: &[AnnotationItem]) -> Option<(i32, i32, i32, i32)> {
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;

    let mut include = |x: i32, y: i32| {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    };

    for item in items {
        match item {
            AnnotationItem::Box {
                x,
                y,
                width,
                height,
                label,
                ..
            } => {
                include(*x, *y);
                include(*x + (*width).max(4), *y + (*height).max(4));
                if let Some(l) = label {
                    let est_w = (l.chars().count() as i32 * 9 + 44).min(380);
                    include(*x, *y - 40);
                    include(*x + est_w, *y);
                }
            }
            AnnotationItem::Circle {
                cx,
                cy,
                rx,
                ry,
                label,
                ..
            } => {
                let ry = ry.unwrap_or(*rx).abs().max(4);
                let rx = rx.abs().max(4);
                include(cx - rx, cy - ry);
                include(cx + rx, cy + ry);
                if let Some(l) = label {
                    let est_w = (l.chars().count() as i32 * 9 + 44).min(380);
                    include(cx - rx, cy - ry - 40);
                    include(cx - rx + est_w, cy - ry);
                }
            }
            AnnotationItem::Arrow {
                from_x,
                from_y,
                to_x,
                to_y,
                label,
                ..
            } => {
                include(*from_x, *from_y);
                include(*to_x, *to_y);
                if let Some(l) = label {
                    let est_w = (l.chars().count() as i32 * 9 + 44).min(380);
                    include(from_x - 24, from_y - 40);
                    include(from_x + est_w, from_y + 12);
                }
            }
            AnnotationItem::Line { points, .. } => {
                for &(px, py) in points {
                    include(px, py);
                }
            }
            AnnotationItem::Label { x, y, text, .. } => {
                let est_w = (text.chars().count() as i32 * 9 + 44).min(420);
                include(*x, *y);
                include(x + est_w, y + 36);
            }
        }
    }

    if min_x == i32::MAX {
        return None;
    }
    let pad = 28;
    let l = min_x - pad;
    let t = min_y - pad;
    let r = max_x + pad;
    let b = max_y + pad;
    let w = (r - l).clamp(16, 3840);
    let h = (b - t).clamp(16, 2160);
    Some((l, t, w, h))
}

fn render_annotations(items: &[AnnotationItem], font: Option<&Font>) -> Option<(i32, i32, Pixmap)> {
    let (ox, oy, w, h) = compute_bounds(items)?;
    let mut pixmap = Pixmap::new(w as u32, h as u32)?;

    for item in items {
        match item {
            AnnotationItem::Box {
                x,
                y,
                width,
                height,
                color,
                label,
                fill_alpha,
            } => {
                let rgb = parse_color(color.as_deref());
                let lx = (*x - ox) as f32;
                let ly = (*y - oy) as f32;
                let lw = (*width).max(6) as f32;
                let lh = (*height).max(6) as f32;

                // Soft outer neon glow
                if let Some(glow_path) = rounded_rect(lx - 3.0, ly - 3.0, lw + 6.0, lh + 6.0, 10.0) {
                    let mut gp = Paint::default();
                    gp.set_color(Color::from_rgba8(rgb.0, rgb.1, rgb.2, 65));
                    gp.anti_alias = true;
                    pixmap.stroke_path(
                        &glow_path,
                        &gp,
                        &Stroke { width: 7.0, ..Stroke::default() },
                        Transform::identity(),
                        None,
                    );
                }

                // Translucent highlight fill + crisp accent outline
                if let Some(path) = rounded_rect(lx, ly, lw, lh, 7.0) {
                    let mut fill = Paint::default();
                    fill.set_color(Color::from_rgba8(
                        rgb.0,
                        rgb.1,
                        rgb.2,
                        fill_alpha.unwrap_or(36),
                    ));
                    fill.anti_alias = true;
                    pixmap.fill_path(&path, &fill, FillRule::Winding, Transform::identity(), None);

                    let mut border = Paint::default();
                    border.set_color(Color::from_rgba8(rgb.0, rgb.1, rgb.2, 245));
                    border.anti_alias = true;
                    pixmap.stroke_path(
                        &path,
                        &border,
                        &Stroke { width: 3.0, ..Stroke::default() },
                        Transform::identity(),
                        None,
                    );
                }

                if let Some(text) = label.as_deref().filter(|s| !s.trim().is_empty()) {
                    let py = (ly - 34.0).max(4.0);
                    draw_callout_pill(&mut pixmap, lx, py, text, rgb, font);
                }
            }

            AnnotationItem::Circle {
                cx,
                cy,
                rx,
                ry,
                color,
                label,
            } => {
                let rgb = parse_color(color.as_deref());
                let lcx = (*cx - ox) as f32;
                let lcy = (*cy - oy) as f32;
                let rx_f = rx.abs().max(6) as f32;
                let ry_f = ry.unwrap_or(*rx).abs().max(6) as f32;

                if let Some(path) = ellipse_path(lcx, lcy, rx_f, ry_f) {
                    let mut glow = Paint::default();
                    glow.set_color(Color::from_rgba8(rgb.0, rgb.1, rgb.2, 65));
                    glow.anti_alias = true;
                    pixmap.stroke_path(
                        &path,
                        &glow,
                        &Stroke { width: 8.0, ..Stroke::default() },
                        Transform::identity(),
                        None,
                    );

                    let mut fill = Paint::default();
                    fill.set_color(Color::from_rgba8(rgb.0, rgb.1, rgb.2, 28));
                    fill.anti_alias = true;
                    pixmap.fill_path(&path, &fill, FillRule::Winding, Transform::identity(), None);

                    let mut border = Paint::default();
                    border.set_color(Color::from_rgba8(rgb.0, rgb.1, rgb.2, 245));
                    border.anti_alias = true;
                    pixmap.stroke_path(
                        &path,
                        &border,
                        &Stroke { width: 3.2, ..Stroke::default() },
                        Transform::identity(),
                        None,
                    );
                }

                if let Some(text) = label.as_deref().filter(|s| !s.trim().is_empty()) {
                    let py = (lcy - ry_f - 34.0).max(4.0);
                    draw_callout_pill(&mut pixmap, (lcx - rx_f).max(4.0), py, text, rgb, font);
                }
            }

            AnnotationItem::Arrow {
                from_x,
                from_y,
                to_x,
                to_y,
                color,
                label,
            } => {
                let rgb = parse_color(color.as_deref());
                let x0 = (*from_x - ox) as f32;
                let y0 = (*from_y - oy) as f32;
                let x1 = (*to_x - ox) as f32;
                let y1 = (*to_y - oy) as f32;
                let dx = x1 - x0;
                let dy = y1 - y0;
                let len = dx.hypot(dy).max(1.0);
                let ux = dx / len;
                let uy = dy / len;
                let head_len = 18.0f32.min(len * 0.45);
                let head_w = 10.0f32;
                let shaft_end_x = x1 - ux * (head_len * 0.7);
                let shaft_end_y = y1 - uy * (head_len * 0.7);

                let mut pb = PathBuilder::new();
                pb.move_to(x0, y0);
                pb.line_to(shaft_end_x, shaft_end_y);
                if let Some(shaft) = pb.finish() {
                    let mut glow = Paint::default();
                    glow.set_color(Color::from_rgba8(rgb.0, rgb.1, rgb.2, 75));
                    glow.anti_alias = true;
                    pixmap.stroke_path(
                        &shaft,
                        &glow,
                        &Stroke {
                            width: 9.0,
                            line_cap: LineCap::Round,
                            ..Stroke::default()
                        },
                        Transform::identity(),
                        None,
                    );

                    let mut line_p = Paint::default();
                    line_p.set_color(Color::from_rgba8(rgb.0, rgb.1, rgb.2, 250));
                    line_p.anti_alias = true;
                    pixmap.stroke_path(
                        &shaft,
                        &line_p,
                        &Stroke {
                            width: 4.0,
                            line_cap: LineCap::Round,
                            ..Stroke::default()
                        },
                        Transform::identity(),
                        None,
                    );
                }

                // Crisp filled arrowhead
                let bx = x1 - ux * head_len;
                let by = y1 - uy * head_len;
                let px = -uy * head_w;
                let py = ux * head_w;
                let mut head_pb = PathBuilder::new();
                head_pb.move_to(x1, y1);
                head_pb.line_to(bx + px, by + py);
                head_pb.line_to(bx - px, by - py);
                head_pb.close();
                if let Some(head) = head_pb.finish() {
                    let mut hp = Paint::default();
                    hp.set_color(Color::from_rgba8(rgb.0, rgb.1, rgb.2, 255));
                    hp.anti_alias = true;
                    pixmap.fill_path(&head, &hp, FillRule::Winding, Transform::identity(), None);
                }

                if let Some(text) = label.as_deref().filter(|s| !s.trim().is_empty()) {
                    let pill_y = (y0 - 34.0).max(4.0);
                    draw_callout_pill(&mut pixmap, (x0 - 12.0).max(4.0), pill_y, text, rgb, font);
                }
            }

            AnnotationItem::Line {
                points,
                color,
                width,
            } => {
                if points.len() < 2 {
                    continue;
                }
                let rgb = parse_color(color.as_deref());
                let stroke_w = width.unwrap_or(4.0).clamp(1.5, 24.0);
                let mut pb = PathBuilder::new();
                pb.move_to((points[0].0 - ox) as f32, (points[0].1 - oy) as f32);
                for &(px, py) in &points[1..] {
                    pb.line_to((px - ox) as f32, (py - oy) as f32);
                }
                if let Some(path) = pb.finish() {
                    let mut glow = Paint::default();
                    glow.set_color(Color::from_rgba8(rgb.0, rgb.1, rgb.2, 65));
                    glow.anti_alias = true;
                    pixmap.stroke_path(
                        &path,
                        &glow,
                        &Stroke {
                            width: stroke_w + 4.5,
                            line_cap: LineCap::Round,
                            line_join: LineJoin::Round,
                            ..Stroke::default()
                        },
                        Transform::identity(),
                        None,
                    );

                    let mut p = Paint::default();
                    p.set_color(Color::from_rgba8(rgb.0, rgb.1, rgb.2, 245));
                    p.anti_alias = true;
                    pixmap.stroke_path(
                        &path,
                        &p,
                        &Stroke {
                            width: stroke_w,
                            line_cap: LineCap::Round,
                            line_join: LineJoin::Round,
                            ..Stroke::default()
                        },
                        Transform::identity(),
                        None,
                    );
                }
            }

            AnnotationItem::Label { x, y, text, color } => {
                let rgb = parse_color(color.as_deref());
                draw_callout_pill(
                    &mut pixmap,
                    (*x - ox) as f32,
                    (*y - oy) as f32,
                    text,
                    rgb,
                    font,
                );
            }
        }
    }

    Some((ox, oy, pixmap))
}

fn draw_callout_pill(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    text: &str,
    accent: (u8, u8, u8),
    font: Option<&Font>,
) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let clean: String = if trimmed.chars().count() > 44 {
        format!("{}…", trimmed.chars().take(43).collect::<String>())
    } else {
        trimmed.to_string()
    };
    let font_size = 14.0f32;
    let text_w = measure_text(&clean, font_size, font);
    let max_w = (pixmap.width() as f32 - x - 6.0).max(60.0);
    let pill_w = (text_w + 30.0).clamp(56.0, max_w);
    let pill_h = 28.0;

    if let Some(path) = rounded_rect(x, y, pill_w, pill_h, 14.0) {
        let mut bg = Paint::default();
        bg.set_color(Color::from_rgba8(9, 10, 14, 242));
        bg.anti_alias = true;
        pixmap.fill_path(&path, &bg, FillRule::Winding, Transform::identity(), None);

        let mut rim = Paint::default();
        rim.set_color(Color::from_rgba8(accent.0, accent.1, accent.2, 230));
        rim.anti_alias = true;
        pixmap.stroke_path(
            &path,
            &rim,
            &Stroke { width: 1.6, ..Stroke::default() },
            Transform::identity(),
            None,
        );
    }

    if let Some(dot) = PathBuilder::from_circle(x + 11.0, y + pill_h * 0.5, 3.5) {
        let mut dp = Paint::default();
        dp.set_color(Color::from_rgba8(accent.0, accent.1, accent.2, 255));
        dp.anti_alias = true;
        pixmap.fill_path(&dot, &dp, FillRule::Winding, Transform::identity(), None);
    }

    if let Some(f) = font {
        draw_text_premul(
            pixmap,
            f,
            &clean,
            font_size,
            (x + 20.0) as i32,
            (y + 19.0) as i32,
            (248, 250, 252),
        );
    }
}

pub fn parse_color(name: Option<&str>) -> (u8, u8, u8) {
    let Some(raw) = name.map(str::trim).filter(|s| !s.is_empty()) else {
        return (56, 189, 248); // Electric sky cyan default
    };
    if let Some(hex) = raw.strip_prefix('#') {
        if hex.len() == 6 {
            if let (Ok(r), Ok(g), Ok(b)) = (
                u8::from_str_radix(&hex[0..2], 16),
                u8::from_str_radix(&hex[2..4], 16),
                u8::from_str_radix(&hex[4..6], 16),
            ) {
                return (r, g, b);
            }
        }
    }
    match raw.to_ascii_lowercase().as_str() {
        "green" | "lime" | "emerald" => (34, 197, 94),
        "yellow" | "amber" | "gold" => (250, 204, 21),
        "orange" => (251, 146, 60),
        "red" | "crimson" => (239, 68, 68),
        "pink" | "magenta" | "rose" => (236, 72, 153),
        "purple" | "violet" => (168, 85, 247),
        "white" => (248, 250, 252),
        "blue" | "cyan" | "sky" => (56, 189, 248),
        _ => (56, 189, 248),
    }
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

fn ellipse_path(cx: f32, cy: f32, rx: f32, ry: f32) -> Option<tiny_skia::Path> {
    let segs = 40;
    let mut pb = PathBuilder::new();
    for i in 0..=segs {
        let theta = 2.0 * std::f32::consts::PI * (i as f32) / (segs as f32);
        let px = cx + rx * theta.cos();
        let py = cy + ry * theta.sin();
        if i == 0 {
            pb.move_to(px, py);
        } else {
            pb.line_to(px, py);
        }
    }
    pb.close();
    pb.finish()
}

fn measure_text(text: &str, px: f32, font: Option<&Font>) -> f32 {
    let Some(f) = font else {
        return text.chars().count() as f32 * 7.8;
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
                data[idx] = (rgb.0 as f32 * sa + data[idx] as f32 * inv).min(255.0) as u8;
                data[idx + 1] = (rgb.1 as f32 * sa + data[idx + 1] as f32 * inv).min(255.0) as u8;
                data[idx + 2] = (rgb.2 as f32 * sa + data[idx + 2] as f32 * inv).min(255.0) as u8;
                data[idx + 3] = (sa * 255.0 + data[idx + 3] as f32 * inv).min(255.0) as u8;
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
                biHeight: -h,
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

        let src = pixmap.data();
        let dst = std::slice::from_raw_parts_mut(bits_ptr as *mut u8, (w * h * 4) as usize);
        for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = s[3];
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

fn pump_messages() {
    let mut msg = MSG::default();
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_tight_overlay_bounds_and_renders_all_primitives() {
        let items = vec![
            AnnotationItem::Box {
                x: 400,
                y: 300,
                width: 240,
                height: 36,
                color: Some("green".into()),
                label: Some("setup.exe is right here".into()),
                fill_alpha: None,
            },
            AnnotationItem::Arrow {
                from_x: 320,
                from_y: 250,
                to_x: 400,
                to_y: 315,
                color: Some("#FF6B6B".into()),
                label: None,
            },
            AnnotationItem::Circle {
                cx: 520,
                cy: 318,
                rx: 40,
                ry: Some(22),
                color: Some("yellow".into()),
                label: None,
            },
        ];
        let (ox, oy, w, h) = compute_bounds(&items).unwrap();
        assert!(ox < 320 && oy < 250 && w > 240 && h > 80);
        let rendered = render_annotations(&items, None).unwrap();
        assert!(rendered.2.data().iter().any(|&b| b > 0));
        assert_eq!(parse_color(Some("#FF6B6B")), (255, 107, 107));
        assert_eq!(parse_color(Some("green")), (34, 197, 94));
    }
}
