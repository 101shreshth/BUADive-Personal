"""Exercise the embedded accessibility worker without touching a desktop or bus."""

import json
import os
from pathlib import Path
import sys
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch


WORKER = Path(__file__).resolve().parents[1] / "crates/buadive-uia/src/engine/atspi.py"


class BusError(Exception):
    pass


def accessible(name, role, children=()):
    obj = Mock()
    obj.get_name.return_value = name
    obj.get_role_name.return_value = role
    obj.get_child_count.return_value = len(children)
    obj.get_child_at_index.side_effect = children.__getitem__
    obj.get_interfaces.return_value = ["Action", "Component"]
    obj.get_extents.return_value = SimpleNamespace(x=5, y=8, width=20, height=10)
    obj.get_n_actions.return_value = 1
    obj.get_action_name.return_value = "click"
    obj.do_action.return_value = True
    obj.get_state_set.return_value.contains.side_effect = {"SHOWING", "ENABLED"}.__contains__
    return obj


def client(title, address="0x1", pid=42):
    return dict(title=title, pid=pid, mapped=True, address=address, fullscreen=0,
                workspace={"name": "1"}, at=[100, 200], size=[640, 480], **{"class": "chromium"})


class Atspi(unittest.TestCase):
    def setUp(self):
        self.control = accessible("Open", "push button")
        self.frames = [accessible("BUA Dive docs", "frame", [self.control])]
        app = accessible("chromium", "application", self.frames)
        app.get_child_count.side_effect = lambda: len(self.frames)
        app.get_process_id.return_value = 42
        self.clients = [client("BUA Dive docs - Chromium")]
        self.calls = []

        def run(*argv):
            self.calls.append(argv[-1])
            return json.dumps(self.clients if argv[-1] == "clients" else self.clients[0])

        api = Mock()
        flags = "ACTIVE DEFUNCT SHOWING ENABLED ICONIFIED EDITABLE SELECTABLE EXPANDABLE SELECTED CHECKED EXPANDED FOCUSED"
        api.StateType = SimpleNamespace(**{key: key for key in flags.split()})
        api.get_desktop.return_value = accessible("desktop", "desktop", [app])
        glib = Mock(Error=BusError)
        glib.MainContext.default.return_value.pending.return_value = False
        modules = {"gi": Mock(), "gi.repository": SimpleNamespace(Atspi=api, GLib=glib)}
        self.worker = {"json": json, "run": run}
        with patch.dict(sys.modules, modules):
            exec(compile(WORKER.read_text(), str(WORKER), "exec"), self.worker)
        self.dispatch = self.worker["dispatch"]
        for context in (
            patch.dict(os.environ, {"HYPRLAND_INSTANCE_SIGNATURE": "fixture"}),
            patch.object(os, "readlink", side_effect=OSError),
            patch.object(os, "getppid", return_value=123),
        ):
            context.start()
            self.addCleanup(context.stop)

    def snapshot(self):
        wins, nodes = self.dispatch("snapshot", None, 90, False)
        return next(w for w in wins if w["is_foreground"]), nodes

    def test_unique_frame_with_title_suffix(self):
        win, nodes = self.snapshot()
        self.assertEqual(self.calls, ["activewindow", "clients"])
        self.assertEqual(win["hwnd"], (42 << 16) | 1)
        self.assertEqual(nodes[0]["rect"], dict(left=105, top=208, right=125, bottom=218))
        self.dispatch("act", nodes[0]["id"], "invoke", "")
        self.control.do_action.assert_called_once_with(0)

    def test_ambiguous_frames_and_duplicate_clients_stay_unbound(self):
        self.frames.append(accessible("Other", "frame"))
        self.assertEqual(self.snapshot()[1], [])
        self.clients[0]["title"] = "BUA Dive docs"
        self.assertEqual(self.snapshot()[1][0]["name"], "Open")
        self.clients.append(client("BUA Dive docs", "0x2"))
        self.assertEqual(self.snapshot()[1], [])

    def test_same_title_different_process_never_matches(self):
        self.clients[:] = [client("BUA Dive docs", pid=43)]
        self.assertEqual(self.snapshot()[1], [])

    def test_pinned_window_loses_access_when_binding_becomes_ambiguous(self):
        win, nodes = self.snapshot()
        self.frames.append(accessible("Second", "frame"))
        self.assertEqual(self.dispatch("nodes", win["hwnd"], 1, "focus", None), [])
        self.assertEqual(self.dispatch("snapshot", win["hwnd"], 1, True)[1], [])
        with self.assertRaisesRegex(RuntimeError, "Stale AT-SPI window"):
            self.dispatch("act", nodes[0]["id"], "invoke", "")
        self.control.do_action.assert_not_called()

    def test_watch_uses_one_scan_and_only_reads_focused_controls(self):
        self.assertEqual(self.dispatch("watch"), ((42 << 16) | 1, None))
        self.assertEqual(self.calls, ["activewindow", "clients"])
        self.control.get_name.assert_not_called()
        self.control.get_state_set.return_value.contains.side_effect = {
            "SHOWING", "FOCUSED", "ENABLED",
        }.__contains__
        self.assertEqual(self.dispatch("watch")[1]["name"], "Open")
        self.assertFalse(self.worker["cache"])

    def test_optional_reads_fail_without_losing_controls_or_siblings(self):
        bad = accessible("bad", "dialog")
        bad.get_state_set.side_effect = BusError
        self.frames.insert(0, bad)
        self.frames[1].get_name.side_effect = BusError
        self.control.get_interfaces.return_value.append("Text")
        self.control.get_character_count.side_effect = BusError
        self.control.get_extents.side_effect = BusError
        win, nodes = self.snapshot()
        self.assertEqual(nodes[0]["name"], "Open")
        self.assertIsNone(nodes[0]["value"])
        point = dict(left=0, top=0, bottom=0, right=0)
        self.assertEqual(nodes[0]["rect"], point)
        self.assertEqual(self.dispatch("nodes", win["hwnd"], 1, "region", point), [])

    def test_reused_window_ordinal_rejects_cached_action(self):
        key = self.snapshot()[1][0]["id"]
        self.frames[0] = accessible("BUA Dive docs", "frame")
        with self.assertRaisesRegex(RuntimeError, "Stale AT-SPI window"):
            self.dispatch("act", key, "invoke", "")
        self.control.do_action.assert_not_called()

    def test_changed_compositor_binding_rejects_cached_action(self):
        key = self.snapshot()[1][0]["id"]
        self.clients[0]["address"] = "0x2"
        with self.assertRaisesRegex(RuntimeError, "Stale AT-SPI window"):
            self.dispatch("act", key, "invoke", "")
        self.control.do_action.assert_not_called()

    def test_changed_control_rejected_even_after_successful_verification(self):
        key = self.snapshot()[1][0]["id"]
        self.dispatch("live", key)
        self.control.get_name.return_value = "Delete"
        with self.assertRaisesRegex(RuntimeError, "Stale AT-SPI control"):
            self.dispatch("act", key, "invoke", "")
        self.control.do_action.assert_not_called()


if __name__ == "__main__":
    unittest.main()
