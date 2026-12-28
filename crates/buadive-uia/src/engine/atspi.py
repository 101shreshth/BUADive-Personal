"""AT-SPI objects stay in this process for the lifetime of the Rust engine."""

import os
import time
import subprocess
from collections import deque
import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi as A, GLib

A.init()
A.set_timeout(300, 500)
S = A.StateType
cache = {}
roots = {}
clients_by_id = {}
serial = 0
roles = {
    "push button": "btn",
    "button": "btn",
    "toggle button": "btn",
    "check box": "chk",
    "radio button": "rad",
    "entry": "edit",
    "password text": "edit",
    "page tab": "tab",
    "menu item": "menu",
    "combo box": "combo",
    "list item": "item",
    "tree item": "item",
    "document web": "doc",
    "label": "text",
}


def children(obj):
    for i in range(min(obj.get_child_count(), 1500)):
        try:
            child = obj.get_child_at_index(i)
            if child:
                yield child
        except GLib.Error:
            continue


def bounds(obj, hwnd=None):
    if "Component" in obj.get_interfaces():
        if hwnd in clients_by_id:
            r = obj.get_extents(A.CoordType.WINDOW)
            x, y = clients_by_id[hwnd]["at"]
            r.x += x
            r.y += y
        else:
            r = obj.get_extents(A.CoordType.SCREEN)
        if abs(r.x) < 100000 and abs(r.y) < 100000:
            return dict(left=r.x, top=r.y, right=r.x + r.width, bottom=r.y + r.height)
    return dict(left=0, top=0, right=0, bottom=0)


def windows():
    roots.clear()
    result = []
    for app in children(A.get_desktop(0)):
        try:
            pid = app.get_process_id()
            try:
                process = os.path.basename(os.readlink(f"/proc/{pid}/exe"))
            except OSError:
                process = app.get_name()
            for i, win in enumerate(children(app), 1):
                state = win.get_state_set()
                title = win.get_name() or ""
                if title.startswith(("BUA Dive", "BUADive ")) and title != "BUADive Sandbox Target":
                    continue
                handle = (pid << 16) | i
                roots[handle] = win
                result.append(
                    dict(
                        hwnd=handle,
                        title=title,
                        process_name=process,
                        class_name=win.get_role_name(),
                        rect=bounds(win),
                        is_minimized=state.contains(S.ICONIFIED),
                        is_maximized=False,
                        is_foreground=state.contains(S.ACTIVE),
                    )
                )
        except GLib.Error:
            continue
    if os.getenv("HYPRLAND_INSTANCE_SIGNATURE"):
        merge_hypr(result)
    return result


def merge_hypr(windows):
    clients_by_id.clear()
    active = json.loads(run("hyprctl", "-j", "activewindow")).get("address")
    for win in windows:
        win["is_foreground"] = False
    for c in json.loads(run("hyprctl", "-j", "clients")):
        title = c["title"]
        if not c["mapped"] or title.startswith("BUA Dive") or c["class"].lower() == "buadive":
            continue
        pid = c["pid"]
        win = next(
            (
                w
                for w in windows
                if w["hwnd"] >> 16 == pid and w["title"] == title and w["hwnd"] not in clients_by_id
            ),
            None,
        )
        if not win:
            win = dict(
                hwnd=-int(c["address"], 16),
                title=title,
                process_name=c["class"],
                class_name=c["class"],
            )
            windows.append(win)
        clients_by_id[win["hwnd"]] = c
        x, y = c["at"]
        w, h = c["size"]
        win.update(
            rect=dict(left=x, top=y, right=x + w, bottom=y + h),
            is_minimized=c["workspace"]["name"] == "special:buadive",
            is_maximized=c["fullscreen"] == 1,
            is_foreground=c["address"] == active,
        )


def describe(obj, key, hwnd):
    state = obj.get_state_set().contains
    kind = obj.get_role_name()
    protected = kind == "password text"
    role = "edit" if state(S.EDITABLE) else roles.get(kind, kind)
    actions = []
    if "Action" in obj.get_interfaces() and obj.get_n_actions():
        actions.append("invoke")
    if state(S.EDITABLE) and not protected:
        actions.append("value")
    if state(S.SELECTABLE):
        actions.append("select")
    if state(S.EXPANDABLE):
        actions.append("expand")
    if role in ("chk", "rad") or kind == "toggle button":
        actions.append("toggle")
    value = None
    if not protected and "Text" in obj.get_interfaces():
        value = A.Text.get_text(obj, 0, min(obj.get_character_count(), 1000))
    status = next(
        (
            name
            for flag, name in [
                (S.SELECTED, "selected"),
                (S.CHECKED, "checked"),
                (S.EXPANDED, "expanded"),
            ]
            if state(flag)
        ),
        None,
    )
    return dict(
        id=key,
        name=(obj.get_name() or "")[:512],
        role=role,
        value=value,
        state=status,
        is_protected=protected,
        actions=actions,
        is_enabled=state(S.ENABLED),
        has_focus=state(S.FOCUSED),
        rect=bounds(obj, hwnd)
        if state(S.SHOWING)
        else dict.fromkeys(("left", "top", "right", "bottom"), 0),
    )


def matches(n, mode, arg):
    if mode == "focus":
        return n["has_focus"]
    if mode == "controls":
        wanted, hint = arg
        return (not wanted or n["role"] in wanted) and (hint or "").casefold() in n[
            "name"
        ].casefold()
    if mode == "region":
        r = n["rect"]
        return (
            r["left"] <= arg["right"]
            and r["right"] >= arg["left"]
            and r["top"] <= arg["bottom"]
            and r["bottom"] >= arg["top"]
        )
    return True


def foreground(wins):
    return next((w["hwnd"] for w in wins if w["is_foreground"]), None)


def nodes(hwnd, limit, mode, arg, *, wins=None, read_only=False):
    global serial
    observe = read_only or (mode == "observe" and arg)
    if mode == "subtree":
        root, hwnd = cache[arg]
    else:
        # Reuse only the window list fetched within this same worker request.
        if wins is None:
            wins = windows()
        if hwnd is None or (hwnd == 0 and mode != "observe"):
            hwnd = foreground(wins)
        if hwnd not in roots:
            return []
        root = roots[hwnd]
    # A post-action snapshot must not invalidate the other controls in a batch.
    # Cache IDs are monotonic, the FIFO below is bounded, and dispatch rechecks
    # each accessible before use. Drop references to windows that have closed.
    if mode == "observe" and not observe:
        for key, (_, owner) in list(cache.items()):
            if owner not in roots:
                del cache[key]
    queue = deque([root])
    deadline = time.monotonic() + (0.7 if mode == "focus" else 1.5)
    result = []
    for _ in range(2500):
        if not queue or len(result) >= limit or time.monotonic() > deadline:
            break
        obj = queue.popleft()
        try:
            if len(queue) < 2500:
                queue.extend(children(obj))
            if obj == root:
                continue
            state = obj.get_state_set()
            if not state.contains(S.SHOWING) or (
                mode == "focus" and not state.contains(S.FOCUSED)
            ):
                continue
            n = describe(obj, "", hwnd)
            if not matches(n, mode, arg) or not (
                n["name"] or n["value"] or n["actions"] or n["has_focus"]
            ):
                continue
            if observe:
                n["id"] = f"e{len(result) + 1}"
            else:
                serial += 1
                n["id"] = f"e{serial}"
                if len(cache) >= 5000:
                    cache.pop(next(iter(cache)))
                cache[n["id"]] = obj, hwnd
            result.append(n)
        except GLib.Error:
            continue
    return result


def perform(obj, op, arg):
    if op == "focus":
        return obj.grab_focus()
    if op == "value":
        return "EditableText" in obj.get_interfaces() and obj.set_text_contents(arg)
    if op == "select" and "Selection" in obj.get_parent().get_interfaces():
        return obj.get_parent().select_child(obj.get_index_in_parent())
    if op in ("expand", "collapse") and obj.get_state_set().contains(S.EXPANDED) == (
        op == "expand"
    ):
        return True
    if op == "scroll":
        if "Value" not in obj.get_interfaces():
            return False
        step = max(
            obj.get_minimum_increment(), (obj.get_maximum_value() - obj.get_minimum_value()) / 10
        )
        return obj.set_current_value(
            obj.get_current_value() + (-step if arg in ("left", "up") else step)
        )
    if "Action" in obj.get_interfaces():
        for i in range(obj.get_n_actions()):
            if obj.get_action_name(i).lower() in (op, "press", "activate", "click", "toggle"):
                return obj.do_action(i)
    return False


def manage(hwnd, action):
    win = next(w for w in windows() if w["hwnd"] == hwnd)
    if action == "Focus" and win["is_foreground"]:
        return
    if hwnd in clients_by_id:
        return hypr_window(clients_by_id[hwnd], action)
    if not os.getenv("WAYLAND_DISPLAY"):
        for line in subprocess.check_output(["wmctrl", "-lp"], text=True).splitlines():
            parts = line.split(None, 4)
            if len(parts) != 5 or parts[2] != str(hwnd >> 16) or parts[4] != win["title"]:
                continue
            xid = parts[0]
            args = {
                "Focus": ["-a", xid],
                "Close": ["-c", xid],
                "Minimize": ["-r", xid, "-b", "add,hidden"],
                "Maximize": ["-r", xid, "-b", "add,maximized_vert,maximized_horz"],
                "Restore": ["-r", xid, "-b", "remove,maximized_vert,maximized_horz"],
            }
            subprocess.run(["wmctrl", "-i", *args[action]], check=True)
            return
    if win["is_foreground"] and os.getenv("WAYLAND_DISPLAY"):
        desktop = os.getenv("XDG_CURRENT_DESKTOP", "").lower()
        if "kde" in desktop:
            kwin_action(
                {
                    "Close": "Window Close",
                    "Maximize": "Window Maximize",
                    "Minimize": "Window Minimize",
                    "Restore": "Window Maximize",
                }[action]
            )
            return
        if "gnome" in desktop:
            return {
                "Close": "alt+f4",
                "Maximize": "super+up",
                "Minimize": "super+h",
                "Restore": "super+down",
            }[action]
    if action == "Focus" and roots[hwnd].grab_focus():
        return
    raise RuntimeError(f"Desktop does not expose {action} for this window")


def dispatch(op, *args):
    context = GLib.MainContext.default()
    while context.pending():
        context.iteration(False)
    if op == "windows":
        return windows()
    if op == "snapshot":
        hwnd, limit, observe = args
        wins = windows()
        return wins, nodes(hwnd, limit, "observe", observe, wins=wins)
    if op == "watch":
        wins = windows()
        hwnd = foreground(wins)
        focused = nodes(hwnd, 1, "focus", None, wins=wins, read_only=True)
        return hwnd, focused[0] if focused else None
    if op == "manage":
        return manage(*args)
    if op == "nodes":
        return nodes(*args)
    key = args[0]
    if key not in cache:
        raise RuntimeError("Stale AT-SPI target")
    obj, hwnd = cache[key]
    if os.getenv("HYPRLAND_INSTANCE_SIGNATURE"):
        windows()
    obj.clear_cache()
    node = describe(obj, key, hwnd)
    if op == "live":
        return node
    if node["is_protected"]:
        raise RuntimeError("Protected field")
    if op == "rows":
        if "Text" in obj.get_interfaces():
            return A.Text.get_text(obj, 0, min(obj.get_character_count(), 16000)).splitlines()[:200]
        result = []
        queue = deque([obj])
        for _ in range(500):
            if not queue or len(result) >= 200:
                break
            child = queue.popleft()
            if child.get_role_name() == "password text":
                continue
            if child.get_name():
                result.append(child.get_name()[:512])
            queue.extend(children(child))
        return result
    if op == "act" and node["is_enabled"] and obj.get_state_set().contains(S.SHOWING):
        if perform(obj, *args[1:]):
            return node
    raise RuntimeError("AT-SPI action unavailable")
