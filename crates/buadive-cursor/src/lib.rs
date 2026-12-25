pub mod apps;
pub mod cv_watch;
pub mod input;
pub mod overlay;
pub mod screenshot;

pub use apps::{AppCatalog, FileEntry, InstalledApp};
pub use cv_watch::{
    capture_cv_frame, wait_for_visual_transition, CvTransitionReport, FrameDelta, LumaFrame,
};
pub use input::{
    focus_window_by_hwnd, foreground_window_rect, hover_point, manage_window_hwnd, mouse_click,
    mouse_drag, mouse_scroll, send_hotkey, type_unicode_text, BatchCursorScope, WindowAction,
};
pub use overlay::{CursorAnimator, CursorState};
pub use screenshot::{capture_screenshot, ScreenResolution, ScreenshotResult, ScreenshotScope};
