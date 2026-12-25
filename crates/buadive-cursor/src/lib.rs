pub mod apps;
pub mod input;
pub mod overlay;
pub mod screenshot;

pub use apps::{AppCatalog, FileEntry, InstalledApp};
pub use input::{
    focus_window_by_hwnd, hover_point, manage_window_hwnd, mouse_click, mouse_drag, mouse_scroll,
    send_hotkey, type_unicode_text, BatchCursorScope, WindowAction,
};
pub use overlay::{CursorAnimator, CursorState};
pub use screenshot::{capture_screenshot, ScreenResolution, ScreenshotResult, ScreenshotScope};
