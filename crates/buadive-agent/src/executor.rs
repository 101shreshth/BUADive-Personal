use anyhow::{anyhow, Result};
use buadive_core::AppConfig;
use buadive_cursor::{
    capture_screenshot, focus_window_by_hwnd, manage_window_hwnd, mouse_click, mouse_drag,
    mouse_scroll, send_hotkey, type_unicode_text, AppCatalog, CursorAnimator, ScreenResolution,
    ScreenshotResult, ScreenshotScope, WindowAction,
};
use buadive_providers::ChatImage;
use buadive_uia::{UiNode, UiSnapshot, UiaEngine};
use serde_json::Value;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct ExecutedAction {
    pub tool: String,
    pub summary: String,
    pub output: String,
    pub duration_ms: u64,
    pub new_snapshot: Option<UiSnapshot>,
    pub attached_image: Option<ChatImage>,
    pub aborted_by_user: bool,
}

#[derive(Clone)]
pub struct ToolExecutor {
    pub uia: UiaEngine,
    pub cursor: Option<CursorAnimator>,
    pub apps: AppCatalog,
}

impl ToolExecutor {
    pub fn new(uia: UiaEngine, cursor: Option<CursorAnimator>, apps: AppCatalog) -> Self {
        Self { uia, cursor, apps }
    }

    pub async fn execute(
        &self,
        tool: &str,
        args: &Value,
        last_snap: Option<&UiSnapshot>,
        cfg: &AppConfig,
    ) -> Result<ExecutedAction> {
        let started = Instant::now();
        let mut attached_image: Option<ChatImage> = None;
        let mut need_dom_refresh = false;
        let mut settle_ms: u64 = 60;
        let mut aborted_by_user = false;
        let summary: String;
        let output: String;

        let window = last_snap.map_or(0, |s| s.window.hwnd);
        match tool {
            "open_url" => {
                let url = args.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
                if url.is_empty() {
                    return Err(anyhow!("open_url requires non-empty 'url'"));
                }
                summary = format!("Opening {}", short_label(url, 26));
                if let Some(ref c) = self.cursor {
                    c.set_label(&summary);
                }
                output = AppCatalog::open_url(url)?;
                need_dom_refresh = true;
                settle_ms = 900;
            }

            "open_app" => {
                let app = args.get("app").and_then(|v| v.as_str()).unwrap_or("").trim();
                let extra_args = args.get("args").and_then(|v| v.as_str());
                if app.is_empty() {
                    return Err(anyhow!("open_app requires 'app'"));
                }
                summary = format!("Opening {}", short_label(app, 22));
                if let Some(ref c) = self.cursor {
                    c.set_label(&summary);
                }
                output = self.apps.launch_app(app, extra_args)?;
                need_dom_refresh = true;
                settle_ms = 650;
            }

            "list_apps" => {
                let query = args.get("query").and_then(|v| v.as_str());
                let list = self.apps.search(query, 24);
                summary = format!("Listed {} installed apps", list.len());
                if list.is_empty() {
                    output = "No matching installed apps found.".into();
                } else {
                    output = list
                        .into_iter()
                        .map(|a| format!("- {} ({})", a.name, a.source))
                        .collect::<Vec<_>>()
                        .join("\n");
                }
            }

            "open_path" => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                summary = format!("Opening {}", short_label(path, 22));
                output = AppCatalog::open_path(path)?;
                need_dom_refresh = true;
                settle_ms = 450;
            }

            "list_files" => {
                let path = args.get("path").and_then(|v| v.as_str());
                let query = args.get("query").and_then(|v| v.as_str());
                let (root, entries) = AppCatalog::list_files(path, query, 30)?;
                summary = format!("Listed {} items in {}", entries.len(), root.display());
                if entries.is_empty() {
                    output = format!("No matching files in {}", root.display());
                } else {
                    let lines: Vec<String> = entries
                        .into_iter()
                        .map(|e| {
                            if e.is_dir {
                                format!("[DIR] {} ({})", e.name, e.path)
                            } else {
                                format!("[FILE {}B] {} ({})", e.size_bytes, e.name, e.path)
                            }
                        })
                        .collect();
                    output = format!("Dir: {}\n{}", root.display(), lines.join("\n"));
                }
            }

            "read_file" => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let max_chars = args.get("max_chars").and_then(|v| v.as_u64()).unwrap_or(1500) as usize;
                summary = format!("Reading {}", short_label(path, 22));
                output = AppCatalog::read_file_preview(path, max_chars)?;
            }

            "list_windows" => {
                let wins = self.uia.list_windows().await?;
                summary = format!("Listed {} windows", wins.len());
                output = wins
                    .into_iter()
                    .take(20)
                    .map(|w| {
                        let flag = if w.is_foreground { "*FG* " } else if w.is_minimized { "[min] " } else { "" };
                        format!("{}\"{}\" ({})", flag, w.title, w.process_name)
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
            }

            "window_control" | "focus_window" => {
                let action_str = args
                    .get("action")
                    .and_then(|v| v.as_str())
                    .unwrap_or("focus");
                let title_q = args
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                let wins = self.uia.list_windows().await?;
                let target = if title_q.is_empty() {
                    wins.into_iter().find(|w| w.is_foreground)
                } else {
                    wins.into_iter().find(|w| {
                        w.title.to_ascii_lowercase().contains(&title_q)
                            || w.process_name.to_ascii_lowercase().contains(&title_q)
                    })
                }
                .ok_or_else(|| anyhow!("no open window matching '{}'", title_q))?;

                let action = match action_str.to_ascii_lowercase().as_str() {
                    "minimize" => WindowAction::Minimize,
                    "maximize" => WindowAction::Maximize,
                    "restore" => WindowAction::Restore,
                    "close" => WindowAction::Close,
                    _ => WindowAction::Focus,
                };
                manage_window_hwnd(target.hwnd, action)?;
                summary = format!("{} \"{}\"", action_str, short_label(&target.title, 20));
                output = format!("Window action '{}' applied to \"{}\"", action_str, target.title);
                need_dom_refresh = true;
                settle_ms = 180;
            }

            "click" => {
                let id = args.get("id").and_then(|v| v.as_str());
                let name = args.get("name").and_then(|v| v.as_str());
                let double = args.get("double").and_then(|v| v.as_bool()).unwrap_or(false);
                let right = args.get("right").and_then(|v| v.as_bool()).unwrap_or(false);
                let explicit_xy = match (
                    args.get("x").and_then(|v| v.as_i64()),
                    args.get("y").and_then(|v| v.as_i64()),
                ) {
                    (Some(x), Some(y)) => Some((x.try_into()?, y.try_into()?)),
                    _ => None,
                };

                let matched_node: Option<&UiNode> = last_snap.and_then(|s| s.find_node(id, name));
                let target_label = matched_node
                    .map(|n| if !n.name.is_empty() { n.name.clone() } else { n.id.clone() })
                    .or_else(|| name.map(|s| s.to_string()))
                    .or_else(|| id.map(|s| s.to_string()))
                    .unwrap_or_else(|| {
                        explicit_xy
                            .map(|(x, y)| format!("({},{})", x, y))
                            .unwrap_or_else(|| "target".into())
                    });
                summary = format!("Clicking \"{}\"", short_label(&target_label, 20));

                let coords = matched_node.map(|n| n.center()).or(explicit_xy);
                if let Some((cx, cy)) = coords {
                    if cfg.animate_cursor {
                        if let Some(ref animator) = self.cursor {
                            let ok = animator
                                .glide_to(cx, cy, cfg.cursor_glide_ms, &summary, true)
                                .await;
                            if !ok {
                                aborted_by_user = true;
                            }
                        }
                    }
                }

                if aborted_by_user {
                    output = "Aborted by user override.".into();
                } else if let Some(node) = matched_node {
                    if !double && !right {
                        // Prefer instant UIA pattern first, fall back cleanly to a targeted window message
                        match self.uia.invoke(&node.id).await {
                            Ok(res) if res.used_pattern => {
                                output = format!("{} (\"{}\")", res.message, node.name);
                            }
                            _ => {
                                let (cx, cy) = node.center();
                                mouse_click(window, cx, cy, false, false)?;
                                output = format!("Sent click to \"{}\" at ({},{})", node.name, cx, cy);
                            }
                        }
                    } else {
                        let (cx, cy) = node.center();
                        mouse_click(window, cx, cy, right, double)?;
                        output = format!("Sent click to \"{}\" at ({},{})", node.name, cx, cy);
                    }
                } else if let Some((cx, cy)) = explicit_xy {
                    mouse_click(window, cx, cy, right, double)?;
                    output = format!("Sent click to ({},{})", cx, cy);
                } else {
                    return Err(anyhow!(
                        "click target not found (id={:?}, name={:?}); check latest UIA IDs or pass (x,y)",
                        id,
                        name
                    ));
                }
                need_dom_refresh = !aborted_by_user;
                settle_ms = 140;
            }

            "type_text" => {
                let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("");
                let id = args.get("id").and_then(|v| v.as_str());
                let name = args.get("name").and_then(|v| v.as_str());
                let clear = args.get("clear").and_then(|v| v.as_bool()).unwrap_or(false);
                let press_enter = args.get("press_enter").and_then(|v| v.as_bool()).unwrap_or(false);

                summary = format!("Typing \"{}\"", short_label(text, 18));
                let matched_node = last_snap.and_then(|s| s.find_node(id, name));

                if let Some(node) = matched_node {
                    let (cx, cy) = node.center();
                    if cfg.animate_cursor {
                        if let Some(ref animator) = self.cursor {
                            let ok = animator
                                .glide_to(cx, cy, cfg.cursor_glide_ms, &summary, false)
                                .await;
                            if !ok {
                                aborted_by_user = true;
                            }
                        }
                    }
                    if !aborted_by_user {
                        self.uia.focus(&node.id).await?;
                    }
                } else if id.is_some() || name.is_some() {
                    return Err(anyhow!("Typing target missing from the observed window"));
                } else if let Some(ref animator) = self.cursor {
                    animator.set_label(&summary);
                }

                if aborted_by_user {
                    output = "Aborted by user override.".into();
                } else {
                    if clear {
                        let _ = send_hotkey("ctrl+a");
                        tokio::time::sleep(Duration::from_millis(25)).await;
                        let _ = send_hotkey("backspace");
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                    if !text.is_empty() {
                        type_unicode_text(text)?;
                    }
                    if press_enter {
                        tokio::time::sleep(Duration::from_millis(30)).await;
                        send_hotkey("enter")?;
                    }
                    output = format!(
                        "Typed {} chars{}",
                        text.chars().count(),
                        if press_enter { " + Enter" } else { "" }
                    );
                }
                need_dom_refresh = !aborted_by_user;
                settle_ms = if press_enter { 260 } else { 110 };
            }

            "toggle" => {
                let id = args.get("id").and_then(|v| v.as_str());
                let name = args.get("name").and_then(|v| v.as_str());
                let node = last_snap
                    .and_then(|s| s.find_node(id, name))
                    .ok_or_else(|| anyhow!("toggle target not found"))?;
                summary = format!("Toggling \"{}\"", short_label(&node.name, 20));
                if cfg.animate_cursor {
                    if let Some(ref animator) = self.cursor {
                        let (cx, cy) = node.center();
                        if !animator.glide_to(cx, cy, cfg.cursor_glide_ms, &summary, true).await {
                            aborted_by_user = true;
                        }
                    }
                }
                if aborted_by_user {
                    output = "Aborted by user override.".into();
                } else {
                    match self.uia.toggle(&node.id).await {
                        Ok(res) if res.used_pattern => output = res.message,
                        _ => {
                            let (cx, cy) = node.center();
                            mouse_click(window, cx, cy, false, false)?;
                            output = format!("Clicked to toggle \"{}\"", node.name);
                        }
                    }
                }
                need_dom_refresh = !aborted_by_user;
                settle_ms = 120;
            }

            "select" => {
                let id = args.get("id").and_then(|v| v.as_str());
                let name = args.get("name").and_then(|v| v.as_str());
                let node = last_snap
                    .and_then(|s| s.find_node(id, name))
                    .ok_or_else(|| anyhow!("select target not found"))?;
                summary = format!("Selecting \"{}\"", short_label(&node.name, 20));
                match self.uia.select(&node.id).await {
                    Ok(res) if res.used_pattern => output = res.message,
                    _ => {
                        let (cx, cy) = node.center();
                        mouse_click(window, cx, cy, false, false)?;
                        output = format!("Clicked to select \"{}\"", node.name);
                    }
                }
                need_dom_refresh = true;
                settle_ms = 120;
            }

            "expand" => {
                let id = args.get("id").and_then(|v| v.as_str());
                let name = args.get("name").and_then(|v| v.as_str());
                let expand = args.get("expand").and_then(|v| v.as_bool()).unwrap_or(true);
                let node = last_snap
                    .and_then(|s| s.find_node(id, name))
                    .ok_or_else(|| anyhow!("expand target not found"))?;
                summary = format!("{} \"{}\"", if expand { "Expanding" } else { "Collapsing" }, short_label(&node.name, 18));
                match self.uia.expand(&node.id, expand).await {
                    Ok(res) if res.used_pattern => output = res.message,
                    _ => {
                        let (cx, cy) = node.center();
                        mouse_click(window, cx, cy, false, false)?;
                        output = format!("Clicked to toggle expand \"{}\"", node.name);
                    }
                }
                need_dom_refresh = true;
                settle_ms = 150;
            }

            "hotkey" => {
                let keys = args
                    .get("keys")
                    .or_else(|| args.get("combo"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                summary = format!("Pressing {}", keys);
                if let Some(ref c) = self.cursor {
                    c.set_label(&summary);
                }
                send_hotkey(keys)?;
                output = format!("Sent hotkey '{}'", keys);
                need_dom_refresh = true;
                settle_ms = 140;
            }

            "scroll" => {
                let dir = args
                    .get("direction")
                    .and_then(|v| v.as_str())
                    .unwrap_or("down");
                let amount = args.get("amount").and_then(|v| v.as_i64()).unwrap_or(4) as i32;
                let id = args.get("id").and_then(|v| v.as_str());
                summary = format!("Scrolling {}", dir);
                let snap = last_snap.ok_or_else(|| anyhow!("Scroll requires an observed window"))?;
                let point = if id.is_some() {
                    snap.find_node(id, None).ok_or_else(|| anyhow!("Scroll target missing"))?.center()
                } else {
                    snap.window.rect.center()
                };
                if let Some(elem_id) = id {
                    match self.uia.scroll(elem_id, dir).await {
                        Ok(res) if res.used_pattern => output = res.message,
                        _ => {
                            mouse_scroll(window, point, dir, amount)?;
                            output = format!("Sent scroll {} x{}", dir, amount);
                        }
                    }
                } else {
                    mouse_scroll(window, point, dir, amount)?;
                    output = format!("Sent scroll {} x{}", dir, amount);
                }
                need_dom_refresh = true;
                settle_ms = 140;
            }

            "drag" => {
                let fx = args.get("from_x").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                let fy = args.get("from_y").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                let tx = args.get("to_x").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                let ty = args.get("to_y").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                summary = format!("Dragging ({},{})->({},{})", fx, fy, tx, ty);
                mouse_drag(window, fx, fy, tx, ty)?;
                output = summary.clone();
                need_dom_refresh = true;
                settle_ms = 150;
            }

            "wait" => {
                let ms = args
                    .get("ms")
                    .and_then(|v| v.as_u64())
                    .or_else(|| args.get("seconds").and_then(|v| v.as_u64()).map(|s| s * 1000))
                    .unwrap_or(500)
                    .clamp(100, 4000);
                summary = format!("Waiting {}ms", ms);
                tokio::time::sleep(Duration::from_millis(ms)).await;
                output = format!("Waited {}ms", ms);
                need_dom_refresh = true;
                settle_ms = 0;
            }

            "inspect" => {
                summary = "Inspecting UIA DOM".into();
                output = "Refreshed foreground UIA DOM.".into();
                need_dom_refresh = true;
                settle_ms = 0;
            }

            "screenshot" => {
                let res_str = args
                    .get("resolution")
                    .and_then(|v| v.as_str())
                    .unwrap_or("480p");
                let scope_str = args
                    .get("scope")
                    .and_then(|v| v.as_str())
                    .unwrap_or("window");
                let annotate = args
                    .get("annotate")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let resolution = ScreenResolution::from_str_loose(res_str);
                let scope = if scope_str.eq_ignore_ascii_case("screen") {
                    ScreenshotScope::Screen
                } else {
                    ScreenshotScope::Window
                };

                let boxes: Vec<(i32, i32, i32, i32)> = if annotate {
                    last_snap
                        .map(|s| {
                            s.nodes
                                .iter()
                                .filter(|n| n.is_interactive())
                                .map(|n| (n.rect.left, n.rect.top, n.rect.right, n.rect.bottom))
                                .collect()
                        })
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };

                let shot: ScreenshotResult = capture_screenshot(resolution, scope, &boxes)?;
                summary = format!(
                    "Captured {} {} ({}KB)",
                    shot.resolution,
                    scope_str,
                    shot.size_bytes / 1024
                );
                output = format!(
                    "Screenshot captured ({}, {}x{}, {} bytes). Screen origin=({},{}), original size={}x{}. To click a visual pixel (ix,iy) in this image, convert to screen coords: x = {} + ix*{}/{}, y = {} + iy*{}/{}.",
                    shot.resolution,
                    shot.img_width,
                    shot.img_height,
                    shot.size_bytes,
                    shot.orig_left,
                    shot.orig_top,
                    shot.orig_width,
                    shot.orig_height,
                    shot.orig_left,
                    shot.orig_width,
                    shot.img_width.max(1),
                    shot.orig_top,
                    shot.orig_height,
                    shot.img_height.max(1)
                );
                attached_image = Some(ChatImage {
                    mime_type: shot.mime_type,
                    base64_data: shot.base64_data,
                });
            }

            other => {
                return Err(anyhow!("unknown tool '{}'", other));
            }
        }

        let new_snapshot = if need_dom_refresh {
            if settle_ms > 0 {
                tokio::time::sleep(Duration::from_millis(settle_ms)).await;
            }
            self.uia.snapshot_foreground(90).await.ok()
        } else {
            None
        };

        Ok(ExecutedAction {
            tool: tool.to_string(),
            summary,
            output,
            duration_ms: started.elapsed().as_millis() as u64,
            new_snapshot,
            attached_image,
            aborted_by_user,
        })
    }

    pub fn focus_hwnd(&self, hwnd: isize) -> Result<()> {
        focus_window_by_hwnd(hwnd)
    }
}

fn short_label(s: &str, max_chars: usize) -> String {
    let t = s.trim();
    if t.chars().count() <= max_chars {
        t.to_string()
    } else {
        format!("{}…", t.chars().take(max_chars.saturating_sub(1)).collect::<String>())
    }
}
