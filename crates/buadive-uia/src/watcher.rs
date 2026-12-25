use crate::engine::UiaEngine;
use crate::types::UiSnapshot;
use anyhow::Result;
use buadive_core::{SteerEvent, SteeringHub};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use windows::core::{implement, Result as WinResult};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationEventHandler,
    IUIAutomationEventHandler_Impl, IUIAutomationFocusChangedEventHandler,
    IUIAutomationFocusChangedEventHandler_Impl, IUIAutomationPropertyChangedEventHandler,
    IUIAutomationPropertyChangedEventHandler_Impl, IUIAutomationStructureChangedEventHandler,
    IUIAutomationStructureChangedEventHandler_Impl, StructureChangeType, TreeScope_Subtree,
    UIA_NamePropertyId, UIA_ToggleToggleStatePropertyId, UIA_ValueValuePropertyId,
    UIA_Window_WindowClosedEventId, UIA_Window_WindowOpenedEventId,
};

#[derive(Debug, Clone)]
enum RawUiaSignal {
    Focus(String),
    WindowOpened(String),
    WindowClosed(String),
    Structure,
    Property,
}

#[implement(IUIAutomationFocusChangedEventHandler)]
struct FocusHandler {
    tx: mpsc::Sender<RawUiaSignal>,
}

impl IUIAutomationFocusChangedEventHandler_Impl for FocusHandler_Impl {
    fn HandleFocusChangedEvent(&self, sender: Option<&IUIAutomationElement>) -> WinResult<()> {
        let name = sender
            .and_then(|e| unsafe { e.CurrentName().ok() })
            .map(|b| b.to_string())
            .unwrap_or_default();
        let _ = self.tx.send(RawUiaSignal::Focus(name));
        Ok(())
    }
}

#[implement(IUIAutomationEventHandler)]
struct WindowEventHandler {
    tx: mpsc::Sender<RawUiaSignal>,
}

impl IUIAutomationEventHandler_Impl for WindowEventHandler_Impl {
    fn HandleAutomationEvent(
        &self,
        sender: Option<&IUIAutomationElement>,
        eventid: windows::Win32::UI::Accessibility::UIA_EVENT_ID,
    ) -> WinResult<()> {
        let name = sender
            .and_then(|e| unsafe { e.CurrentName().ok() })
            .map(|b| b.to_string())
            .unwrap_or_default();
        if eventid == UIA_Window_WindowOpenedEventId {
            let _ = self.tx.send(RawUiaSignal::WindowOpened(name));
        } else if eventid == UIA_Window_WindowClosedEventId {
            let _ = self.tx.send(RawUiaSignal::WindowClosed(name));
        }
        Ok(())
    }
}

#[implement(IUIAutomationStructureChangedEventHandler)]
struct StructureHandler {
    tx: mpsc::Sender<RawUiaSignal>,
}

impl IUIAutomationStructureChangedEventHandler_Impl for StructureHandler_Impl {
    fn HandleStructureChangedEvent(
        &self,
        _sender: Option<&IUIAutomationElement>,
        _changetype: StructureChangeType,
        _runtimeid: *const windows::Win32::System::Com::SAFEARRAY,
    ) -> WinResult<()> {
        let _ = self.tx.send(RawUiaSignal::Structure);
        Ok(())
    }
}

#[implement(IUIAutomationPropertyChangedEventHandler)]
struct PropertyHandler {
    tx: mpsc::Sender<RawUiaSignal>,
}

impl IUIAutomationPropertyChangedEventHandler_Impl for PropertyHandler_Impl {
    fn HandlePropertyChangedEvent(
        &self,
        _sender: Option<&IUIAutomationElement>,
        _propertyid: windows::Win32::UI::Accessibility::UIA_PROPERTY_ID,
        _newvalue: &windows::core::VARIANT,
    ) -> WinResult<()> {
        let _ = self.tx.send(RawUiaSignal::Property);
        Ok(())
    }
}

/// Real-time UIA DOM-change event watcher with debounced diff emission into `SteeringHub`.
pub struct UiaEventWatcher {
    active_task: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
}

impl UiaEventWatcher {
    pub fn start(
        uia: UiaEngine,
        hub: SteeringHub,
        debounce_ms: u64,
        runtime: tokio::runtime::Handle,
    ) -> Result<Self> {
        let active_task = Arc::new(AtomicBool::new(false));
        let shutdown = Arc::new(AtomicBool::new(false));

        let (sig_tx, sig_rx) = mpsc::channel::<RawUiaSignal>();

        // Thread 1: COM MTA UIA event subscription host (zero polling!)
        let shutdown_com = Arc::clone(&shutdown);
        std::thread::Builder::new()
            .name("buadive-uia-events".into())
            .spawn(move || unsafe {
                if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                    return;
                }
                let Ok(automation) =
                    CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
                else {
                    CoUninitialize();
                    return;
                };
                let Ok(root) = automation.GetRootElement() else {
                    CoUninitialize();
                    return;
                };

                let focus_h: IUIAutomationFocusChangedEventHandler = FocusHandler {
                    tx: sig_tx.clone(),
                }
                .into();
                let win_h: IUIAutomationEventHandler = WindowEventHandler {
                    tx: sig_tx.clone(),
                }
                .into();
                let struct_h: IUIAutomationStructureChangedEventHandler = StructureHandler {
                    tx: sig_tx.clone(),
                }
                .into();
                let prop_h: IUIAutomationPropertyChangedEventHandler = PropertyHandler {
                    tx: sig_tx.clone(),
                }
                .into();

                let _ = automation.AddFocusChangedEventHandler(None, &focus_h);
                let _ = automation.AddAutomationEventHandler(
                    UIA_Window_WindowOpenedEventId,
                    &root,
                    TreeScope_Subtree,
                    None,
                    &win_h,
                );
                let _ = automation.AddAutomationEventHandler(
                    UIA_Window_WindowClosedEventId,
                    &root,
                    TreeScope_Subtree,
                    None,
                    &win_h,
                );
                let _ = automation.AddStructureChangedEventHandler(
                    &root,
                    TreeScope_Subtree,
                    None,
                    &struct_h,
                );
                let props = [
                    UIA_NamePropertyId,
                    UIA_ValueValuePropertyId,
                    UIA_ToggleToggleStatePropertyId,
                ];
                let _ = automation.AddPropertyChangedEventHandlerNativeArray(
                    &root,
                    TreeScope_Subtree,
                    None,
                    &prop_h,
                    &props,
                );

                while !shutdown_com.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(120));
                }

                let _ = automation.RemoveAllEventHandlers();
                drop(focus_h);
                drop(win_h);
                drop(struct_h);
                drop(prop_h);
                drop(root);
                drop(automation);
                CoUninitialize();
            })?;

        // Thread 2: Smart debouncer + structural diff emitter
        let active_deb = Arc::clone(&active_task);
        let shutdown_deb = Arc::clone(&shutdown);
        std::thread::Builder::new()
            .name("buadive-uia-debouncer".into())
            .spawn(move || {
                let mut last_snap: Option<UiSnapshot> = None;
                let debounce = Duration::from_millis(debounce_ms.clamp(50, 350));

                while !shutdown_deb.load(Ordering::Relaxed) {
                    let first = match sig_rx.recv_timeout(Duration::from_millis(150)) {
                        Ok(s) => s,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };

                    if !active_deb.load(Ordering::Relaxed) {
                        // Drain queued idle events without doing UIA work (zero idle overhead!)
                        while sig_rx.try_recv().is_ok() {}
                        last_snap = None;
                        continue;
                    }

                    // Coalesce burst of UIA events over the debounce window
                    let mut notes = Vec::new();
                    record_signal(&first, &mut notes);
                    let deadline = Instant::now() + debounce;
                    while Instant::now() < deadline {
                        let rem = deadline.saturating_duration_since(Instant::now());
                        match sig_rx.recv_timeout(rem) {
                            Ok(sig) => record_signal(&sig, &mut notes),
                            Err(_) => break,
                        }
                    }

                    if !active_deb.load(Ordering::Relaxed) {
                        continue;
                    }

                    let snap_res = runtime.block_on(uia.snapshot_foreground(55));
                    if let Ok(curr) = snap_res {
                        let diff = if let Some(prev) = &last_snap {
                            curr.diff_from(prev)
                        } else {
                            None
                        };
                        last_snap = Some(curr);

                        let summary = match diff {
                            Some(d) => d,
                            None if !notes.is_empty() => notes.into_iter().take(3).collect::<Vec<_>>().join("\n"),
                            None => continue,
                        };
                        hub.send(SteerEvent::dom_change(summary));
                    }
                }
            })?;

        Ok(Self {
            active_task,
            shutdown,
        })
    }

    /// Enable or disable live DOM-change steering emission (disabled when idle for 0% CPU).
    pub fn set_task_active(&self, active: bool) {
        self.active_task.store(active, Ordering::SeqCst);
    }
}

impl Drop for UiaEventWatcher {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
    }
}

fn record_signal(sig: &RawUiaSignal, notes: &mut Vec<String>) {
    match sig {
        RawUiaSignal::WindowOpened(name) if !name.trim().is_empty() => {
            let entry = format!("+ opened window \"{}\"", name.trim());
            if !notes.contains(&entry) {
                notes.push(entry);
            }
        }
        RawUiaSignal::WindowClosed(name) if !name.trim().is_empty() => {
            let entry = format!("- closed window \"{}\"", name.trim());
            if !notes.contains(&entry) {
                notes.push(entry);
            }
        }
        RawUiaSignal::Focus(name) if !name.trim().is_empty() => {
            let entry = format!("~ focused \"{}\"", name.trim());
            if !notes.contains(&entry) {
                notes.push(entry);
            }
        }
        _ => {}
    }
}
