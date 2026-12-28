import unittest

from setup_hyprland import ACTIONS, BEGIN, MODIFIERS, plan


def binding(key, mask, code=0, **flags):
    return dict(key=key, modmask=mask, keycode=code, **flags)


class Shortcuts(unittest.TestCase):
    def setUp(self):
        self.settings = {"hotkeys": {"other": "Ctrl+F1"}}

    def test_selects_independently_and_preserves_settings(self):
        binds = [binding("space", 9), binding("", 9, 46), binding("L", 13)]
        lua, keys = plan("-- existing", self.settings, binds)
        self.assertEqual(keys, {"toggle_notch": "Super+Shift+Space",
                                "dive_lens": "Super+Shift+L",
                                "emergency_stop": "Alt+Shift+Escape"})
        self.assertTrue(lua.startswith("-- existing\n"))
        self.assertEqual(self.settings["hotkeys"]["other"], "Ctrl+F1")

    def test_repeat_and_later_conflict(self):
        lua, keys = plan("", self.settings, [])
        own = [binding(key, 9, description=label) for _, _, key, _, label in ACTIONS]
        self.assertEqual(plan(lua, self.settings, own), (lua, keys))
        changed, keys = plan(lua, self.settings, own + [binding("escape", 9)])
        self.assertEqual(changed.count(BEGIN), 1)
        self.assertEqual(keys["emergency_stop"], "Super+Shift+Escape")

    def test_no_free_chord(self):
        with self.assertRaises(ValueError):
            plan("", self.settings, [binding("L", mask) for _, mask in MODIFIERS])
        self.assertEqual(self.settings["hotkeys"], {"other": "Ctrl+F1"})

    def test_submaps(self):
        binds = [binding("L", 9, submap="resize"),
                 binding("Space", 9, submap="resize", submap_universal=True)]
        _, keys = plan("", self.settings, binds)
        self.assertEqual(keys["dive_lens"], "Alt+Shift+L")
        self.assertEqual(keys["toggle_notch"], "Super+Shift+Space")

    def test_unmanaged_and_incomplete_blocks(self):
        with self.assertRaises(ValueError):
            plan("", self.settings, [binding("L", 9, description="BUA Dive Lens")])
        with self.assertRaises(ValueError):
            plan(BEGIN, self.settings, [])


if __name__ == "__main__":
    unittest.main()
