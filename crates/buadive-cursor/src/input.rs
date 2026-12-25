use anyhow::{anyhow, Result};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK,
    MOUSEEVENTF_WHEEL, MOUSEINPUT, VIRTUAL_KEY, VK_ADD, VK_BACK, VK_CONTROL, VK_DECIMAL,
    VK_DELETE, VK_DIVIDE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_F10, VK_F11, VK_F12, VK_F2,
    VK_F3, VK_F4, VK_F5, VK_F6, VK_F7, VK_F8, VK_F9, VK_HOME, VK_INSERT, VK_LEFT, VK_LWIN,
    VK_MENU, VK_MULTIPLY, VK_NEXT, VK_NUMPAD0, VK_NUMPAD1, VK_NUMPAD2, VK_NUMPAD3, VK_NUMPAD4,
    VK_NUMPAD5, VK_NUMPAD6, VK_NUMPAD7, VK_NUMPAD8, VK_NUMPAD9, VK_OEM_1, VK_OEM_2, VK_OEM_3,
    VK_OEM_4, VK_OEM_5, VK_OEM_6, VK_OEM_7, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD,
    VK_OEM_PLUS, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_SUBTRACT, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, GetAncestor, GetCursorPos, GetForegroundWindow,
    GetSystemMetrics, GetWindowRect, GetWindowThreadProcessId, IsIconic, PostMessageW,
    SetCursorPos, SetForegroundWindow, SetWindowPos, ShowWindow, WindowFromPoint, ASFW_ANY,
    GA_ROOT, HWND_NOTOPMOST, HWND_TOPMOST, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_MAXIMIZE,
    SW_MINIMIZE, SW_RESTORE, SW_SHOW, WM_CLOSE,
};

static SYNTHETIC_POINTER_ACTIVE: AtomicBool = AtomicBool::new(false);
static BATCH_CURSOR_STATE: Mutex<Option<(usize, Option<POINT>)>> = Mutex::new(None);

/// Returns `true` during synthetic save-restore pointer batches so the cursor overlay's
/// human-override detector never misinterprets our own synthetic click as user mouse motion.
pub fn is_synthetic_pointer_active() -> bool {
    SYNTHETIC_POINTER_ACTIVE.load(Ordering::Acquire)
}

/// Scoped cursor preservation across a multi-step batch (e.g. Blender `[click(viewport), hotkey("x"), hotkey("enter")]`).
/// Saves the user's physical OS cursor ONCE when entered, allows clicks inside the batch to keep
/// hover focus for subsequent hover-scoped hotkeys, and restores the user's exact physical cursor on drop!
pub struct BatchCursorScope {
    active: bool,
}

impl BatchCursorScope {
    pub fn enter() -> Self {
        let mut guard = BATCH_CURSOR_STATE.lock();
        match guard.as_mut() {
            Some((depth, _)) => {
                *depth += 1;
            }
            None => {
                let mut saved = POINT::default();
                let pt = unsafe { GetCursorPos(&mut saved).ok().map(|()| saved) };
                SYNTHETIC_POINTER_ACTIVE.store(true, Ordering::Release);
                *guard = Some((1, pt));
            }
        }
        Self { active: true }
    }
}

impl Drop for BatchCursorScope {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let restore_pt = {
            let mut guard = BATCH_CURSOR_STATE.lock();
            if let Some((depth, pt)) = guard.as_mut() {
                if *depth > 1 {
                    *depth -= 1;
                    None
                } else {
                    let pt = *pt;
                    *guard = None;
                    SYNTHETIC_POINTER_ACTIVE.store(false, Ordering::Release);
                    pt
                }
            } else {
                None
            }
        };
        if let Some(saved) = restore_pt {
            unsafe {
                let _ = SetCursorPos(saved.x, saved.y);
            }
        }
    }
}

struct SyntheticPointerGuard;

impl SyntheticPointerGuard {
    fn enter() -> Self {
        SYNTHETIC_POINTER_ACTIVE.store(true, Ordering::Release);
        Self
    }
}

impl Drop for SyntheticPointerGuard {
    fn drop(&mut self) {
        if BATCH_CURSOR_STATE.lock().is_none() {
            SYNTHETIC_POINTER_ACTIVE.store(false, Ordering::Release);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowAction {
    Focus,
    Minimize,
    Maximize,
    Restore,
    Close,
}

fn send_inputs(inputs: &[INPUT]) -> Result<()> {
    if inputs.is_empty() {
        return Ok(());
    }
    let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent == 0 {
        return Err(anyhow!("SendInput returned 0 (input may be blocked by UIPI/elevated window)"));
    }
    Ok(())
}

/// Resolve a point against the observed application (including same-process Chromium/Win32 popups).
struct PointerTarget(HWND);

fn packed(x: i32, y: i32) -> Result<LPARAM> {
    let (x, y) = (i16::try_from(x)?, i16::try_from(y)?);
    Ok(LPARAM((x as u16 as isize) | ((y as u16 as isize) << 16)))
}

fn same_process_hwnd(a: HWND, b: HWND) -> bool {
    if a.0.is_null() || b.0.is_null() {
        return false;
    }
    let mut pid_a = 0u32;
    let mut pid_b = 0u32;
    unsafe {
        GetWindowThreadProcessId(a, Some(&mut pid_a));
        GetWindowThreadProcessId(b, Some(&mut pid_b));
    }
    pid_a != 0 && pid_a == pid_b
}

impl PointerTarget {
    fn at(expected: isize, x: i32, y: i32) -> Result<Self> {
        unsafe {
            let hwnd = WindowFromPoint(POINT { x, y });
            if hwnd.0.is_null() {
                return Err(anyhow!("Point ({x},{y}) is outside any visible window."));
            }
            if expected != 0 {
                let root = GetAncestor(hwnd, GA_ROOT);
                let expected_hwnd = HWND(expected as *mut core::ffi::c_void);
                if root.0 as isize != expected && !same_process_hwnd(root, expected_hwnd) {
                    return Err(anyhow!(
                        "Point is outside the observed window or obscured. Refresh the UI."
                    ));
                }
            }
            Ok(Self(hwnd))
        }
    }

    #[allow(dead_code)]
    fn client(&self, x: i32, y: i32) -> Result<LPARAM> {
        let mut point = POINT { x, y };
        unsafe {
            ScreenToClient(self.0, &mut point).ok()?;
        }
        packed(point.x, point.y)
    }

    #[allow(dead_code)]
    fn post(&self, msg: u32, keys: usize, point: LPARAM) -> Result<()> {
        unsafe {
            PostMessageW(self.0, msg, WPARAM(keys), point)?;
        }
        Ok(())
    }
}

/// Maps physical screen coordinates `(x, y)` (including negative multi-monitor coordinates!)
/// into Win32 `SendInput` virtual-desktop normalized `[0..=65535]` units.
fn normalize_virtual_desktop_xy(
    x: i32,
    y: i32,
    vx: i32,
    vy: i32,
    vw: i32,
    vh: i32,
) -> (i32, i32) {
    let denom_w = (vw.max(2) - 1) as f64;
    let denom_h = (vh.max(2) - 1) as f64;
    let nx = (((x - vx) as f64) * 65535.0 / denom_w)
        .round()
        .clamp(0.0, 65535.0) as i32;
    let ny = (((y - vy) as f64) * 65535.0 / denom_h)
        .round()
        .clamp(0.0, 65535.0) as i32;
    (nx, ny)
}

fn mouse_abs_input(x: i32, y: i32, extra_flags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS) -> INPUT {
    let (vx, vy, vw, vh) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    let (nx, ny) = normalize_virtual_desktop_xy(x, y, vx, vy, vw, vh);
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: nx,
                dy: ny,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK | extra_flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Dispatches a genuine Win32 hardware-level click at `(x, y)` so Chromium/Google Docs canvases,
/// Electron apps, Blender 3D viewports, and custom dropdown menus ALWAYS activate cleanly,
/// while atomically restoring the user's physical OS cursor back to its exact position!
/// When called inside a `BatchCursorScope`, restore is deferred until the batch finishes so
/// hover-scoped hotkeys (like Blender `X` / `Shift+A`) target the clicked panel reliably.
pub fn mouse_click(window: isize, x: i32, y: i32, right: bool, double: bool) -> Result<()> {
    let _target = PointerTarget::at(window, x, y)?;
    if window != 0 {
        let _ = focus_window_by_hwnd(window);
    }
    let in_batch = BATCH_CURSOR_STATE.lock().is_some();
    let _guard = SyntheticPointerGuard::enter();
    let mut saved = POINT::default();
    let have_saved = !in_batch && unsafe { GetCursorPos(&mut saved).is_ok() };

    let (down, up) = if right {
        (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP)
    } else {
        (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)
    };

    let mut events = Vec::with_capacity(if double { 5 } else { 3 });
    events.push(mouse_abs_input(x, y, Default::default()));
    events.push(mouse_abs_input(x, y, down));
    events.push(mouse_abs_input(x, y, up));
    if double {
        events.push(mouse_abs_input(x, y, down));
        events.push(mouse_abs_input(x, y, up));
    }
    send_inputs(&events)?;

    // Brief 6ms yield so Chromium/Electron/Blender hit-testing reads the click coordinate
    std::thread::sleep(Duration::from_millis(6));
    if have_saved {
        unsafe {
            let _ = SetCursorPos(saved.x, saved.y);
        }
    }
    Ok(())
}

/// Moves hover focus to `(x, y)` during a hover-scoped hotkey (e.g. Blender `Shift+A` in 3D Viewport).
pub fn hover_point(window: isize, x: i32, y: i32) -> Result<()> {
    let _target = PointerTarget::at(window, x, y)?;
    if window != 0 {
        let _ = focus_window_by_hwnd(window);
    }
    send_inputs(&[mouse_abs_input(x, y, Default::default())])?;
    std::thread::sleep(Duration::from_millis(5));
    Ok(())
}

pub fn mouse_drag(window: isize, fx: i32, fy: i32, tx: i32, ty: i32) -> Result<()> {
    let _start = PointerTarget::at(window, fx, fy)?;
    let _end = PointerTarget::at(window, tx, ty)?;
    if window != 0 {
        let _ = focus_window_by_hwnd(window);
    }
    let _guard = SyntheticPointerGuard::enter();
    let mut saved = POINT::default();
    let have_saved = unsafe { GetCursorPos(&mut saved).is_ok() };

    send_inputs(&[
        mouse_abs_input(fx, fy, Default::default()),
        mouse_abs_input(fx, fy, MOUSEEVENTF_LEFTDOWN),
    ])?;
    for i in 1..=8 {
        let ix = fx + (tx - fx) * i / 8;
        let iy = fy + (ty - fy) * i / 8;
        send_inputs(&[mouse_abs_input(ix, iy, Default::default())])?;
        std::thread::sleep(Duration::from_millis(6));
    }
    send_inputs(&[mouse_abs_input(tx, ty, MOUSEEVENTF_LEFTUP)])?;
    std::thread::sleep(Duration::from_millis(5));
    if have_saved {
        unsafe {
            let _ = SetCursorPos(saved.x, saved.y);
        }
    }
    Ok(())
}

/// Dispatches genuine Win32 hardware mouse-wheel scroll at `(x, y)` so Chromium (LinkedIn,
/// YouTube, Dia, Chrome), Electron, VS Code, and Blender scroll reliably even when the user's
/// physical cursor is on another monitor, while atomically restoring the physical cursor!
pub fn mouse_scroll(window: isize, (x, y): (i32, i32), direction: &str, ticks: i32) -> Result<()> {
    let _target = PointerTarget::at(window, x, y)?;
    if window != 0 {
        let _ = focus_window_by_hwnd(window);
    }
    let (wheel_flag, sign) = match direction {
        "up" => (MOUSEEVENTF_WHEEL, 1i32),
        "down" => (MOUSEEVENTF_WHEEL, -1i32),
        "left" => (MOUSEEVENTF_HWHEEL, -1i32),
        "right" => (MOUSEEVENTF_HWHEEL, 1i32),
        _ => return Err(anyhow!("Invalid scroll direction")),
    };
    let in_batch = BATCH_CURSOR_STATE.lock().is_some();
    let _guard = SyntheticPointerGuard::enter();
    let mut saved = POINT::default();
    let have_saved = !in_batch && unsafe { GetCursorPos(&mut saved).is_ok() };

    let delta = (sign * ticks.clamp(1, 100) * 120) as u32;
    let wheel_input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: delta,
                dwFlags: wheel_flag,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    send_inputs(&[mouse_abs_input(x, y, Default::default()), wheel_input])?;
    std::thread::sleep(Duration::from_millis(8));
    if have_saved {
        unsafe {
            let _ = SetCursorPos(saved.x, saved.y);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_monitor_coordinates_round_trip() {
        let v = packed(-381, -2171).unwrap().0;
        assert_eq!((v as i16, (v >> 16) as i16), (-381, -2171));
        assert!(packed(65536, 0).is_err());
    }

    #[test]
    fn normalizes_negative_upper_monitor_coordinates() {
        // Virtual desktop: [-381, -2160] size 3840 x 4320 (4K monitor stacked above primary)
        let (nx, ny) = normalize_virtual_desktop_xy(1539, -1080, -381, -2160, 3840, 4320);
        assert!((nx - 32768).abs() <= 20, "nx={nx}");
        assert!((ny - 16384).abs() <= 20, "ny={ny}");
        let (nx0, ny0) = normalize_virtual_desktop_xy(-381, -2160, -381, -2160, 3840, 4320);
        assert_eq!((nx0, ny0), (0, 0));
    }

    #[test]
    fn parses_oem_punctuation_and_blender_numpad_hotkeys() {
        assert_eq!(parse_hotkey_vks("ctrl+shift+[").unwrap(), vec![VK_CONTROL, VK_SHIFT, VK_OEM_4]);
        assert_eq!(parse_hotkey_vks("ctrl+shift+]").unwrap(), vec![VK_CONTROL, VK_SHIFT, VK_OEM_6]);
        assert_eq!(parse_hotkey_vks("ctrl++").unwrap(), vec![VK_CONTROL, VK_OEM_PLUS]);
        assert_eq!(parse_hotkey_vks("ctrl+-").unwrap(), vec![VK_CONTROL, VK_OEM_MINUS]);
        assert_eq!(parse_hotkey_vks("numpad7").unwrap(), vec![VK_NUMPAD7]);
        assert_eq!(parse_hotkey_vks("shift+a").unwrap(), vec![VK_SHIFT, VIRTUAL_KEY(b'A' as u16)]);
    }
}

/// Fast, reliable Unicode text typing via SendInput (handles newlines & arbitrary Unicode).
/// Dispatches 1 character (down+up) per SendInput with a tiny 2ms pace so Windows 11 WinUI 3
/// editors (Notepad RichEditD2DPT), Electron, and Chromium never drop or repeat characters!
pub fn type_unicode_text(text: &str) -> Result<()> {
    let char_count = text.chars().count();
    let pace_ms = if char_count <= 80 { 2 } else { 1 };
    for ch in text.chars() {
        if ch == '\n' {
            send_inputs(&[vk_input(VK_RETURN, false), vk_input(VK_RETURN, true)])?;
            std::thread::sleep(Duration::from_millis(pace_ms));
            continue;
        }
        if ch == '\t' {
            send_inputs(&[vk_input(VK_TAB, false), vk_input(VK_TAB, true)])?;
            std::thread::sleep(Duration::from_millis(pace_ms));
            continue;
        }
        let mut utf16 = [0u16; 2];
        let mut pair = Vec::with_capacity(4);
        for &mut unit in ch.encode_utf16(&mut utf16) {
            pair.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0),
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
            pair.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0),
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
        }
        send_inputs(&pair)?;
        std::thread::sleep(Duration::from_millis(pace_ms));
    }
    Ok(())
}

/// Parses a hotkey combo string like `"ctrl+shift+["`, `"shift+a"`, `"ctrl++"`, or `"numpad7"`
/// into Win32 `VIRTUAL_KEY`s.
fn parse_hotkey_vks(combo: &str) -> Result<Vec<VIRTUAL_KEY>> {
    let trimmed = combo.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("empty hotkey"));
    }
    let mut parts: Vec<String> = Vec::new();
    if trimmed == "+" {
        parts.push("+".to_string());
    } else if let Some(prefix) = trimmed.strip_suffix("++") {
        for p in prefix.split('+').map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()) {
            parts.push(p);
        }
        parts.push("+".to_string());
    } else {
        for p in trimmed.split('+').map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()) {
            parts.push(p);
        }
    }
    if parts.is_empty() {
        return Err(anyhow!("empty hotkey"));
    }
    let mut vks = Vec::with_capacity(parts.len());
    for part in &parts {
        let vk = parse_vk(part).ok_or_else(|| anyhow!("unknown key '{}'", part))?;
        vks.push(vk);
    }
    Ok(vks)
}

/// Sends a hardware-scanned key chord like `"shift+a"`, `"ctrl+shift+["`, `"alt+f4"`, `"numpad7"`.
/// Uses real Win32 hardware scan codes (`MapVirtualKeyW`), extended-key flags, and brief modifier
/// hold pacing so OpenGL/Vulkan apps like Blender (`GHOST_SystemWin32`), games, Excalidraw,
/// and Chromium register every shortcut cleanly!
pub fn send_hotkey(combo: &str) -> Result<()> {
    let vks = parse_hotkey_vks(combo)?;
    if vks.len() == 1 {
        send_inputs(&[vk_input(vks[0], false)])?;
        std::thread::sleep(Duration::from_millis(8));
        send_inputs(&[vk_input(vks[0], true)])?;
        return Ok(());
    }

    let (mods, main_keys) = vks.split_at(vks.len() - 1);
    let main_vk = main_keys[0];

    let mod_downs: Vec<INPUT> = mods.iter().map(|&vk| vk_input(vk, false)).collect();
    send_inputs(&mod_downs)?;
    std::thread::sleep(Duration::from_millis(10));

    send_inputs(&[vk_input(main_vk, false)])?;
    std::thread::sleep(Duration::from_millis(10));
    send_inputs(&[vk_input(main_vk, true)])?;
    std::thread::sleep(Duration::from_millis(6));

    let mod_ups: Vec<INPUT> = mods.iter().rev().map(|&vk| vk_input(vk, true)).collect();
    send_inputs(&mod_ups)
}

fn is_extended_vk(vk: VIRTUAL_KEY) -> bool {
    matches!(
        vk,
        VK_INSERT
            | VK_DELETE
            | VK_HOME
            | VK_END
            | VK_PRIOR
            | VK_NEXT
            | VK_LEFT
            | VK_RIGHT
            | VK_UP
            | VK_DOWN
            | VK_DIVIDE
            | VK_LWIN
    )
}

fn vk_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) as u16 };
    let mut flags = if key_up {
        KEYEVENTF_KEYUP
    } else {
        Default::default()
    };
    if is_extended_vk(vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn parse_vk(key: &str) -> Option<VIRTUAL_KEY> {
    match key {
        "ctrl" | "control" => Some(VK_CONTROL),
        "alt" | "menu" => Some(VK_MENU),
        "shift" => Some(VK_SHIFT),
        "win" | "super" | "meta" | "lwin" => Some(VK_LWIN),
        "enter" | "return" => Some(VK_RETURN),
        "tab" => Some(VK_TAB),
        "esc" | "escape" => Some(VK_ESCAPE),
        "space" => Some(VK_SPACE),
        "backspace" | "bksp" => Some(VK_BACK),
        "ins" | "insert" => Some(VK_INSERT),
        "del" | "delete" => Some(VK_DELETE),
        "home" => Some(VK_HOME),
        "end" => Some(VK_END),
        "pageup" | "pgup" => Some(VK_PRIOR),
        "pagedown" | "pgdn" => Some(VK_NEXT),
        "up" => Some(VK_UP),
        "down" => Some(VK_DOWN),
        "left" => Some(VK_LEFT),
        "right" => Some(VK_RIGHT),
        "[" | "lbracket" | "bracketleft" | "opening square bracket" => Some(VK_OEM_4),
        "]" | "rbracket" | "bracketright" | "closing square bracket" => Some(VK_OEM_6),
        "-" | "minus" | "hyphen" => Some(VK_OEM_MINUS),
        "=" | "equal" | "equals" | "+" | "plus" => Some(VK_OEM_PLUS),
        "," | "comma" => Some(VK_OEM_COMMA),
        "." | "period" | "dot" | "full stop" => Some(VK_OEM_PERIOD),
        "/" | "slash" => Some(VK_OEM_2),
        ";" | "semicolon" => Some(VK_OEM_1),
        "'" | "quote" | "apostrophe" => Some(VK_OEM_7),
        "\\" | "backslash" => Some(VK_OEM_5),
        "`" | "backtick" | "grave" | "~" | "tilde" => Some(VK_OEM_3),
        "numpad0" | "num0" => Some(VK_NUMPAD0),
        "numpad1" | "num1" => Some(VK_NUMPAD1),
        "numpad2" | "num2" => Some(VK_NUMPAD2),
        "numpad3" | "num3" => Some(VK_NUMPAD3),
        "numpad4" | "num4" => Some(VK_NUMPAD4),
        "numpad5" | "num5" => Some(VK_NUMPAD5),
        "numpad6" | "num6" => Some(VK_NUMPAD6),
        "numpad7" | "num7" => Some(VK_NUMPAD7),
        "numpad8" | "num8" => Some(VK_NUMPAD8),
        "numpad9" | "num9" => Some(VK_NUMPAD9),
        "numpad+" | "numpadadd" | "add" => Some(VK_ADD),
        "numpad-" | "numpadsubtract" | "subtract" => Some(VK_SUBTRACT),
        "numpad*" | "numpadmultiply" | "multiply" => Some(VK_MULTIPLY),
        "numpad/" | "numpaddivide" | "divide" => Some(VK_DIVIDE),
        "numpad." | "numpaddecimal" | "decimal" => Some(VK_DECIMAL),
        "f1" => Some(VK_F1),
        "f2" => Some(VK_F2),
        "f3" => Some(VK_F3),
        "f4" => Some(VK_F4),
        "f5" => Some(VK_F5),
        "f6" => Some(VK_F6),
        "f7" => Some(VK_F7),
        "f8" => Some(VK_F8),
        "f9" => Some(VK_F9),
        "f10" => Some(VK_F10),
        "f11" => Some(VK_F11),
        "f12" => Some(VK_F12),
        s if s.len() == 1 => {
            let b = s.as_bytes()[0];
            if b.is_ascii_alphanumeric() {
                Some(VIRTUAL_KEY(b.to_ascii_uppercase() as u16))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Returns `(hwnd, left, top, right, bottom)` for the current foreground window in <0.1ms
/// without walking the UIA tree (ideal for instant local scroll/hotkey fast-paths).
pub fn foreground_window_rect() -> Option<(isize, i32, i32, i32, i32)> {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return None;
        }
        let mut r = RECT::default();
        if GetWindowRect(fg, &mut r).is_ok() && (r.right - r.left) > 40 && (r.bottom - r.top) > 40 {
            Some((fg.0 as isize, r.left, r.top, r.right, r.bottom))
        } else {
            None
        }
    }
}

pub fn focus_window_by_hwnd(hwnd_raw: isize) -> Result<()> {
    manage_window_hwnd(hwnd_raw, WindowAction::Focus)
}

pub fn manage_window_hwnd(hwnd_raw: isize, action: WindowAction) -> Result<()> {
    let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
    if hwnd.0.is_null() {
        return Err(anyhow!("invalid window handle"));
    }
    unsafe {
        match action {
            WindowAction::Minimize => {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
            WindowAction::Maximize => {
                let _ = ShowWindow(hwnd, SW_MAXIMIZE);
                let _ = SetForegroundWindow(hwnd);
            }
            WindowAction::Restore => {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            }
            WindowAction::Close => {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            WindowAction::Focus => {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                } else {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
                let fg = GetForegroundWindow();
                let fg_tid = if !fg.0.is_null() {
                    GetWindowThreadProcessId(fg, None)
                } else {
                    0
                };
                let target_tid = GetWindowThreadProcessId(hwnd, None);
                let cur_tid = GetCurrentThreadId();
                let attached_fg = fg_tid != 0
                    && fg_tid != cur_tid
                    && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
                let attached_tgt = target_tid != 0
                    && target_tid != cur_tid
                    && target_tid != fg_tid
                    && AttachThreadInput(cur_tid, target_tid, true).as_bool();
                let _ = BringWindowToTop(hwnd);
                let _ = SetForegroundWindow(hwnd);
                if GetForegroundWindow() != hwnd {
                    // Break Windows foreground lock (e.g. when UWP ApplicationFrameHost holds focus)
                    let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_NOTOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                    );
                    let _ = SetForegroundWindow(hwnd);
                }
                if attached_tgt {
                    let _ = AttachThreadInput(cur_tid, target_tid, false);
                }
                if attached_fg {
                    let _ = AttachThreadInput(cur_tid, fg_tid, false);
                }
            }
        }
    }
    Ok(())
}
