//! Dive 3 Phase 5 native Win32 un-bypassable Confirm dialog (inspired by Freefall).
//!
//! Displays a top-most native Windows confirmation prompt before consequential desktop actions
//! (Send, Post, Buy, Delete, Submit) with:
//! - Default button = **No / Deny** (`MB_DEFBUTTON2`) so stray Enter never approves
//! - Instant Win32 `WH_CBT` hook registering the dialog HWND via `set_confirm_dialog_hwnd`
//!   so BUA Dive's own synthetic mouse/keyboard engine CANNOT click or type into it
//! - `WDA_EXCLUDEFROMCAPTURE` applied on creation so the model never sees or clicks it

use buadive_cursor::set_confirm_dialog_hwnd;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, MessageBoxW, SetWindowDisplayAffinity, SetWindowsHookExW, UnhookWindowsHookEx,
    HCBT_ACTIVATE, HCBT_CREATEWND, HHOOK, IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_SYSTEMMODAL,
    MB_TOPMOST, MB_YESNO, WDA_EXCLUDEFROMCAPTURE, WH_CBT,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmRequest {
    pub action: String,
    pub target: String,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmOutcome {
    Approved,
    Denied,
}

impl ConfirmRequest {
    pub fn format_body(&self) -> String {
        let mut s = format!(
            "BUA Dive wants to run a consequential action:\n\nAction: {}\nTarget: {}",
            self.action.trim(),
            if self.target.trim().is_empty() {
                "Active window"
            } else {
                self.target.trim()
            }
        );
        if !self.detail.trim().is_empty() {
            s.push_str("\nDetails: ");
            s.push_str(self.detail.trim());
        }
        s.push_str("\n\nAllow this action? (Default is No — synthetic input is blocked until you decide.)");
        s
    }
}

struct ConfirmGuard {
    hook: Option<HHOOK>,
}

impl Drop for ConfirmGuard {
    fn drop(&mut self) {
        set_confirm_dialog_hwnd(0);
        if let Some(h) = self.hook.take() {
            unsafe {
                let _ = UnhookWindowsHookEx(h);
            }
        }
    }
}

unsafe extern "system" fn cbt_confirm_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HCBT_CREATEWND as i32 || code == HCBT_ACTIVATE as i32 {
        let hwnd = HWND(wparam.0 as *mut core::ffi::c_void);
        if !hwnd.0.is_null() {
            set_confirm_dialog_hwnd(hwnd.0 as isize);
            unsafe {
                let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Shows an un-bypassable native Windows confirmation dialog on a blocking OS thread.
#[allow(dead_code)]
pub fn request_human_confirmation(req: &ConfirmRequest) -> ConfirmOutcome {
    let title: Vec<u16> = "BUA Dive — Confirm Consequential Action\0"
        .encode_utf16()
        .collect();
    let body: Vec<u16> = format!("{}\0", req.format_body())
        .encode_utf16()
        .collect();

    let hook = unsafe {
        SetWindowsHookExW(WH_CBT, Some(cbt_confirm_hook), None, GetCurrentThreadId()).ok()
    };
    let _guard = ConfirmGuard { hook };

    let res = unsafe {
        MessageBoxW(
            None,
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_TOPMOST | MB_SYSTEMMODAL,
        )
    };
    if res == IDYES {
        ConfirmOutcome::Approved
    } else {
        ConfirmOutcome::Denied
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirm_request_formats_clear_human_prompt_and_guard_clears_hwnd() {
        let req = ConfirmRequest {
            action: "Send email".into(),
            target: "Gmail — Q4 Report".into(),
            detail: "To: alice@example.com".into(),
        };
        let body = req.format_body();
        assert!(body.contains("Send email"));
        assert!(body.contains("Gmail — Q4 Report"));
        assert!(body.contains("Default is No"));

        set_confirm_dialog_hwnd(0x7777);
        {
            let _guard = ConfirmGuard { hook: None };
            assert_eq!(buadive_cursor::confirm_dialog_hwnd(), 0x7777);
        }
        assert_eq!(buadive_cursor::confirm_dialog_hwnd(), 0);
    }
}
