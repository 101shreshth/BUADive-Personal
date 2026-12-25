use anyhow::{anyhow, Result};
use buadive_agent::AgentHarness;
use buadive_core::{AppConfig, SteeringHub};
use buadive_voice::VoiceEngine;
use fontdue::{Font, FontSettings};
use parking_lot::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, VK_SPACE, GetAsyncKeyState, VK_ESCAPE,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    GetSystemMetrics, KillTimer, LoadCursorW, LoadIconW, PostQuitMessage, RegisterClassW,
    SetCursor, SetTimer, SetWindowPos, ShowWindow, TranslateMessage, UpdateLayeredWindow,
    CS_HREDRAW, CS_VREDRAW, HTCLIENT, HWND_TOPMOST, IDC_ARROW, IDC_HAND, IDI_APPLICATION,
    MA_NOACTIVATE, MSG, SM_CXSCREEN, SWP_NOACTIVATE, SWP_NOSIZE, SW_SHOWNOACTIVATE, ULW_ALPHA,
    WM_APP, WM_DESTROY, WM_HOTKEY, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_NCHITTEST,
    WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::Win32::Graphics::Gdi::ScreenToClient;

const HOTKEY_TOGGLE_ID: i32 = 0xBD01;
const TIMER_ANIM_ID: usize = 1;
const TRAY_ICON_ID: u32 = 0xBD02;
const WM_TRAY_ICON: u32 = WM_APP + 17;

const IDLE_W: i32 = 248;
const IDLE_H: i32 = 36;
const EXP_W: i32 = 760;
const EXP_H: i32 = 112;
const RELEASE_HOTKEY: u32 = WM_APP + 20;

pub fn release_shortcut() {
    let raw = NOTCH_HWND.load(Ordering::Acquire);
    if raw != 0 {
        unsafe { windows::Win32::UI::WindowsAndMessaging::SendMessageW(
            HWND(raw as *mut _), RELEASE_HOTKEY, WPARAM(0), LPARAM(0)); }
    }
}

const REBIND: u32 = WM_APP + 19;
static ACTIVE_KEY: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
const WAKE: u32 = WM_APP + 18;
static NOTCH_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

pub fn wake() {
    let raw = NOTCH_HWND.load(Ordering::Acquire);
    if raw != 0 {
        unsafe { let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
            HWND(raw as *mut _), WAKE, WPARAM(0), LPARAM(0)); }
    }
}

pub struct NotchShared {
    pub harness: AgentHarness,
    pub voice: VoiceEngine,
    pub hub: SteeringHub,
    pub config: Arc<RwLock<AppConfig>>,
    pub open_companion: Arc<AtomicBool>,
}

struct NotchWindowState {
    shared: Arc<NotchShared>,
    font_bold: Option<Font>,
    font_reg: Option<Font>,
    expanded: bool,
    anim_progress: f32, // 0.0 = idle pill, 1.0 = expanded Dynamic Island
    last_tick: Instant,
    velocity: f32,
    scale: f32,
    wave: [f32; 16],
    timer_running: bool,
    stop_flash_until: Option<Instant>,
}

static NOTCH_STATE: std::sync::OnceLock<Arc<parking_lot::Mutex<Option<NotchWindowState>>>> =
    std::sync::OnceLock::new();

fn state_slot() -> &'static Arc<parking_lot::Mutex<Option<NotchWindowState>>> {
    NOTCH_STATE.get_or_init(|| Arc::new(parking_lot::Mutex::new(None)))
}

/// Spawns the native Win32 MacBook Pro–style Dynamic Notch overlay on a dedicated UI thread.
/// Uses zero idle CPU/GPU when collapsed and idle.
pub fn spawn_dynamic_notch(shared: Arc<NotchShared>) -> Result<()> {
    *state_slot().lock() = Some(NotchWindowState {
        shared: Arc::clone(&shared),
        font_bold: load_font(r"C:\Windows\Fonts\segoeuib.ttf"),
        font_reg: load_font(r"C:\Windows\Fonts\segoeui.ttf"),
        expanded: false,
        anim_progress: 0.0,
        last_tick: Instant::now(),
        velocity: 0.0,
        scale: 1.0,
        wave: [0.0; 16],
        timer_running: false,
        stop_flash_until: None,
    });

    std::thread::Builder::new()
        .name("buadive-dynamic-notch".into())
        .spawn(move || {
            if let Err(e) = run_notch_window(shared) {
                tracing::warn!("Dynamic Notch thread exited: {e:#}");
            }
        })?;
    Ok(())
}

fn load_font(path: &str) -> Option<Font> {
    std::fs::read(path)
        .ok()
        .and_then(|b| Font::from_bytes(b, FontSettings::default()).ok())
}

fn run_notch_window(shared: Arc<NotchShared>) -> Result<()> {
    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
    let init_x = (screen_w - IDLE_W) / 2;

    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class_name = w!("BUADiveDynamicNotchClass");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(notch_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("BUADive Dynamic Notch"),
            WS_POPUP,
            init_x,
            0,
            IDLE_W,
            IDLE_H,
            None,
            None,
            hinstance,
            None,
        )?;
        if hwnd.0.is_null() {
            return Err(anyhow!("CreateWindowExW for Dynamic Notch returned null"));
        }

        // Register global configurable hotkey (default: Alt+Shift+Space, non-conflicting with Handy!)
        let hotkey_str = shared.config.read().hotkeys.toggle_notch.clone();
        if let Ok((mods, vk)) = parse_hotkey(&hotkey_str) {
            if RegisterHotKey(hwnd, HOTKEY_TOGGLE_ID, mods | MOD_NOREPEAT, vk).is_ok() {
                ACTIVE_KEY.store(HOTKEY_TOGGLE_ID, Ordering::Release);
            } else {
                tracing::warn!("Shortcut {hotkey_str} unavailable. Click the notch or change it in Controls.");
            }
        }

        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            init_x,
            0,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE,
        );
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        add_tray_icon(hwnd);
        hwnd
    };

    NOTCH_HWND.store(hwnd.0 as isize, Ordering::Release);
    if let Some(st) = state_slot().lock().as_mut() {
        let scale = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd) } as f32 / 96.0;
        st.scale = scale.clamp(1.0, 3.0).min((screen_w - 32) as f32 / EXP_W as f32);
    }
    wake();
    // Initial render
    render_and_present(hwnd);

    // Lightweight periodic check ONLY when voice/agent is active or animating
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        remove_tray_icon(hwnd);
        let _ = UnregisterHotKey(hwnd, ACTIVE_KEY.swap(0, Ordering::AcqRel));
        let _ = DestroyWindow(hwnd);
    }
    Ok(())
}

fn add_tray_icon(hwnd: HWND) {
    unsafe {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: LoadIconW(GetModuleHandleW(None).unwrap_or_default(), windows::core::PCWSTR(1usize as _)).or_else(|_| LoadIconW(None, IDI_APPLICATION)).unwrap_or_default(),
            ..Default::default()
        };
        let tip = "BUA Dive · Click to toggle the mic · Right-click for the app";
        for (dst, src) in nid.szTip.iter_mut().zip(tip.encode_utf16()) {
            *dst = src;
        }
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

fn remove_tray_icon(hwnd: HWND) {
    unsafe {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

unsafe extern "system" fn notch_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        RELEASE_HOTKEY => {
            let old = ACTIVE_KEY.swap(0, Ordering::AcqRel);
            if old != 0 { let _ = unsafe { UnregisterHotKey(hwnd, old) }; }
            remove_tray_icon(hwnd);
            LRESULT(0)
        }
        REBIND => {
            let previous = ACTIVE_KEY.load(Ordering::Acquire);
            let new = if previous == HOTKEY_TOGGLE_ID { HOTKEY_TOGGLE_ID + 1 } else { HOTKEY_TOGGLE_ID };
            let mods = HOT_KEY_MODIFIERS(wparam.0 as u32);
            if unsafe { RegisterHotKey(hwnd, new, mods | MOD_NOREPEAT, lparam.0 as u32) }.is_err() {
                return LRESULT(0);
            }
            ACTIVE_KEY.store(new, Ordering::Release);
            if previous != 0 { let _ = unsafe { UnregisterHotKey(hwnd, previous) }; }
            LRESULT(1)
        }
        WM_HOTKEY => {
            if wparam.0 as i32 == ACTIVE_KEY.load(Ordering::Acquire) {
                toggle_mic(hwnd);
            }
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            if ev == WM_LBUTTONUP {
                toggle_mic(hwnd);
            } else if ev == WM_RBUTTONUP {
                if let Some(st) = state_slot().lock().as_ref() {
                    st.shared.open_companion.store(true, Ordering::SeqCst);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            handle_notch_click(hwnd, x, y);
            LRESULT(0)
        }
        WM_NCHITTEST => LRESULT(HTCLIENT as isize),
        WM_SETCURSOR => {
            let hand = is_cursor_over_stop(hwnd);
            if let Ok(cur) = unsafe { LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }) } {
                unsafe { SetCursor(cur) };
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WAKE => {
            if let Some(st) = state_slot().lock().as_mut() {
                st.last_tick = Instant::now();
                ensure_timer(hwnd, st, true);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_ANIM_ID {
                tick_notch_animation(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn ensure_timer(hwnd: HWND, st: &mut NotchWindowState, run: bool) {
    if run && !st.timer_running {
        unsafe {
            let _ = SetTimer(hwnd, TIMER_ANIM_ID, 16, None);
        }
        st.timer_running = true;
    } else if !run && st.timer_running {
        unsafe {
            let _ = KillTimer(hwnd, TIMER_ANIM_ID);
        }
        st.timer_running = false;
    }
}

fn toggle_mic(hwnd: HWND) {
    if let Some(st) = state_slot().lock().as_mut() {
        st.shared.voice.toggle_listening();
        st.last_tick = Instant::now();
        ensure_timer(hwnd, st, true);
    }
}

fn stop_button_bounds(anim_progress: f32) -> (f32, f32, f32, f32) {
    let w = IDLE_W as f32 + (EXP_W - IDLE_W) as f32 * anim_progress;
    let h = IDLE_H as f32 + (EXP_H - IDLE_H) as f32 * anim_progress;
    let right = w - 24.0;
    // Generous hit area covering the full Stop pill with comfortable margin
    (right - 118.0, 12.0, right + 16.0, h - 12.0)
}

fn point_in_stop_button(st: &NotchWindowState, client_x: i32, client_y: i32) -> bool {
    if st.anim_progress < 0.75 {
        return false;
    }
    let lx = client_x as f32 / st.scale.max(0.5);
    let ly = client_y as f32 / st.scale.max(0.5);
    let (x0, y0, x1, y1) = stop_button_bounds(st.anim_progress);
    lx >= x0 && lx <= x1 && ly >= y0 && ly <= y1
}

fn is_cursor_over_stop(hwnd: HWND) -> bool {
    let guard = state_slot().lock();
    let Some(st) = guard.as_ref() else { return false };
    if !st.expanded {
        return true; // Idle pill is clickable to toggle mic
    }
    let mut pt = POINT::default();
    unsafe {
        if GetCursorPos(&mut pt).is_err() {
            return false;
        }
        if !ScreenToClient(hwnd, &mut pt).as_bool() {
            return false;
        }
    }
    point_in_stop_button(st, pt.x, pt.y)
}

fn handle_notch_click(hwnd: HWND, x: i32, y: i32) {
    let mut guard = state_slot().lock();
    let Some(st) = guard.as_mut() else { return };
    if st.expanded {
        if point_in_stop_button(st, x, y) {
            let was_running = st.shared.harness.status().running;
            st.shared.hub.request_cancel();
            // If no CUA task was running (only mic was open), Stop also turns off the mic so the button always responds!
            if !was_running && st.shared.voice.is_listening() {
                st.shared.voice.stop_listening();
            }
            st.stop_flash_until = Some(Instant::now() + std::time::Duration::from_millis(260));
            st.last_tick = Instant::now();
            ensure_timer(hwnd, st, true);
            drop(guard);
            render_and_present(hwnd);
        }
    } else {
        drop(guard);
        toggle_mic(hwnd);
    }
}

fn tick_notch_animation(hwnd: HWND) {
    {
        let mut guard = state_slot().lock();
        let Some(st) = guard.as_mut() else { return };
        let dt = st.last_tick.elapsed().as_secs_f32().min(0.05);
        st.last_tick = Instant::now();
        let voice = st.shared.voice.ui_state();
        let running = st.shared.harness.status().running;
        if running && unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } < 0 {
            st.shared.hub.request_cancel();
        }
        st.expanded = st.shared.voice.is_listening() || running;
        let target = if st.expanded { 1.0 } else { 0.0 };
        // Analytic critically damped spring. A reversal preserves velocity.
        let diff = st.anim_progress - target;
        let rate = 24.0;
        let decay = (-rate * dt).exp();
        let v = st.velocity + rate * diff;
        st.anim_progress = target + (diff + v * dt) * decay;
        st.velocity = (st.velocity - rate * v * dt) * decay;
        for (bar, level) in st.wave.iter_mut().zip(voice.waveform) {
            *bar += (level - *bar) * (1.0 - (-22.0 * dt).exp());
        }
        if (target - st.anim_progress).abs() < 0.001 && st.velocity.abs() < 0.04 {
            st.anim_progress = target;
            st.velocity = 0.0;
            if !st.expanded { ensure_timer(hwnd, st, false); }
        }
    }
    render_and_present(hwnd);
}

fn render_and_present(hwnd: HWND) {
    let guard = state_slot().lock();
    let Some(st) = guard.as_ref() else { return };
    let voice = st.shared.voice.ui_state();
    let live = st.shared.harness.status();
    let caption = if st.stop_flash_until.is_some_and(|until| Instant::now() < until) {
        "Stopped"
    } else if !voice.partial_transcript.is_empty() {
        &voice.partial_transcript
    } else if live.running {
        &live.goal
    } else {
        &voice.last_heard
    };
    let flashing = st.stop_flash_until.is_some_and(|until| Instant::now() < until);
    if let Some(frame) = paint_notch(st.anim_progress, st.scale, &st.wave, caption, flashing,
        st.font_reg.as_ref(), st.font_bold.as_ref()) {
        let x = (unsafe { GetSystemMetrics(SM_CXSCREEN) } - frame.width() as i32) / 2;
        present_layered(hwnd, x, 0, &frame);
    }
}

fn paint_notch(t: f32, scale: f32, wave: &[f32; 16], caption: &str, stop_flashing: bool, regular: Option<&Font>, bold: Option<&Font>) -> Option<Pixmap> {
    let w = (IDLE_W as f32 + (EXP_W - IDLE_W) as f32 * t) * scale;
    let h = (IDLE_H as f32 + (EXP_H - IDLE_H) as f32 * t) * scale;
    let mut frame = Pixmap::new(w.round() as u32, h.round() as u32)?;
    let body = notch_path(w, h, (18. + t * 18.) * scale)?;
    let mut paint = Paint::default();
    paint.set_color(Color::BLACK);
    frame.fill_path(&body, &paint, FillRule::Winding, Transform::identity(), None);
    paint.set_color(Color::from_rgba8(75, 75, 80, 210));
    frame.stroke_path(&body, &paint, &Stroke { width: 1.7 * scale, ..Stroke::default() }, Transform::identity(), None);
    let transform = Transform::from_scale(scale, scale);
    let bands: [[f32;3];4] = [[240.,161.,106.],[255.,129.,169.],[198.,145.,255.],[142.,221.,224.]];
    for i in 0..32 {
        let u = i as f32 / 31.;
        let j = (u * 15.) as usize;
        let a = wave[j] + (wave[(j + 1).min(15)] - wave[j]) * (u * 15.).fract();
        let ease = (u * std::f32::consts::PI).sin();
        let height = 3. + t * (3. + a * 49.) * ease;
        let x = (w / scale * 0.5 - 31.) * (1. - t) + 30. * t + i as f32 * (2. + t * 2.);
        let y = (h / scale - height) * 0.5;
        let band = u * 3.;
        let k = (band.floor() as usize).min(2);
        let mix = |c: usize| {
            let v = bands[k][c] + (bands[k + 1][c] - bands[k][c]) * (band - k as f32);
            (92. + (v - 92.) * t) as u8
        };
        paint.set_color(Color::from_rgba8(mix(0), mix(1), mix(2), 255));
        let bar = rounded_rect(x, y, 1. + 1.7 * t, height, 1.5)?;
        frame.fill_path(&bar, &paint, FillRule::Winding, transform, None);
    }
    if t > 0.90 {
        let alpha = ((t - 0.9) * 2550.).min(255.) as u8;
        let right = w / scale - 24.;
        let center = h / scale * 0.5;
        let pill = rounded_rect(right - 102., center - 23., 102., 46., 23.)?;
        if stop_flashing {
            paint.set_color(Color::from_rgba8(239, 68, 68, alpha));
        } else {
            paint.set_color(Color::from_rgba8(248, 248, 249, alpha));
        }
        frame.fill_path(&pill, &paint, FillRule::Winding, transform, None);
        let ink = if stop_flashing { Color::WHITE } else { Color::BLACK };
        let ink_rgb = if stop_flashing { (255, 255, 255) } else { (5, 5, 5) };
        paint.set_color(ink);
        frame.fill_path(&rounded_rect(right - 82., center - 6., 12., 12., 3.)?, &paint, FillRule::Winding, transform, None);
        if let Some(f) = bold {
            draw_text(&mut frame, f, "Stop", 17. * scale, ((right - 60.) * scale) as i32, ((center + 6.) * scale) as i32, ink_rgb);
        }
        if let Some(f) = regular {
            let mut width = 0.;
            let size = 22. * scale;
            let mut start = 0;
            for (idx, ch) in caption.char_indices().rev() {
                width += f.metrics(ch, size).advance_width;
                if width > (right - 310.) * scale {
                    start = idx + ch.len_utf8();
                    if let Some(boundary) = caption[start..].find(char::is_whitespace) {
                        if boundary < 18 { start += boundary; }
                    }
                    break;
                }
            }
            let text = if start == 0 { caption.into() } else { format!("…{}", &caption[start..]) };
            draw_text(&mut frame, f, &text, size, (182. * scale) as i32, ((center + 8.) * scale) as i32, (alpha,alpha,alpha));
        }
    }
    Some(frame)
}

fn notch_path(w: f32, h: f32, bottom_r: f32) -> Option<tiny_skia::Path> {
    let r = bottom_r.min(w * 0.45).min(h * 0.85);
    let mut pb = PathBuilder::new();
    pb.move_to(0.0, 0.0);
    pb.line_to(w, 0.0);
    pb.line_to(w, h - r);
    pb.quad_to(w, h, w - r, h);
    pb.line_to(r, h);
    pb.quad_to(0.0, h, 0.0, h - r);
    pb.close();
    pb.finish()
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

pub(crate) fn draw_text(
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

fn present_layered(hwnd: HWND, screen_x: i32, screen_y: i32, pixmap: &Pixmap) {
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
        let src = pixmap.data();
        let dst = std::slice::from_raw_parts_mut(bits_ptr as *mut u8, (w * h * 4) as usize);
        for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = s[3];
        }
        let old = SelectObject(mem_dc, hbmp);
        let dst_pt = POINT { x: screen_x, y: screen_y };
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

fn parse_hotkey(spec: &str) -> Result<(HOT_KEY_MODIFIERS, u32)> {
    let mut mods = HOT_KEY_MODIFIERS(0);
    let mut key = None;
    for part in spec.split('+').map(|s| s.trim().to_ascii_uppercase()) {
        let modifier = match part.as_str() {
            "ALT" => MOD_ALT,
            "CTRL" | "CONTROL" => MOD_CONTROL,
            "SHIFT" => MOD_SHIFT,
            s => {
                anyhow::ensure!(key.is_none(), "Use only one key with the modifiers");
                key = Some(match s {
                    "SPACE" => VK_SPACE.0 as u32,
                    s if s.len() == 1 && s.as_bytes()[0].is_ascii_alphanumeric() => s.as_bytes()[0] as u32,
                    s if s.starts_with('F') => {
                        let f = s[1..].parse::<u32>().unwrap_or_default();
                        anyhow::ensure!((1..=24).contains(&f) && f != 12, "Choose F1–F11 or F13–F24");
                        0x70 + f - 1
                    }
                    _ => return Err(anyhow!("Use Ctrl, Shift or Alt with Space, a letter, number or function key")),
                });
                continue;
            }
        };
        anyhow::ensure!(mods.0 & modifier.0 == 0, "Remove the duplicate modifier");
        mods |= modifier;
    }
    anyhow::ensure!(mods.0 != 0, "Include Ctrl, Alt or Shift");
    Ok((mods, key.ok_or_else(|| anyhow!("Add a key such as Space"))?))
}

pub fn registered() -> bool { ACTIVE_KEY.load(Ordering::Acquire) != 0 }

pub fn rebind(previous: &str, requested: &str) -> Result<()> {
    let (mods, key) = parse_hotkey(requested)?;
    if registered() && parse_hotkey(previous).ok() == Some((mods, key)) { return Ok(()); }
    let raw = NOTCH_HWND.load(Ordering::Acquire);
    anyhow::ensure!(raw != 0, "The notch is still starting");
    let result = unsafe { windows::Win32::UI::WindowsAndMessaging::SendMessageW(
        HWND(raw as *mut _), REBIND, WPARAM(mods.0 as usize), LPARAM(key as isize)) };
    anyhow::ensure!(result.0 == 1, "Shortcut unavailable. Try a different combination.");
    Ok(())
}

#[test]
fn validate_shortcuts_without_silent_fallbacks() {
    assert_eq!(parse_hotkey(" Ctrl + alt + k ").unwrap(), (MOD_ALT | MOD_CONTROL, 75));
    assert_eq!(parse_hotkey("Shift+F9").unwrap().1, 0x78);
    for invalid in ["", "Alt", "A", "Alt+Shift+X+Y", "Ctrl+Ctrl+K", "Ctrl+F12", "Alt+Unknown"] {
        assert!(parse_hotkey(invalid).is_err());
    }
}

pub fn preview(path: &str) -> Result<()> {
    let regular = load_font(r"C:\Windows\Fonts\segoeui.ttf");
    let bold = load_font(r"C:\Windows\Fonts\segoeuib.ttf");
    let levels = [0.1,0.2,0.45,0.32,0.9,0.62,0.25,0.15,0.72,0.9,0.52,0.2,0.16,0.36,0.21,0.1];
    paint_notch(1., 1.5, &levels, "Open YouTube and play his oldest video", false, regular.as_ref(), bold.as_ref())
        .ok_or_else(|| anyhow!("Could not paint notch"))?.save_png(path)?;
    Ok(())
}
