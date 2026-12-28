"""Pure device/coordinate tests. Never contacts a compositor or opens a device."""

import importlib.util
import os
import unittest
from pathlib import Path
from unittest.mock import patch, Mock

src = Path(__file__).resolve().parents[1] / "crates/buadive-cursor/src/input/touch.py"
spec = importlib.util.spec_from_file_location("touch", src)
t = importlib.util.module_from_spec(spec)
spec.loader.exec_module(t)


class IndependentTap(unittest.TestCase):
    def setUp(self):
        self.win = dict(
            pid=224,
            address="0x1af",
            mapped=True,
            visible=True,
            xwayland=False,
            title="Game",
            at=[21, 71],
            size=[2538, 988],
            monitor=0,
            floating=False,
        )
        self.mon = dict(
            name="DP-4",
            width=3440,
            height=1440,
            scale=4 / 3,
            transform=0,
            x=0,
            y=0,
            id=0,
            focused=True,
        )
        self.levels = {"2": [], "3": []}
        self.layers = {"DP-4": {"levels": self.levels}}
        self.point = [-431, "Game", [21, 71, 2538, 988], 1177, 850]
        t.pending = t.device = None

    def position(self, out="[[Auto]]", others=()):
        return t.position(
            self.win, [self.mon], list(others), self.layers, out, *self.point[-2:]
        )

    def test_fractional_scale_and_negative_origin(self):
        self.assertEqual(
            self.position(), (round(1177.5 * 65535 / 2580), round(850.5 * 65535 / 1080))
        )
        self.mon.update(x=-2580, y=-80)
        self.point[-2:] = [-1403, 770]
        self.assertEqual(
            self.position(), (round(1177.5 * 65535 / 2580), round(850.5 * 65535 / 1080))
        )

    def test_no_guessing_or_background_taps(self):
        for change in (
            dict(title="Other"),
            dict(at=[25, 76]),
            dict(size=[900, 620]),
            dict(hidden=True),
            dict(address="0x2"),
            dict(xwayland=True),
        ):
            with self.assertRaises(RuntimeError):
                t.target(dict(self.win, **change), *self.point)
        self.assertEqual(t.target(self.win, *self.point), "0x1af")
        self.point[0] = (224 << 16) | 1
        self.assertEqual(t.target(self.win, *self.point), "0x1af")
        with self.assertRaises(RuntimeError):
            t.target(dict(self.win, pid=223), *self.point)
        self.point[-2] = 2559
        with self.assertRaises(RuntimeError):
            t.target(self.win, *self.point)

    def test_overlapping_windows_and_wrong_output(self):
        with self.assertRaises(RuntimeError):
            self.position("DP-1")
        with self.assertRaises(RuntimeError):
            self.position(others=[dict(self.win, address="0xf", floating=True)])
        self.levels["3"].append(dict(namespace="menu", x=1120, y=840, w=100, h=50))
        with self.assertRaises(RuntimeError):
            self.position()

    def test_prepare_requires_separate_commit_and_revalidates(self):
        def query(op, *args):
            if op == "getoption":
                return dict(int=0, str="[[Auto]]")
            return dict(
                devices={"touch": [{"name": t.NAME}]},
                activewindow=self.win,
                monitors=[self.mon],
                clients=[self.win],
                layers=self.layers,
            )[op]

        with (
            patch.dict(
                os.environ, HYPRLAND_INSTANCE_SIGNATURE="fake", WAYLAND_DISPLAY="fake"
            ),
            patch.object(t, "session"),
            patch.object(t, "hypr", query),
            patch.object(t, "Touch", Mock()),
        ):
            ticket = t.dispatch("prepare", *self.point)
            t.device.tap.assert_not_called()
            self.win.update(title="Other")
            with self.assertRaises(RuntimeError):
                t.dispatch("tap", ticket)
            t.device.tap.assert_not_called()
            self.win.update(title="Game")
            ticket = t.dispatch("prepare", *self.point)
            t.dispatch("tap", ticket)
            t.device.tap.assert_called_once_with(*self.position())
            with self.assertRaises(RuntimeError):
                t.dispatch("tap", ticket)
            self.assertEqual(t.device.tap.call_count, 1)

    def test_releases_contact_after_write_error(self):
        dev = t.Touch.__new__(t.Touch)
        dev.contact = 0
        events = []

        def record(*event):
            events.append(event)
            if event[1] == t.MT_Y:
                raise OSError("device removed")

        dev.send = record
        with self.assertRaises(OSError):
            dev.tap(12, 34)
        self.assertEqual(events[-3:], [(1, 330, 0), (3, 57, -1), (0, 0, 0)])


if __name__ == "__main__":
    unittest.main()
