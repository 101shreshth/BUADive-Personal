use anyhow::{anyhow, Result};
use buadive_agent::AgentHarness;
use buadive_core::{AppConfig, SteerEvent, SteeringHub};
use buadive_voice::{IncrementalWordSteerer, SteerDecision, VoiceEngine};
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
    MOD_SHIFT, VK_BACK, VK_ESCAPE, VK_RETURN, VK_SPACE,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetSystemMetrics, KillTimer, LoadIconW, PostQuitMessage, RegisterClassW, SetForegroundWindow,
    SetTimer, SetWindowPos, ShowWindow, TranslateMessage, UpdateLayeredWindow, CS_HREDRAW,
    CS_VREDRAW, HWND_TOPMOST, IDI_APPLICATION, MSG, SM_CXSCREEN, SWP_NOACTIVATE, SWP_NOSIZE,
    SW_SHOWNOACTIVATE, ULW_ALPHA, WM_APP, WM_CHAR, WM_DESTROY, WM_HOTKEY, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const HOTKEY_TOGGLE_ID: i32 = 0xBD01;
const TIMER_ANIM_ID: usize = 1;
const TRAY_ICON_ID: u32 = 0xBD02;
const WM_TRAY_ICON: u32 = WM_APP + 17;

const IDLE_W: i32 = 204;
const IDLE_H: i32 = 30;
const EXP_W: i32 = 580;
const EXP_H: i32 = 136;

// Button hitboxes inside expanded notch (relative to notch window top-left)
const BTN_MIC_RECT: (i32, i32, i32, i32) = (356, 10, 412, 34);
const BTN_STOP_RECT: (i32, i32, i32, i32) = (418, 10, 474, 34);
const BTN_APP_RECT: (i32, i32, i32, i32) = (480, 10, 536, 34);
const BTN_CLOSE_RECT: (i32, i32, i32, i32) = (542, 10, 568, 34);

pub struct NotchShared {
    pub harness: AgentHarness,
    pub voice: VoiceEngine,
    pub hub: SteeringHub,
    pub config: Arc<RwLock<AppConfig>>,
    pub runtime: tokio::runtime::Handle,
    pub open_companion: Arc<AtomicBool>,
    pub expanded: Arc<AtomicBool>,
}

struct NotchWindowState {
    shared: Arc<NotchShared>,
    font_bold: Option<Font>,
    font_reg: Option<Font>,
    expanded: bool,
    anim_progress: f32, // 0.0 = idle pill, 1.0 = expanded Dynamic Island
    last_tick: Instant,
    input_text: String,
    text_steerer: IncrementalWordSteerer,
    task_spawned_for_input: bool,
    timer_running: bool,
}

static NOTCH_STATE: std::sync::OnceLock<Arc<parking_lot::Mutex<Option<NotchWindowState>>>> =
    std::sync::OnceLock::new();

fn state_slot() -> &'static Arc<parking_lot::Mutex<Option<NotchWindowState>>> {
    NOTCH_STATE.get_or_init(|| Arc::new(parking_lot::Mutex::new(None)))
}

/// Spawns the native Win32 MacBook Pro–style Dynamic Notch overlay on a dedicated UI thread.
/// Uses zero idle CPU/GPU when collapsed and idle.
pub fn spawn_dynamic_notch(shared: Arc<NotchShared>) -> Result<()> {
    let stride = shared.config.read().voice.steer_word_stride;
    *state_slot().lock() = Some(NotchWindowState {
        shared: Arc::clone(&shared),
        font_bold: load_font(r"C:\Windows\Fonts\segoeuib.ttf"),
        font_reg: load_font(r"C:\Windows\Fonts\segoeui.ttf"),
        expanded: false,
        anim_progress: 0.0,
        last_tick: Instant::now(),
        input_text: String::new(),
        text_steerer: IncrementalWordSteerer::new(stride),
        task_spawned_for_input: false,
        timer_running: false,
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
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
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
        let (mods, vk) = parse_hotkey(&hotkey_str);
        if RegisterHotKey(hwnd, HOTKEY_TOGGLE_ID, mods | MOD_NOREPEAT, vk).is_err() {
            tracing::warn!(
                "Could not register global hotkey '{}' — fallback clicking notch pill works anytime",
                hotkey_str
            );
        } else {
            tracing::info!("Registered Dynamic Notch global hotkey: {}", hotkey_str);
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
        let _ = UnregisterHotKey(hwnd, HOTKEY_TOGGLE_ID);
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
            hIcon: LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
            ..Default::default()
        };
        let tip = "BUADive-Computer (Alt+Shift+Space · Left: Notch · Right: App)";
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
        WM_HOTKEY => {
            if wparam.0 as i32 == HOTKEY_TOGGLE_ID {
                toggle_notch_expanded(hwnd, true);
            }
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            if ev == WM_LBUTTONUP {
                toggle_notch_expanded(hwnd, false);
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
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            handle_notch_keydown(hwnd, vk);
            LRESULT(0)
        }
        WM_CHAR => {
            let ch = char::from_u32(wparam.0 as u32);
            if let Some(c) = ch {
                handle_notch_char(hwnd, c);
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
            let _ = SetTimer(hwnd, TIMER_ANIM_ID, 33, None);
        }
        st.timer_running = true;
    } else if !run && st.timer_running {
        unsafe {
            let _ = KillTimer(hwnd, TIMER_ANIM_ID);
        }
        st.timer_running = false;
    }
}

fn toggle_notch_expanded(hwnd: HWND, from_hotkey: bool) {
    let mut guard = state_slot().lock();
    let Some(st) = guard.as_mut() else { return };
    st.last_tick = Instant::now();

    if from_hotkey {
        // Shortcut press #1 -> expand notch & turn Mic ALWAYS ON (continuous listening).
        // Shortcut press #2 -> turn Mic OFF & collapse notch, while CUA actions keep running!
        if !st.shared.voice.is_listening() {
            st.expanded = true;
            st.shared.expanded.store(true, Ordering::SeqCst);
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
            if st.shared.voice.ui_state().ready {
                st.shared.voice.start_listening();
            }
        } else {
            st.shared.voice.stop_listening();
            // Keep the notch visible with the Stop button if CUA actions are still running;
            // collapse cleanly when idle.
            if !st.shared.harness.status().running {
                st.expanded = false;
                st.shared.expanded.store(false, Ordering::SeqCst);
            }
        }
    } else {
        st.expanded = !st.expanded;
        st.shared.expanded.store(st.expanded, Ordering::SeqCst);
        if st.expanded {
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }

    ensure_timer(hwnd, st, true);
    drop(guard);
    render_and_present(hwnd);
}

fn handle_notch_click(hwnd: HWND, x: i32, y: i32) {
    let mut guard = state_slot().lock();
    let Some(st) = guard.as_mut() else { return };

    if !st.expanded {
        st.expanded = true;
        st.shared.expanded.store(true, Ordering::SeqCst);
        st.last_tick = Instant::now();
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
        ensure_timer(hwnd, st, true);
        drop(guard);
        render_and_present(hwnd);
        return;
    }

    if in_rect(x, y, BTN_MIC_RECT) {
        st.shared.voice.toggle_listening();
        ensure_timer(hwnd, st, true);
    } else if in_rect(x, y, BTN_STOP_RECT) {
        // Stop button explicitly cancels CUA actions!
        st.shared.hub.request_cancel();
        st.task_spawned_for_input = false;
        st.text_steerer.reset();
    } else if in_rect(x, y, BTN_APP_RECT) {
        st.shared.open_companion.store(true, Ordering::SeqCst);
    } else if in_rect(x, y, BTN_CLOSE_RECT) {
        // Collapsing the notch keeps running CUA actions alive; only Stop cancels CUA.
        st.expanded = false;
        st.shared.expanded.store(false, Ordering::SeqCst);
        st.last_tick = Instant::now();
        ensure_timer(hwnd, st, true);
    }
    drop(guard);
    render_and_present(hwnd);
}

fn handle_notch_keydown(hwnd: HWND, vk: u16) {
    let mut guard = state_slot().lock();
    let Some(st) = guard.as_mut() else { return };
    if !st.expanded {
        return;
    }

    if vk == VK_ESCAPE.0 {
        if st.shared.harness.status().running {
            st.shared.hub.request_cancel();
        } else {
            st.expanded = false;
            st.shared.expanded.store(false, Ordering::SeqCst);
            st.last_tick = Instant::now();
            ensure_timer(hwnd, st, true);
        }
    } else if vk == VK_BACK.0 {
        st.input_text.pop();
    } else if vk == VK_RETURN.0 {
        let text = st.input_text.trim().to_string();
        if !text.is_empty() {
            if let SteerDecision::Finalize {
                full, word_count, ..
            } = st.text_steerer.on_final(&text)
            {
                if st.task_spawned_for_input && st.shared.harness.status().running {
                    st.shared.hub.send(SteerEvent::text_final(full, word_count));
                } else {
                    spawn_agent_goal(&st.shared, full);
                }
            }
            st.input_text.clear();
            st.task_spawned_for_input = false;
            ensure_timer(hwnd, st, true);
        }
    }
    drop(guard);
    render_and_present(hwnd);
}

fn handle_notch_char(hwnd: HWND, ch: char) {
    if ch.is_control() {
        return;
    }
    let mut guard = state_slot().lock();
    let Some(st) = guard.as_mut() else { return };
    if !st.expanded {
        return;
    }
    if st.input_text.chars().count() < 220 {
        st.input_text.push(ch);
    }

    // Live 3-word incremental steering while typing in the Dynamic Notch!
    if let SteerDecision::EmitPartial {
        full,
        delta,
        word_count,
        is_initial,
    } = st.text_steerer.on_partial(&st.input_text, true)
    {
        if is_initial && !st.shared.harness.status().running {
            st.task_spawned_for_input = true;
            spawn_agent_goal(&st.shared, full);
        } else {
            st.shared
                .hub
                .send(SteerEvent::text_partial(full, delta, word_count));
        }
        ensure_timer(hwnd, st, true);
    }

    drop(guard);
    render_and_present(hwnd);
}

fn spawn_agent_goal(shared: &Arc<NotchShared>, goal: String) {
    let harness = shared.harness.clone();
    let cfg = shared.config.read().clone();
    shared.runtime.spawn(async move {
        let _ = harness.run_task(goal, cfg, None).await;
    });
}

fn tick_notch_animation(hwnd: HWND) {
    let mut should_render = false;
    {
        let mut guard = state_slot().lock();
        let Some(st) = guard.as_mut() else { return };

        let dt = st.last_tick.elapsed().as_secs_f32().clamp(0.001, 0.1);
        st.last_tick = Instant::now();

        let target = if st.expanded { 1.0 } else { 0.0 };
        let diff = target - st.anim_progress;
        let animating = diff.abs() > 0.008;
        if animating {
            st.anim_progress += diff * (dt * 14.0).min(1.0);
            if (target - st.anim_progress).abs() <= 0.008 {
                st.anim_progress = target;
            }
            should_render = true;
        }

        let live = st.shared.harness.status();
        let voice = st.shared.voice.ui_state();
        if live.running || voice.listening {
            should_render = true;
        }

        // Stop WM_TIMER completely when settled & idle -> ZERO idle CPU/GPU spin!
        if !animating && !live.running && !voice.listening {
            ensure_timer(hwnd, st, false);
            should_render = true; // one final settled paint
        }
    }

    if should_render {
        render_and_present(hwnd);
    }
}

fn render_and_present(hwnd: HWND) {
    let guard = state_slot().lock();
    let Some(st) = guard.as_ref() else { return };

    let t = ease_out_cubic(st.anim_progress);
    let w = (IDLE_W as f32 + (EXP_W - IDLE_W) as f32 * t).round() as i32;
    let h = (IDLE_H as f32 + (EXP_H - IDLE_H) as f32 * t).round() as i32;
    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
    let x = (screen_w - w) / 2;

    let live = st.shared.harness.status();
    let voice = st.shared.voice.ui_state();
    let model_pill = st.shared.config.read().model_pill_label();

    let Some(mut pixmap) = Pixmap::new(w as u32, h as u32) else {
        return;
    };

    // MacBook Pro notch silhouette: flush flat top edge, sleek deep-rounded bottom corners
    let radius = 14.0 + 10.0 * t;
    if let Some(body) = notch_path(w as f32, h as f32, radius) {
        let mut bg = Paint::default();
        bg.set_color(Color::from_rgba8(5, 6, 9, 250));
        bg.anti_alias = true;
        pixmap.fill_path(&body, &bg, FillRule::Winding, Transform::identity(), None);

        let mut rim = Paint::default();
        let rim_color = if voice.listening {
            Color::from_rgba8(56, 189, 248, 225)
        } else if live.running {
            Color::from_rgba8(94, 163, 250, 210)
        } else {
            Color::from_rgba8(35, 42, 58, 195)
        };
        rim.set_color(rim_color);
        rim.anti_alias = true;
        pixmap.stroke_path(
            &body,
            &rim,
            &Stroke {
                width: 1.2,
                ..Stroke::default()
            },
            Transform::identity(),
            None,
        );
    }

    // Status LED dot
    let dot_color = if voice.listening {
        Color::from_rgba8(34, 211, 238, 255)
    } else if live.running {
        Color::from_rgba8(96, 165, 250, 255)
    } else {
        Color::from_rgba8(52, 211, 153, 255)
    };

    if t < 0.35 {
        // Compact Idle MacBook Notch Pill
        if let Some(dot) = PathBuilder::from_circle(18.0, h as f32 * 0.5, 4.0) {
            let mut p = Paint::default();
            p.set_color(dot_color);
            p.anti_alias = true;
            pixmap.fill_path(&dot, &p, FillRule::Winding, Transform::identity(), None);
        }
        if let Some(ref f) = st.font_bold {
            let label = if live.running {
                truncate_chars(&live.status_text, 22)
            } else {
                truncate_chars(&model_pill, 22)
            };
            draw_text(&mut pixmap, f, &label, 12.0, 28, 19, (226, 236, 250));
        }
    } else {
        // Expanded Dynamic Island
        if let Some(dot) = PathBuilder::from_circle(20.0, 22.0, 4.5) {
            let mut p = Paint::default();
            p.set_color(dot_color);
            p.anti_alias = true;
            pixmap.fill_path(&dot, &p, FillRule::Winding, Transform::identity(), None);
        }

        if let Some(ref fb) = st.font_bold {
            draw_text(&mut pixmap, fb, "BUADive", 13.5, 32, 26, (245, 249, 255));
        }
        if let Some(ref fr) = st.font_reg {
            let pill_label = truncate_chars(&model_pill, 28);
            draw_pill(&mut pixmap, 106.0, 10.0, 234.0, 24.0, (22, 30, 46, 235), (56, 189, 248, 140));
            draw_text(&mut pixmap, fr, &pill_label, 11.5, 116, 26, (165, 220, 255));
        }

        // Top-right action buttons: Mic | Stop | App | X
        let mic_bg = if voice.listening {
            (14, 116, 144, 255)
        } else {
            (28, 36, 52, 240)
        };
        draw_button(&mut pixmap, BTN_MIC_RECT, mic_bg, if voice.listening { "Live" } else { "Mic" }, st.font_bold.as_ref());
        draw_button(&mut pixmap, BTN_STOP_RECT, if live.running { (153, 27, 27, 245) } else { (28, 36, 52, 240) }, "Stop", st.font_bold.as_ref());
        draw_button(&mut pixmap, BTN_APP_RECT, (30, 58, 138, 245), "App", st.font_bold.as_ref());
        draw_button(&mut pixmap, BTN_CLOSE_RECT, (32, 38, 50, 240), "x", st.font_bold.as_ref());

        // Middle row: Live audio waveform OR live agent status
        if voice.listening {
            let base_x = 18.0;
            for (i, &amp) in voice.waveform.iter().enumerate() {
                let bh = (amp * 28.0).clamp(4.0, 28.0);
                let bx = base_x + i as f32 * 9.0;
                let by = 58.0 - bh * 0.5;
                if let Some(bar) = rounded_rect(bx, by, 5.0, bh, 2.5) {
                    let mut p = Paint::default();
                    p.set_color(Color::from_rgba8(56, 224, 255, 240));
                    p.anti_alias = true;
                    pixmap.fill_path(&bar, &p, FillRule::Winding, Transform::identity(), None);
                }
            }
            if let Some(ref fr) = st.font_reg {
                let live_tr = if voice.partial_transcript.is_empty() {
                    "Listening (steers every 3 words)...".to_string()
                } else {
                    truncate_chars(&voice.partial_transcript, 46)
                };
                draw_text(&mut pixmap, fr, &live_tr, 13.0, 174, 62, (195, 242, 255));
            }
        } else if let Some(ref fr) = st.font_reg {
            let status_line = if !live.status_text.is_empty() {
                truncate_chars(&live.status_text, 68)
            } else {
                format!("Ready · Hotkey: {} · Steers live every 3 words", st.shared.config.read().hotkeys.toggle_notch)
            };
            draw_text(&mut pixmap, fr, &status_line, 12.5, 18, 62, (168, 184, 208));
        }

        // Bottom live interactive command input box
        draw_pill(&mut pixmap, 16.0, 82.0, (w - 32) as f32, 38.0, (17, 22, 34, 250), (75, 105, 155, 185));
        if let Some(ref fr) = st.font_reg {
            let shown = if st.input_text.is_empty() {
                "Type a task (steers every 3 words) or press Enter..."
            } else {
                &st.input_text
            };
            let rgb = if st.input_text.is_empty() {
                (118, 134, 158)
            } else {
                (244, 248, 255)
            };
            let display = if st.input_text.is_empty() {
                shown.to_string()
            } else {
                format!("{}|", truncate_tail(&st.input_text, 60))
            };
            draw_text(&mut pixmap, fr, &display, 14.0, 28, 106, rgb);
        }
    }

    present_layered(hwnd, x, 0, &pixmap);
}

fn draw_button(
    pixmap: &mut Pixmap,
    r: (i32, i32, i32, i32),
    rgba: (u8, u8, u8, u8),
    label: &str,
    font: Option<&Font>,
) {
    draw_pill(
        pixmap,
        r.0 as f32,
        r.1 as f32,
        (r.2 - r.0) as f32,
        (r.3 - r.1) as f32,
        rgba,
        (140, 175, 220, 120),
    );
    if let Some(f) = font {
        let tw: f32 = label.chars().map(|c| f.metrics(c, 11.5).advance_width).sum();
        let tx = r.0 as f32 + ((r.2 - r.0) as f32 - tw) * 0.5;
        draw_text(pixmap, f, label, 11.5, tx.round() as i32, r.1 + 16, (238, 246, 255));
    }
}

fn draw_pill(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    fill_rgba: (u8, u8, u8, u8),
    rim_rgba: (u8, u8, u8, u8),
) {
    if let Some(p) = rounded_rect(x, y, w, h, h * 0.45) {
        let mut fill = Paint::default();
        fill.set_color(Color::from_rgba8(fill_rgba.0, fill_rgba.1, fill_rgba.2, fill_rgba.3));
        fill.anti_alias = true;
        pixmap.fill_path(&p, &fill, FillRule::Winding, Transform::identity(), None);

        let mut rim = Paint::default();
        rim.set_color(Color::from_rgba8(rim_rgba.0, rim_rgba.1, rim_rgba.2, rim_rgba.3));
        rim.anti_alias = true;
        pixmap.stroke_path(
            &p,
            &rim,
            &Stroke {
                width: 1.0,
                ..Stroke::default()
            },
            Transform::identity(),
            None,
        );
    }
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

fn draw_text(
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

fn in_rect(x: i32, y: i32, r: (i32, i32, i32, i32)) -> bool {
    x >= r.0 && x <= r.2 && y >= r.1 && y <= r.3
}

fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max.saturating_sub(1)).collect::<String>())
    }
}

fn truncate_tail(s: &str, max: usize) -> String {
    let count = s.chars().count();
    if count <= max {
        s.to_string()
    } else {
        format!("…{}", s.chars().skip(count - max + 1).collect::<String>())
    }
}

fn parse_hotkey(spec: &str) -> (HOT_KEY_MODIFIERS, u32) {
    let mut mods = HOT_KEY_MODIFIERS(0);
    let mut vk = VK_SPACE.0 as u32;
    for part in spec.split('+').map(|s| s.trim().to_ascii_lowercase()) {
        match part.as_str() {
            "alt" => mods |= MOD_ALT,
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "shift" => mods |= MOD_SHIFT,
            "space" => vk = VK_SPACE.0 as u32,
            s if s.len() == 1 => {
                let b = s.as_bytes()[0].to_ascii_uppercase();
                vk = b as u32;
            }
            _ => {}
        }
    }
    if mods.0 == 0 {
        mods = MOD_ALT | MOD_SHIFT;
    }
    (mods, vk)
}
