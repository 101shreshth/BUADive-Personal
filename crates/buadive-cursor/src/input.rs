use anyhow::{anyhow, Result};
use std::time::Duration;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_BACK, VK_CONTROL,
    VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_F10, VK_F11, VK_F12, VK_F2, VK_F3, VK_F4,
    VK_F5, VK_F6, VK_F7, VK_F8, VK_F9, VK_HOME, VK_LEFT, VK_LWIN, VK_MENU, VK_NEXT, VK_PRIOR,
    VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, GetForegroundWindow, GetAncestor, WindowFromPoint, GA_ROOT,
    GetWindowThreadProcessId, IsIconic, PostMessageW, SetForegroundWindow, ShowWindow,
    ASFW_ANY, WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_LBUTTONDBLCLK,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_RBUTTONDBLCLK, WM_MOUSEWHEEL, WM_MOUSEHWHEEL,
    SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, WM_CLOSE,
};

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

/// Resolve a point against the observed application. Never inject physical mouse
/// input, even if an app rejects window messages or another window covers it.
struct PointerTarget(HWND);

fn packed(x: i32, y: i32) -> Result<LPARAM> {
    let (x, y) = (i16::try_from(x)?, i16::try_from(y)?);
    Ok(LPARAM((x as u16 as isize) | ((y as u16 as isize) << 16)))
}

impl PointerTarget {
    fn at(expected: isize, x: i32, y: i32) -> Result<Self> {
        unsafe {
            let hwnd = WindowFromPoint(POINT { x, y });
            if expected == 0 || hwnd.0.is_null()
                || GetAncestor(hwnd, GA_ROOT).0 as isize != expected
            {
                return Err(anyhow!("Point is outside the observed window or obscured. Refresh the UI."));
            }
            Ok(Self(hwnd))
        }
    }

    fn client(&self, x: i32, y: i32) -> Result<LPARAM> {
        let mut point = POINT { x, y };
        unsafe { ScreenToClient(self.0, &mut point).ok()?; }
        packed(point.x, point.y)
    }

    fn post(&self, msg: u32, keys: usize, point: LPARAM) -> Result<()> {
        unsafe { PostMessageW(self.0, msg, WPARAM(keys), point)?; }
        Ok(())
    }
}

pub fn mouse_click(window: isize, x: i32, y: i32, right: bool, double: bool) -> Result<()> {
    let target = PointerTarget::at(window, x, y)?;
    let point = target.client(x, y)?;
    let (down, up, dbl, key) = if right {
        (WM_RBUTTONDOWN, WM_RBUTTONUP, WM_RBUTTONDBLCLK, 2)
    } else {
        (WM_LBUTTONDOWN, WM_LBUTTONUP, WM_LBUTTONDBLCLK, 1)
    };
    target.post(WM_MOUSEMOVE, 0, point)?;
    target.post(down, key, point)?;
    target.post(up, 0, point)?;
    if double {
        target.post(dbl, key, point)?;
        target.post(up, 0, point)?;
    }
    Ok(())
}

pub fn mouse_drag(window: isize, fx: i32, fy: i32, tx: i32, ty: i32) -> Result<()> {
    let target = PointerTarget::at(window, fx, fy)?;
    PointerTarget::at(window, tx, ty)?;
    let start = target.client(fx, fy)?;
    let end = target.client(tx, ty)?;
    target.post(WM_MOUSEMOVE, 0, start)?;
    target.post(WM_LBUTTONDOWN, 1, start)?;
    let moved = (1..=8).try_for_each(|i| {
        let point = target.client(fx + (tx - fx) * i / 8, fy + (ty - fy) * i / 8)?;
        target.post(WM_MOUSEMOVE, 1, point)
    });
    target.post(WM_LBUTTONUP, 0, end)?;
    moved
}

pub fn mouse_scroll(window: isize, (x,y): (i32,i32), direction: &str, ticks: i32) -> Result<()> {
    let target = PointerTarget::at(window, x, y)?;
    let (msg, sign) = match direction {
        "up" => (WM_MOUSEWHEEL, 1),
        "down" => (WM_MOUSEWHEEL, -1),
        "left" => (WM_MOUSEHWHEEL, -1),
        "right" => (WM_MOUSEHWHEEL, 1),
        _ => return Err(anyhow!("Invalid scroll direction")),
    };
    let delta = (sign * ticks.clamp(1, 100) * 120) as i16;
    target.post(msg, (delta as u16 as usize) << 16, packed(x, y)?)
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
}

/// Fast, reliable Unicode text typing via SendInput (handles newlines & arbitrary Unicode).
pub fn type_unicode_text(text: &str) -> Result<()> {
    let mut batch = Vec::with_capacity(text.len() * 2);
    for ch in text.chars() {
        if ch == '\n' {
            batch.push(vk_input(VK_RETURN, false));
            batch.push(vk_input(VK_RETURN, true));
            continue;
        }
        if ch == '\t' {
            batch.push(vk_input(VK_TAB, false));
            batch.push(vk_input(VK_TAB, true));
            continue;
        }
        let mut utf16 = [0u16; 2];
        for &mut unit in ch.encode_utf16(&mut utf16) {
            batch.push(INPUT {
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
            batch.push(INPUT {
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
    }
    // Send in chunks of 64 events so target message queues stay responsive
    for chunk in batch.chunks(64) {
        send_inputs(chunk)?;
        if batch.len() > 64 {
            std::thread::sleep(Duration::from_millis(4));
        }
    }
    Ok(())
}

/// Sends a key chord like "ctrl+l", "ctrl+a", "alt+f4", "enter", "win+r", "ctrl+shift+t".
pub fn send_hotkey(combo: &str) -> Result<()> {
    let parts: Vec<String> = combo
        .split('+')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return Err(anyhow!("empty hotkey"));
    }

    let mut vks = Vec::with_capacity(parts.len());
    for part in &parts {
        let vk = parse_vk(part).ok_or_else(|| anyhow!("unknown key '{}'", part))?;
        vks.push(vk);
    }

    let mut inputs = Vec::with_capacity(vks.len() * 2);
    for &vk in &vks {
        inputs.push(vk_input(vk, false));
    }
    for &vk in vks.iter().rev() {
        inputs.push(vk_input(vk, true));
    }
    send_inputs(&inputs)
}

fn vk_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if key_up {
                    KEYEVENTF_KEYUP
                } else {
                    Default::default()
                },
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
        "del" | "delete" => Some(VK_DELETE),
        "home" => Some(VK_HOME),
        "end" => Some(VK_END),
        "pageup" | "pgup" => Some(VK_PRIOR),
        "pagedown" | "pgdn" => Some(VK_NEXT),
        "up" => Some(VK_UP),
        "down" => Some(VK_DOWN),
        "left" => Some(VK_LEFT),
        "right" => Some(VK_RIGHT),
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
                let cur_tid = GetCurrentThreadId();
                let attached = fg_tid != 0 && fg_tid != cur_tid
                    && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
                let _ = BringWindowToTop(hwnd);
                let _ = SetForegroundWindow(hwnd);
                if attached {
                    let _ = AttachThreadInput(cur_tid, fg_tid, false);
                }
            }
        }
    }
    Ok(())
}
