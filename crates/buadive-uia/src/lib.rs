pub mod chromium;
pub mod engine;
pub mod helper;
pub mod types;
pub mod watcher;

pub use engine::{is_browser_process, is_self_window, score_browser_tab_match, UiaActionResult, UiaEngine};
pub use helper::{
    run_uia_helper_stdio, HelperRequest, HelperResponse, KillOnCloseJob, SupervisedUiaHelper,
    UIA_HELPER_TIMEOUT,
};
pub use types::{
    verify_live_target, BrowserTab, Rect, TargetVerification, UiAction, UiLayer, UiNode,
    UiSnapshot, WindowInfo,
};
pub use watcher::{UiaChangeSignal, UiaEventWatcher};
