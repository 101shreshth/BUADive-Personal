use crate::harness::AgentHarness;
use anyhow::{anyhow, Result};
use buadive_core::AppConfig;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetWindowTextW,
    PostMessageW, PostQuitMessage, RegisterClassW, SendMessageW, SetWindowTextW, ShowWindow,
    TranslateMessage, BM_GETCHECK, CS_HREDRAW, CS_VREDRAW, HMENU, MSG, SW_SHOWNORMAL,
    WM_CLOSE, WM_COMMAND, WM_DESTROY, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_OVERLAPPED,
    WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

const ID_EDIT_QUERY: usize = 101;
const ID_BTN_SUBMIT: usize = 102;
const ID_CHK_TURBO: usize = 103;
const ID_BTN_COUNTER: usize = 104;
const ID_LBL_STATUS: usize = 105;

const BS_AUTOCHECKBOX_U32: u32 = 0x0003;
const ES_AUTOHSCROLL_U32: u32 = 0x0080;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SandboxState {
    pub query_text: String,
    pub submitted_text: String,
    pub turbo_enabled: bool,
    pub counter: i32,
    pub status_label: String,
}

static SANDBOX_STATE: std::sync::OnceLock<Arc<Mutex<SandboxState>>> = std::sync::OnceLock::new();
static SANDBOX_CTRLS: std::sync::OnceLock<Arc<Mutex<(isize, isize, isize)>>> =
    std::sync::OnceLock::new();

fn shared_state() -> &'static Arc<Mutex<SandboxState>> {
    SANDBOX_STATE.get_or_init(|| Arc::new(Mutex::new(SandboxState::default())))
}

fn shared_ctrls() -> &'static Arc<Mutex<(isize, isize, isize)>> {
    SANDBOX_CTRLS.get_or_init(|| Arc::new(Mutex::new((0, 0, 0))))
}

/// Handle to a real native Win32 accessible sandbox window for deterministic UIA & agent testing.
pub struct SandboxHandle {
    pub hwnd: isize,
}

impl SandboxHandle {
    pub fn spawn() -> Result<Self> {
        {
            let mut st = shared_state().lock();
            *st = SandboxState {
                query_text: String::new(),
                submitted_text: String::new(),
                turbo_enabled: false,
                counter: 0,
                status_label: "Status: Ready | Count: 0 | Turbo: OFF".into(),
            };
        }

        let (tx, rx) = mpsc::channel::<Result<isize>>();
        std::thread::Builder::new()
            .name("buadive-sandbox-win".into())
            .spawn(move || {
                match create_sandbox_window() {
                    Ok(hwnd) => {
                        let _ = tx.send(Ok(hwnd.0 as isize));
                        let mut msg = MSG::default();
                        unsafe {
                            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                                let _ = TranslateMessage(&msg);
                                DispatchMessageW(&msg);
                            }
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                    }
                }
            })?;

        let hwnd = rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| anyhow!("sandbox window startup timed out"))??;
        std::thread::sleep(Duration::from_millis(120));
        Ok(Self { hwnd })
    }

    pub fn state(&self) -> SandboxState {
        shared_state().lock().clone()
    }

    pub fn close(self) {
        let hwnd = HWND(self.hwnd as *mut core::ffi::c_void);
        unsafe {
            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

unsafe extern "system" fn sandbox_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let ctrl_id = (wparam.0 & 0xFFFF) as usize;
            let (edit_h, chk_h, lbl_h) = *shared_ctrls().lock();
            let edit_hwnd = HWND(edit_h as *mut core::ffi::c_void);
            let chk_hwnd = HWND(chk_h as *mut core::ffi::c_void);
            let lbl_hwnd = HWND(lbl_h as *mut core::ffi::c_void);

            let mut updated = false;
            {
                let mut st = shared_state().lock();
                if ctrl_id == ID_BTN_SUBMIT {
                    let mut buf = [0u16; 256];
                    let len = unsafe { GetWindowTextW(edit_hwnd, &mut buf) } as usize;
                    st.query_text = String::from_utf16_lossy(&buf[..len]);
                    st.submitted_text = st.query_text.clone();
                    updated = true;
                } else if ctrl_id == ID_CHK_TURBO {
                    let checked = unsafe { SendMessageW(chk_hwnd, BM_GETCHECK, WPARAM(0), LPARAM(0)) };
                    st.turbo_enabled = checked.0 != 0;
                    updated = true;
                } else if ctrl_id == ID_BTN_COUNTER {
                    st.counter += 1;
                    updated = true;
                }
                if updated {
                    st.status_label = format!(
                        "Status: {} | Count: {} | Turbo: {}",
                        if st.submitted_text.is_empty() {
                            "Ready".to_string()
                        } else {
                            format!("Submitted {}", st.submitted_text)
                        },
                        st.counter,
                        if st.turbo_enabled { "ON" } else { "OFF" }
                    );
                    let wide: Vec<u16> = st
                        .status_label
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .collect();
                    unsafe {
                        let _ = SetWindowTextW(lbl_hwnd, windows::core::PCWSTR(wide.as_ptr()));
                    }
                }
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

fn create_sandbox_window() -> Result<HWND> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class_name = w!("BUADiveSandboxWindowClass");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(sandbox_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            Default::default(),
            class_name,
            w!("BUADive Sandbox Target"),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            180,
            180,
            460,
            260,
            None,
            None,
            hinstance,
            None,
        )?;

        let edit = CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL_U32),
            20,
            24,
            280,
            30,
            hwnd,
            HMENU(ID_EDIT_QUERY as *mut core::ffi::c_void),
            hinstance,
            None,
        )?;

        let _submit = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Submit Query"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            312,
            24,
            116,
            30,
            hwnd,
            HMENU(ID_BTN_SUBMIT as *mut core::ffi::c_void),
            hinstance,
            None,
        )?;

        let chk = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Enable Turbo"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_AUTOCHECKBOX_U32),
            20,
            74,
            160,
            28,
            hwnd,
            HMENU(ID_CHK_TURBO as *mut core::ffi::c_void),
            hinstance,
            None,
        )?;

        let _counter = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Increment Counter"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            200,
            72,
            160,
            32,
            hwnd,
            HMENU(ID_BTN_COUNTER as *mut core::ffi::c_void),
            hinstance,
            None,
        )?;

        let lbl = CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!("Status: Ready | Count: 0 | Turbo: OFF"),
            WS_CHILD | WS_VISIBLE,
            20,
            132,
            410,
            44,
            hwnd,
            HMENU(ID_LBL_STATUS as *mut core::ffi::c_void),
            hinstance,
            None,
        )?;

        *shared_ctrls().lock() = (
            edit.0 as isize,
            chk.0 as isize,
            lbl.0 as isize,
        );

        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        Ok(hwnd)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TestMode {
    Sandbox,
    Live,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestCaseResult {
    pub name: String,
    pub mode: TestMode,
    pub passed: bool,
    pub steps: usize,
    pub duration_ms: u64,
    pub details: String,
    pub run_id: Option<String>,
}

/// Runs deterministic UIA + executor tests directly against the built-in Sandbox Window (no LLM needed).
pub async fn run_sandbox_deterministic_tests(harness: &AgentHarness, cfg: &AppConfig) -> Vec<TestCaseResult> {
    let mut results = Vec::new();
    let started = Instant::now();
    let sandbox = match SandboxHandle::spawn() {
        Ok(s) => s,
        Err(e) => {
            results.push(TestCaseResult {
                name: "Sandbox Window Spawn".into(),
                mode: TestMode::Sandbox,
                passed: false,
                steps: 0,
                duration_ms: 0,
                details: format!("{e:#}"),
                run_id: None,
            });
            return results;
        }
    };

    let _ = harness.executor.focus_hwnd(sandbox.hwnd);
    tokio::time::sleep(Duration::from_millis(120)).await;
    let snap = harness.executor.uia.snapshot_window(sandbox.hwnd, 40).await;
    let Ok(snap) = snap else {
        sandbox.close();
        results.push(TestCaseResult {
            name: "Sandbox UIA Snapshot".into(),
            mode: TestMode::Sandbox,
            passed: false,
            steps: 0,
            duration_ms: started.elapsed().as_millis() as u64,
            details: "Failed to capture UIA snapshot of sandbox window".into(),
            run_id: None,
        });
        return results;
    };

    let has_submit = snap.find_node(None, Some("Submit Query")).is_some();
    let has_turbo = snap.find_node(None, Some("Enable Turbo")).is_some();
    let has_counter = snap.find_node(None, Some("Increment Counter")).is_some();
    let edit_id = snap.nodes.iter().find(|n| n.role == "edit").map(|n| n.id.clone());

    results.push(TestCaseResult {
        name: "Sandbox UIA Tree Discovery".into(),
        mode: TestMode::Sandbox,
        passed: has_submit && has_turbo && has_counter && edit_id.is_some(),
        steps: 1,
        duration_ms: snap.captured_ms,
        details: format!("Found {} nodes (submit={}, turbo={}, counter={}, edit={:?})", snap.nodes.len(), has_submit, has_turbo, has_counter, edit_id),
        run_id: None,
    });

    // Test direct UIA typing, clicking, toggling, and incrementing
    let t2 = Instant::now();
    let mut current_snap = snap;
    if let Some(eid) = edit_id {
        if let Ok(r) = harness
            .executor
            .execute(
                "type_text",
                &serde_json::json!({ "id": eid, "text": "BUADive Fast", "clear": true }),
                Some(&current_snap),
                cfg,
            )
            .await
        {
            if let Some(ns) = r.new_snapshot {
                current_snap = ns;
            }
        }
    }
    let _ = harness
        .executor
        .execute(
            "click",
            &serde_json::json!({ "name": "Submit Query" }),
            Some(&current_snap),
            cfg,
        )
        .await;
    let _ = harness
        .executor
        .execute(
            "toggle",
            &serde_json::json!({ "name": "Enable Turbo" }),
            Some(&current_snap),
            cfg,
        )
        .await;
    let _ = harness
        .executor
        .execute(
            "click",
            &serde_json::json!({ "name": "Increment Counter" }),
            Some(&current_snap),
            cfg,
        )
        .await;

    tokio::time::sleep(Duration::from_millis(100)).await;
    let st = sandbox.state();
    let passed = st.submitted_text == "BUADive Fast" && st.turbo_enabled && st.counter >= 1;
    results.push(TestCaseResult {
        name: "Sandbox Native UIA Execution (Type + Submit + Toggle + Click)".into(),
        mode: TestMode::Sandbox,
        passed,
        steps: 4,
        duration_ms: t2.elapsed().as_millis() as u64,
        details: st.status_label,
        run_id: None,
    });

    sandbox.close();
    results
}

/// Runs an end-to-end LLM-driven test case in either Sandbox or Live Desktop mode.
pub async fn run_test_case(
    harness: &AgentHarness,
    cfg: &AppConfig,
    name: impl Into<String>,
    goal: impl Into<String>,
    mode: TestMode,
) -> TestCaseResult {
    let name = name.into();
    let goal = goal.into();
    let started = Instant::now();

    let sandbox = if mode == TestMode::Sandbox {
        SandboxHandle::spawn().ok()
    } else {
        None
    };
    let pinned = sandbox.as_ref().map(|s| s.hwnd);

    let outcome = harness.run_task(&goal, cfg.clone(), pinned).await;

    let mut passed = false;
    let details;
    let mut steps = 0;
    let mut run_id = None;

    match outcome {
        Ok(out) => {
            steps = out.steps_taken;
            run_id = Some(out.run_id);
            if let Some(ref sb) = sandbox {
                let st = sb.state();
                passed = out.success && (!st.submitted_text.is_empty() || st.counter > 0 || st.turbo_enabled);
                details = format!("Agent: {} | Sandbox: {}", out.summary, st.status_label);
            } else {
                passed = out.success;
                details = out.summary;
            }
        }
        Err(e) => {
            details = format!("Error: {e:#}");
        }
    }

    if let Some(sb) = sandbox {
        sb.close();
    }

    TestCaseResult {
        name,
        mode,
        passed,
        steps,
        duration_ms: started.elapsed().as_millis() as u64,
        details,
        run_id,
    }
}
